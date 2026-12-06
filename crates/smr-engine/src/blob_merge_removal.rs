//! Removal grouping from the saved merge recipe.
//!
//! This is the Rust counterpart of the grouping half of
//! `BlobMerging/BlobMergeRemoval.cs`: reading the recipe, the ownership graph
//! over its inputs, output-linked groups and removal scoping. The `Run`
//! orchestration needs `BlobMergeWorkspace.Load` and `BlobMergeWorkflow` and
//! is a later task.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::blob_merge_history::{BlobMergeHistory, SavedMergeFile};
use crate::blob_merge_transaction::{workspace_path, AppliedBlobMerge};
use crate::merge_build::hash_file;
use crate::merge_inventory::{InventoryMerge, InventoryMergeKind};
use crate::merge_plan::MergeSourceFile;

/// Errors from removal grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMergeRemovalError {
    /// C# `IOException`.
    Io(String),
    /// C# `InvalidDataException`.
    InvalidData(String),
    /// C# `InvalidOperationException`.
    InvalidOperation(String),
}

impl std::fmt::Display for BlobMergeRemovalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) | Self::InvalidData(message) | Self::InvalidOperation(message) => {
                write!(formatter, "{message}")
            }
        }
    }
}

impl std::error::Error for BlobMergeRemovalError {}

fn io_error(message: impl Into<String>) -> BlobMergeRemovalError {
    BlobMergeRemovalError::Io(message.into())
}

fn invalid_data(message: impl Into<String>) -> BlobMergeRemovalError {
    BlobMergeRemovalError::InvalidData(message.into())
}

fn ownership_changed() -> BlobMergeRemovalError {
    io_error("Saved merge ownership changed or is missing.")
}

/// `ReadFiles`: removal needs the saved mapping from outputs to sources.
/// Refuse a missing or changed recipe.
pub fn read_files(
    state: &str,
    applied: &AppliedBlobMerge,
) -> Result<Vec<SavedMergeFile>, BlobMergeRemovalError> {
    let recipe = workspace_path(state, &applied.manifest.id).join("recipe.json");
    let expected = applied
        .workspace
        .iter()
        .flatten()
        .find(|file| file.path == "recipe.json")
        .ok_or_else(ownership_changed)?;

    if !recipe.is_file() {
        return Err(ownership_changed());
    }
    let hash = hash_file(&recipe).map_err(|error| io_error(error.to_string()))?;
    if !hash.eq_ignore_ascii_case(&expected.sha256) {
        return Err(ownership_changed());
    }

    let text = std::fs::read_to_string(&recipe).map_err(|error| io_error(error.to_string()))?;
    let history: BlobMergeHistory =
        serde_json::from_str(&text).map_err(|error| invalid_data(error.to_string()))?;

    if history.files.iter().any(|file| file.inputs.is_empty()) {
        return Err(ownership_changed());
    }

    Ok(history.files)
}

fn key(input: &MergeSourceFile) -> String {
    format!("{}|{}", input.mod_name, input.path.replace('\\', "/"))
}

/// `OutputInputs`: all compiled inputs share one blob, so they belong to the
/// same removal group.
pub fn output_inputs(
    applied: &AppliedBlobMerge,
    files: &[SavedMergeFile],
    path: &str,
) -> Vec<MergeSourceFile> {
    if path.to_ascii_lowercase().ends_with(".rsblob") {
        return files
            .iter()
            .filter(|file| file.compile)
            .flat_map(|file| file.inputs.iter().cloned())
            .collect();
    }

    let prefix = format!("{}/content/scripts/", applied.manifest.loose_mod);
    let relative = path.replace('\\', "/");
    let trimmed = if relative
        .to_ascii_lowercase()
        .starts_with(&prefix.to_ascii_lowercase())
    {
        &relative[prefix.len()..]
    } else {
        relative.as_str()
    };

    files
        .iter()
        .filter(|file| file.path.replace('\\', "/").eq_ignore_ascii_case(trimmed))
        .flat_map(|file| file.inputs.iter().cloned())
        .collect()
}

/// Inputs that share an output must be rebuilt together. All compiled inputs
/// share the same blob.
pub struct OwnershipGraph {
    parents: HashMap<String, String>,
    components: HashMap<String, Vec<String>>,
}

impl OwnershipGraph {
    pub fn new(files: &[SavedMergeFile]) -> Self {
        let mut parents: HashMap<String, String> = HashMap::new();
        let mut all_keys: Vec<String> = files
            .iter()
            .flat_map(|file| file.inputs.iter())
            .map(key)
            .collect();
        all_keys.sort_by_key(|key| key.to_ascii_lowercase());
        all_keys.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        for input_key in &all_keys {
            parents.insert(input_key.clone(), input_key.clone());
        }

        // Each non-compiled file's inputs form one boundary; all compiled
        // inputs share a single boundary.
        let mut boundaries: Vec<Vec<String>> = files
            .iter()
            .filter(|file| !file.compile)
            .map(|file| file.inputs.iter().map(key).collect())
            .collect();
        boundaries.push(
            files
                .iter()
                .filter(|file| file.compile)
                .flat_map(|file| file.inputs.iter().map(key))
                .collect(),
        );

        for boundary in &boundaries {
            if boundary.is_empty() {
                continue;
            }
            let first = root(&mut parents, &boundary[0]);
            for input_key in boundary.iter().skip(1) {
                let current = root(&mut parents, input_key);
                parents.insert(current, first.clone());
            }
        }

        let mut components: HashMap<String, Vec<String>> = HashMap::new();
        let mut keys: Vec<String> = parents.keys().cloned().collect();
        keys.sort_by_key(|key| key.to_ascii_lowercase());
        for input_key in keys {
            let root = root(&mut parents, &input_key);
            let entry = components.entry(root).or_insert_with(Vec::new);
            if !entry
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&input_key))
            {
                entry.push(input_key.clone());
            }
        }

        Self {
            parents,
            components,
        }
    }

    fn root(&self, key: &str) -> Option<&String> {
        let mut current = key.to_owned();
        loop {
            let parent = self.parents.get(&current)?;
            if parent.eq_ignore_ascii_case(&current) {
                return Some(parent);
            }
            current = parent.clone();
        }
    }

    /// `Select`: every input of the requested set plus its whole component.
    pub fn select(&self, inputs: &[MergeSourceFile]) -> HashSet<String> {
        let mut requested: Vec<String> = inputs.iter().map(key).collect();
        requested.sort_by_key(|key| key.to_ascii_lowercase());
        requested.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        let mut result: HashSet<String> = HashSet::new();
        for input_key in requested {
            let Some(root) = self.root(&input_key) else {
                continue;
            };
            if let Some((_, component)) = self
                .components
                .iter()
                .find(|(existing_root, _)| existing_root.eq_ignore_ascii_case(root))
            {
                for member in component {
                    result.insert(member.clone());
                }
            }
        }
        result
    }
}

fn root(parents: &mut HashMap<String, String>, key: &str) -> String {
    let mut current = key.to_owned();
    loop {
        let Some(parent) = parents.get(&current) else {
            return current;
        };
        if parent.eq_ignore_ascii_case(&current) {
            break;
        }
        current = parent.clone();
    }

    // Path compression.
    let root = current.clone();
    let mut cursor = key.to_owned();
    while !cursor.eq_ignore_ascii_case(&root) {
        let next = parents
            .get(&cursor)
            .cloned()
            .unwrap_or_else(|| root.clone());
        parents.insert(cursor.clone(), root.clone());
        cursor = next;
    }
    root
}

fn scope(
    applied: &AppliedBlobMerge,
    files: &[SavedMergeFile],
    mods: &[String],
    outputs: &[String],
) -> HashSet<String> {
    let affected: HashSet<String> = mods.iter().map(|name| name.to_ascii_lowercase()).collect();
    let graph = OwnershipGraph::new(files);
    let mut inputs: Vec<MergeSourceFile> = files
        .iter()
        .flat_map(|file| file.inputs.iter().cloned())
        .filter(|input| affected.contains(&input.mod_name.to_ascii_lowercase()))
        .collect();
    for path in outputs {
        inputs.extend(output_inputs(applied, files, path));
    }
    graph.select(&inputs)
}

/// `Group`: the mod names behind the selected removal scope.
pub fn group(
    state: &str,
    applied: &AppliedBlobMerge,
    mods: &[String],
    outputs: &[String],
) -> Result<HashSet<String>, BlobMergeRemovalError> {
    let files = read_files(state, applied)?;
    let selected = scope(applied, &files, mods, outputs);

    Ok(files
        .iter()
        .flat_map(|file| file.inputs.iter())
        .filter(|input| selected.contains(&key(input)))
        .map(|input| input.mod_name.clone())
        .collect())
}

/// `OutputPath`: the Mods-root-relative output of one merge record.
pub fn output_path(merge: &InventoryMerge) -> String {
    let folder = if merge.kind() == InventoryMergeKind::Script {
        "/content/scripts/"
    } else {
        "/content/"
    };
    format!(
        "{}{}{}",
        merge.merged_mod_name,
        folder,
        merge.relative_path.replace('\\', "/")
    )
}

/// `LinkedOutputs`: blob-merge records grouped by the removal scope of their
/// outputs.
pub fn linked_outputs(
    state: &str,
    mods_directory: &str,
    entries: &[InventoryMerge],
) -> Result<Vec<Vec<InventoryMerge>>, BlobMergeRemovalError> {
    let remaining: Vec<InventoryMerge> = entries
        .iter()
        .filter(|merge| merge.is_blob_merge())
        .cloned()
        .collect();

    if remaining.is_empty() {
        return Ok(Vec::new());
    }

    let applied =
        crate::blob_merge_transaction::read_applied(state, Some(mods_directory), Some(state))
            .map_err(|error| invalid_data(error.to_string()))?;
    let files = read_files(state, &applied)?;
    let graph = OwnershipGraph::new(&files);

    let mut groups: Vec<(String, Vec<InventoryMerge>)> = Vec::new();
    for merge in &remaining {
        let scope = graph.select(&output_inputs(&applied, &files, &output_path(merge)));
        if scope.is_empty() {
            return Err(ownership_changed());
        }

        let mut ordered: Vec<&String> = scope.iter().collect();
        ordered.sort();
        let identity = ordered.first().unwrap().clone();

        match groups
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(&identity))
        {
            Some((_, group)) => group.push(merge.clone()),
            None => groups.push((identity.clone(), vec![merge.clone()])),
        }
    }

    Ok(groups.into_iter().map(|(_, group)| group).collect())
}

/// Validate that a recipe path stays inside the storage root; used by tests
/// and by the later `Run` orchestration.
pub fn validate_recipe_path(
    state: &str,
    id: &str,
    relative: &str,
) -> Result<std::path::PathBuf, BlobMergeRemovalError> {
    crate::merge_build::safe_path(&workspace_path(state, id), relative)
        .map_err(|error| io_error(error.to_string()))
}

/// Check a recipe path exists on disk under the storage root.
pub fn recipe_exists(state: &str, id: &str) -> bool {
    workspace_path(state, id).join("recipe.json").is_file()
}

/// The storage root for one state file, exposed for the later `Run`.
pub fn storage_root(state: &str) -> std::path::PathBuf {
    crate::blob_merge_transaction::storage_directory(state)
}

/// Read the recipe through the guarded loader with a state file path.
pub fn read_history(
    state: &str,
    applied: &AppliedBlobMerge,
) -> Result<BlobMergeHistory, BlobMergeRemovalError> {
    let recipe = workspace_path(state, &applied.manifest.id).join("recipe.json");
    let text = std::fs::read_to_string(&recipe).map_err(|error| io_error(error.to_string()))?;
    serde_json::from_str(&text).map_err(|error| invalid_data(error.to_string()))
}

/// Check whether a path is inside a root (case-insensitive, forward slashes).
pub fn is_within(root: &Path, path: &str) -> bool {
    crate::vanilla_baseline::relative_path_ignore_case(Path::new(path), root).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_merge_transaction::AppliedBlobMerge;
    use crate::merge_build::{BlobMergeManifest, MergeOutputFile};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-removal-{tag}-{}-{id}", std::process::id()))
    }

    fn source(mod_name: &str, path: &str) -> MergeSourceFile {
        MergeSourceFile {
            mod_name: mod_name.to_owned(),
            path: path.to_owned(),
        }
    }

    fn saved_file(path: &str, compile: bool, inputs: Vec<MergeSourceFile>) -> SavedMergeFile {
        SavedMergeFile {
            path: path.to_owned(),
            compile,
            owners: vec![],
            inputs,
            manual: false,
        }
    }

    fn applied(mods_root: &str) -> AppliedBlobMerge {
        let mut manifest = BlobMergeManifest {
            id: "0123456789abcdef0123456789abcdef".to_owned(),
            mods_root: mods_root.to_owned(),
            loose_mod: "modLooseOne".to_owned(),
            compiled_mod: "modCompiledOne".to_owned(),
            compiled_priority: None,
            inputs: Vec::new(),
            outputs: vec![
                MergeOutputFile {
                    path: "modLooseOne/content/scripts/a.ws".to_owned(),
                    sha256: "0".repeat(64),
                    mods: None,
                },
                MergeOutputFile {
                    path: "modCompiledOne/content/precompiled.rsblob".to_owned(),
                    sha256: "0".repeat(64),
                    mods: None,
                },
            ],
            mods: vec!["modAlpha".to_owned(), "modBravo".to_owned()],
            settings_sha256: None,
            schema: crate::merge_build::MANIFEST_SCHEMA,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        manifest.schema = crate::merge_build::MANIFEST_SCHEMA;
        AppliedBlobMerge {
            manifest,
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: None,
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        }
    }

    #[test]
    fn compiled_inputs_share_one_group_and_loose_files_group_by_path() {
        let files = vec![
            saved_file(
                "a.ws",
                false,
                vec![source("modAlpha", "a.ws"), source("modBravo", "a.ws")],
            ),
            saved_file("b.ws", false, vec![source("modCharlie", "b.ws")]),
            saved_file(
                "merged.rsblob",
                true,
                vec![source("modAlpha", "precompiled.rsblob")],
            ),
        ];

        // The rsblob groups every compiled input with itself.
        let compiled = output_inputs(
            &applied("/mods"),
            &files,
            "modCompiledOne/content/precompiled.rsblob",
        );
        assert_eq!(compiled.len(), 1);

        let loose = output_inputs(
            &applied("/mods"),
            &files,
            "modLooseOne/content/scripts/a.ws",
        );
        assert_eq!(loose.len(), 2);

        // The graph joins inputs that share a non-compiled file and all
        // compiled inputs into one component.
        let graph = OwnershipGraph::new(&files);
        let selected = graph.select(&[source("modAlpha", "a.ws")]);
        assert!(selected.contains("modAlpha|a.ws"));
        assert!(selected.contains("modBravo|a.ws"));
        assert!(!selected.contains("modCharlie|b.ws"));
        assert!(
            !selected.contains("modAlpha|precompiled.rsblob"),
            "the compiled component only joins other compiled inputs"
        );
    }

    #[test]
    fn read_files_refuses_a_missing_or_changed_recipe() {
        let base = unique_root("recipe");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let state = base.join("state.json");
        let applied = applied(base.to_string_lossy().as_ref());

        assert_eq!(
            read_files(state.to_str().unwrap(), &applied)
                .unwrap_err()
                .message_ref(),
            "Saved merge ownership changed or is missing."
        );

        // Write a recipe and register its hash as the applied workspace guard.
        let workspace = workspace_path(state.to_str().unwrap(), &applied.manifest.id);
        std::fs::create_dir_all(&workspace).unwrap();
        let recipe = serde_json::to_string(&BlobMergeHistory {
            decisions: Vec::new(),
            files: vec![saved_file("a.ws", false, vec![source("modAlpha", "a.ws")])],
            workspace_guards: Vec::new(),
        })
        .unwrap();
        std::fs::write(workspace.join("recipe.json"), &recipe).unwrap();
        let hash = hash_file(workspace.join("recipe.json")).unwrap();

        // Without the workspace record the recipe is refused.
        assert!(read_files(state.to_str().unwrap(), &applied).is_err());

        let mut applied = applied;
        applied.workspace = Some(vec![crate::merge_build::MergeOutputFile {
            path: "recipe.json".to_owned(),
            sha256: hash.clone(),
            mods: None,
        }]);
        let files = read_files(state.to_str().unwrap(), &applied).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].inputs[0].mod_name, "modAlpha");

        // Tampering with the recipe changes its hash.
        std::fs::write(workspace.join("recipe.json"), format!("{recipe} ")).unwrap();
        assert!(read_files(state.to_str().unwrap(), &applied).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn group_returns_the_mod_names_behind_the_scope() {
        let base = unique_root("group");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let state = base.join("state.json");
        let mut applied = applied(base.to_string_lossy().as_ref());

        let workspace = workspace_path(state.to_str().unwrap(), &applied.manifest.id);
        std::fs::create_dir_all(&workspace).unwrap();
        let recipe = serde_json::to_string(&BlobMergeHistory {
            decisions: Vec::new(),
            files: vec![
                saved_file(
                    "a.ws",
                    false,
                    vec![source("modAlpha", "a.ws"), source("modBravo", "a.ws")],
                ),
                saved_file("b.ws", false, vec![source("modCharlie", "b.ws")]),
                saved_file(
                    "merged.rsblob",
                    true,
                    vec![source("modAlpha", "blob.rsblob")],
                ),
            ],
            workspace_guards: Vec::new(),
        })
        .unwrap();
        std::fs::write(workspace.join("recipe.json"), &recipe).unwrap();
        applied.workspace = Some(vec![crate::merge_build::MergeOutputFile {
            path: "recipe.json".to_owned(),
            sha256: hash_file(workspace.join("recipe.json")).unwrap(),
            mods: None,
        }]);

        // Removing modCharlie's output only affects its own group.
        let charlie_mods = group(
            state.to_str().unwrap(),
            &applied,
            &[],
            &["modLooseOne/content/scripts/b.ws".to_owned()],
        )
        .unwrap();
        assert_eq!(charlie_mods.len(), 1);
        assert!(charlie_mods.contains("modCharlie"));

        // Removing modAlpha pulls in the shared loose file group and the
        // compiled blob's sources.
        let alpha_mods = group(
            state.to_str().unwrap(),
            &applied,
            &["modAlpha".to_owned()],
            &[],
        )
        .unwrap();
        assert!(alpha_mods.contains("modAlpha"));
        assert!(alpha_mods.contains("modBravo"));
        assert!(!alpha_mods.contains("modCharlie"));

        let _ = std::fs::remove_dir_all(&base);
    }
}

impl BlobMergeRemovalError {
    fn message_ref(&self) -> &str {
        match self {
            Self::Io(message) | Self::InvalidData(message) | Self::InvalidOperation(message) => {
                message
            }
        }
    }
}
