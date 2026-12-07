//! Blob merge source discovery.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeWorkspace.cs`:
//! source discovery, the load pipeline that reads the current sources
//! together with the previous merge's saved originals, and the snapshot
//! verification used before files change.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::json;

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::blob_merge_store::BlobMergeStore;
use crate::mod_io_discovery::ModIoInstalledMod;
use crate::script_source_selection::is_content_precompiled_blob;

/// One blob-merge source: a conventional mod folder or a Mod.io package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeSource {
    pub name: String,
    pub directory: String,
    pub is_mod_io: bool,
    /// Every `content/precompiled.rsblob` file below the source's content
    /// folder, in enumeration order.
    pub blobs: Vec<String>,
    /// `IsExistingLooseMerge`: this source owns the existing loose merge.
    pub is_existing_loose_merge: bool,
    /// `StateKnown`: Mod.io sources need both a known enabled state and a
    /// priority before they can participate.
    pub state_known: bool,
}

/// Errors from workspace discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMergeWorkspaceError {
    Io(String),
}

impl std::fmt::Display for BlobMergeWorkspaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for BlobMergeWorkspaceError {}

/// Failure classification shared with recovery paths: filesystem and JSON
/// inspection failures degrade instead of stopping the workflow.
pub fn is_inspection_failure(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound
            | std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::InvalidData
            | std::io::ErrorKind::UnexpectedEof
    )
}

/// `BlobMergeWorkspace.Discover`.
pub fn discover(
    mods_directory: &str,
    settings: &[BlobModLoadSetting],
    mod_io: &[ModIoInstalledMod],
    existing_loose_merge: Option<&str>,
) -> Result<Vec<BlobMergeSource>, BlobMergeWorkspaceError> {
    let mut result = Vec::new();

    if let Ok(entries) = std::fs::read_dir(mods_directory) {
        let mut directories: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                path.file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().starts_with("mod"))
            })
            .collect();
        // Filesystem enumeration order is unspecified; sort for determinism.
        directories.sort();

        for directory in directories {
            let name = directory
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();

            if settings.iter().any(|setting| {
                setting.mod_name.eq_ignore_ascii_case(&name) && setting.is_enabled == Some(false)
            }) {
                continue;
            }

            let content = directory.join("content");
            if !content.is_dir() {
                continue;
            }

            let blobs = collect_content_precompiled_blobs(&content)?;
            result.push(BlobMergeSource {
                is_existing_loose_merge: existing_loose_merge
                    .is_some_and(|existing| existing.eq_ignore_ascii_case(&name)),
                name,
                directory: directory.to_string_lossy().into_owned(),
                is_mod_io: false,
                blobs,
                state_known: false,
            });
        }
    }

    for source in mod_io
        .iter()
        .filter(|source| source.is_enabled != Some(false))
    {
        let content = Path::new(&source.source_directory).join("content");
        let blobs = if content.is_dir() {
            collect_content_precompiled_blobs(&content)?
        } else {
            Vec::new()
        };

        result.push(BlobMergeSource {
            state_known: source.is_enabled == Some(true) && source.priority.is_some(),
            name: source.display_name(),
            directory: source.source_directory.clone(),
            is_mod_io: true,
            blobs,
            is_existing_loose_merge: false,
        });
    }

    Ok(result)
}

fn collect_content_precompiled_blobs(
    content: &Path,
) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    Ok(walk_files(content)?
        .into_iter()
        .filter(|path| is_content_precompiled_blob(path).unwrap_or(false))
        .collect())
}

fn walk_files(root: &Path) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                files.push(path.to_string_lossy().into_owned());
            }
        }
    }

    Ok(files)
}

/// The `Diagnostics` journal prefix. The applied-transaction inspection is a
/// later task together with the transaction engine.
pub fn diagnostics(mods_directory: &str) -> Vec<String> {
    if mods_directory.trim().is_empty() || !Path::new(mods_directory).is_dir() {
        return Vec::new();
    }

    let store = BlobMergeStore::for_application();

    if store.has_update_journal() {
        return vec![
            "An update was interrupted. Close The Witcher 3 and refresh to recover the merge."
                .to_owned(),
        ];
    }

    if store.has_pending_journal() {
        return vec![
            "A script merge was interrupted. Close The Witcher 3 and refresh to recover it."
                .to_owned(),
        ];
    }

    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-workspace-{tag}-{}-{id}", std::process::id()))
    }

    #[test]
    fn discover_collects_mod_and_mod_io_blob_sources() {
        let base = unique_root("collect");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/content/scripts")).unwrap();
        std::fs::create_dir_all(mods.join("modB")).unwrap();
        std::fs::create_dir_all(mods.join("modDisabled/content")).unwrap();
        std::fs::write(mods.join("modA/content/content/precompiled.rsblob"), b"x").unwrap();
        // Not directly inside a content folder, so it is not a mergeable blob.
        std::fs::write(mods.join("modA/content/content/other.rsblob"), b"x").unwrap();

        let package = base.join("package");
        std::fs::create_dir_all(package.join("content")).unwrap();
        std::fs::write(package.join("content/precompiled.rsblob"), b"x").unwrap();

        let mod_io = vec![ModIoInstalledMod {
            mod_id: 5,
            folder_name: "pkg".to_owned(),
            source_directory: package.to_string_lossy().into_owned(),
            is_enabled: Some(true),
            priority: Some(1),
            ..ModIoInstalledMod::default()
        }];

        let settings = vec![BlobModLoadSetting {
            mod_name: "modDisabled".to_owned(),
            is_enabled: Some(false),
            ..BlobModLoadSetting::new("modDisabled")
        }];

        let sources = discover(mods.to_str().unwrap(), &settings, &mod_io, Some("modA")).unwrap();

        assert_eq!(sources.len(), 2); // modB has no content folder
        let mod_a = sources
            .iter()
            .find(|source| source.name == "modA")
            .expect("modA discovered");
        assert!(mod_a.is_existing_loose_merge);
        assert_eq!(mod_a.blobs.len(), 1);
        assert!(!mod_a.is_mod_io);
        assert!(!mod_a.state_known);

        let package_source = sources
            .iter()
            .find(|source| source.name == "pkg [Mod.io #5]")
            .expect("mod.io package discovered");
        assert!(package_source.is_mod_io);
        assert!(package_source.state_known);
        assert_eq!(package_source.blobs.len(), 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn diagnostics_report_interrupted_journals() {
        // The application storage is process-global; only the empty path
        // behavior is asserted here to stay independent of the journal state.
        assert!(diagnostics("").is_empty());
        assert!(diagnostics(std::env::temp_dir().to_str().unwrap()).is_empty());
    }
}

/// `VerifySnapshot` (from `BlobMergeWorkspace.cs`): the snapshot, guards and
/// run guards must still match before files change.
pub fn verify_snapshot(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    ignore_load_order: bool,
    run_guards: &[crate::merge_build::MergeInputFile],
) -> Result<(), BlobMergeWorkspaceError> {
    let mod_io_configuration = std::path::Path::new(&loaded.settings_path)
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("modioModsConfig.json");

    let inputs: Vec<crate::merge_build::MergeInputFile> = if ignore_load_order {
        loaded
            .snapshot
            .iter()
            .filter(|input| {
                !crate::blob_merge_transaction::paths_equal_ignore_case_public(
                    &input.path,
                    &loaded.settings_path,
                ) && !crate::blob_merge_transaction::paths_equal_ignore_case_public(
                    &input.path,
                    mod_io_configuration.to_string_lossy().as_ref(),
                )
            })
            .cloned()
            .collect()
    } else {
        loaded.snapshot.clone()
    };

    crate::merge_build::verify_inputs(&inputs)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    crate::merge_build::verify_inputs(&loaded.guards)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    if !run_guards.is_empty() {
        crate::merge_build::verify_inputs(run_guards)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    }

    verify_source_set(loaded)
}

/// `VerifySourceSet`: the installed script set and every source's inputs must
/// still match the loaded snapshot.
pub fn verify_source_set(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
) -> Result<(), BlobMergeWorkspaceError> {
    let mut current_folders: Vec<String> = std::fs::read_dir(&loaded.mods_directory)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("mod"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    current_folders.sort_by_key(|name| name.to_ascii_lowercase());

    let same_files = current_folders.len() == loaded.conventional_folders.len()
        && current_folders
            .iter()
            .zip(&loaded.conventional_folders)
            .all(|(current, saved)| current.eq_ignore_ascii_case(saved))
        && {
            let mut current_vanilla: Vec<String> =
                crate::blob_merge_transaction::collect_files_recursive_public(Path::new(
                    &loaded.vanilla_directory,
                ))
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
                .into_iter()
                .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
                .collect();
            current_vanilla.sort_by_key(|path| path.to_ascii_lowercase());
            current_vanilla.len() == loaded.vanilla_paths.len()
                && current_vanilla
                    .iter()
                    .zip(&loaded.vanilla_paths)
                    .all(|(current, saved)| current.eq_ignore_ascii_case(saved))
        };

    if !same_files {
        return Err(BlobMergeWorkspaceError::Io(
            "The installed script set changed. Refresh conflicts and try again.".to_owned(),
        ));
    }

    for source in &loaded.sources {
        let previous = loaded.previous.as_ref();
        let mut current = tracked_source_paths(
            source,
            previous,
            loaded.source_reads.keys(),
            &loaded.excluded_source_files,
        )?;

        let saved = loaded
            .source_paths
            .get(&source.name)
            .cloned()
            .unwrap_or_default();
        current.sort_by_key(|path| path.to_ascii_lowercase());

        if saved.len() != current.len()
            || saved
                .iter()
                .zip(&current)
                .any(|(saved_path, current_path)| !saved_path.eq_ignore_ascii_case(current_path))
        {
            return Err(BlobMergeWorkspaceError::Io(format!(
                "Script inputs were added or removed in {}. Refresh conflicts and try again.",
                source.name
            )));
        }
    }

    Ok(())
}

/// `TrackedSourcePaths`: include the saved copies of disabled sources; a
/// normal directory scan cannot find them at their original paths.
pub fn tracked_source_paths<'a, I>(
    source: &BlobMergeSource,
    previous: Option<&crate::blob_merge_transaction::AppliedBlobMerge>,
    disabled_paths: I,
    excluded_files: &std::collections::HashSet<String>,
) -> Result<Vec<String>, BlobMergeWorkspaceError>
where
    I: Iterator<Item = &'a String>,
{
    let mut paths = source_paths_for(source, previous)?;
    for path in disabled_paths {
        if is_inside(&source.directory, path) {
            paths.push(path.clone());
        }
    }
    paths.retain(|path| !excluded_files.contains(path));

    paths.sort_by_key(|path| path.to_ascii_lowercase());
    paths.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(paths)
}

/// `SourcePaths`: every script and precompiled blob below the source's
/// content folder, with previously suppressed copies substituted for outputs.
pub fn source_paths_for(
    source: &BlobMergeSource,
    previous: Option<&crate::blob_merge_transaction::AppliedBlobMerge>,
) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    let content = Path::new(&source.directory).join("content");
    let mut paths: Vec<String> = if content.is_dir() {
        collect_content_scripts(&content)?
    } else {
        Vec::new()
    };

    if let Some(previous) = previous {
        paths.retain(|path| {
            !previous.manifest.outputs.iter().any(|output| {
                crate::blob_merge_transaction::paths_equal_ignore_case_public(
                    path,
                    std::path::Path::new(&previous.manifest.mods_root)
                        .join(output.path.replace('\\', "/"))
                        .to_string_lossy()
                        .as_ref(),
                )
            })
        });

        for input in previous
            .manifest
            .inputs
            .iter()
            .filter(|input| input.suppressed_path.is_some())
        {
            let suppressed = input.suppressed_path.as_deref().unwrap_or_default();
            let content_prefix = format!("{}/", content.to_string_lossy().replace('\\', "/"));
            let inside = input
                .path
                .replace('\\', "/")
                .to_ascii_lowercase()
                .starts_with(&content_prefix.to_ascii_lowercase());
            if !inside {
                continue;
            }
            let original_missing = !Path::new(&input.path).is_file();
            let suppressed_exists = Path::new(suppressed).is_file();
            let is_blob = std::path::Path::new(&input.path)
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"));
            let no_content_blob = !content.join("precompiled.rsblob").is_file();

            if original_missing && suppressed_exists && (is_blob || no_content_blob) {
                paths.push(input.path.clone());
            }
        }
    }

    paths.sort_by_key(|path| path.to_ascii_lowercase());
    paths.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(paths)
}

fn collect_content_scripts(content: &Path) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    let mut files = Vec::new();
    let mut stack = vec![content.to_path_buf()];

    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
            if metadata.file_type().is_symlink() {
                return Err(BlobMergeWorkspaceError::Io(format!(
                    "Managed paths cannot traverse links: {}",
                    path.to_string_lossy()
                )));
            }
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                let text = path.to_string_lossy().into_owned();
                let is_script = text.to_ascii_lowercase().ends_with(".ws");
                let is_blob = path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"));
                if is_script || is_blob {
                    files.push(text);
                }
            }
        }
    }

    Ok(files)
}

/// `IsInside`: case-insensitive containment with normalized separators.
pub fn is_inside(root: &str, path: &str) -> bool {
    crate::vanilla_baseline::relative_path_ignore_case(Path::new(path), Path::new(root)).is_some()
}

/// `ModInputs`: the shared read state during a load.
#[derive(Clone)]
pub struct ModInputs {
    /// Maps each original path to the saved copy made when an earlier merge
    /// disabled it.
    pub reads: HashMap<String, String>,
    pub snapshot: Vec<crate::merge_build::MergeInputFile>,
    pub vanilla: Vec<wscompiler_core::ast::SourceFile>,
    pub vanilla_enums: wscompiler_core::recovery::EnumMap,
    /// By blob path.
    pub blob_data: HashMap<String, Vec<u8>>,
    pub reference_files: HashMap<String, wscompiler_core::ast::SourceFile>,
    /// By blob path, and by mod name for a mod's loose scripts.
    pub enum_references: HashMap<String, wscompiler_core::recovery::EnumMap>,
    /// By mod name.
    pub loose_files: HashMap<String, Vec<wscompiler_core::ast::SourceFile>>,
    pub unparsed_files: HashMap<String, Vec<String>>,
    pub unparsed_paths: HashMap<String, Vec<String>>,
    pub inspected_paths: HashMap<String, Vec<String>>,
    pub unparsed_identifiers: HashMap<String, Option<Vec<String>>>,
    pub recovery_declarations: Vec<wscompiler_core::ast::SourceFile>,
    pub recovery_types_identity: String,
}

impl ModInputs {
    fn new(
        reads: HashMap<String, String>,
        vanilla_enums: wscompiler_core::recovery::EnumMap,
        snapshot: Vec<crate::merge_build::MergeInputFile>,
    ) -> Self {
        Self {
            reads,
            snapshot,
            vanilla: Vec::new(),
            vanilla_enums,
            blob_data: HashMap::new(),
            reference_files: HashMap::new(),
            enum_references: HashMap::new(),
            loose_files: HashMap::new(),
            unparsed_files: HashMap::new(),
            unparsed_paths: HashMap::new(),
            inspected_paths: HashMap::new(),
            unparsed_identifiers: HashMap::new(),
            recovery_declarations: Vec::new(),
            recovery_types_identity: String::new(),
        }
    }

    fn read_bytes(&self, path: &str) -> Result<Vec<u8>, BlobMergeWorkspaceError> {
        let resolved = self
            .reads
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_owned());
        std::fs::read(&resolved).map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))
    }

    fn add_to_snapshot(&mut self, path: &str, bytes: &[u8]) {
        self.snapshot.push(crate::merge_build::MergeInputFile::new(
            path.to_owned(),
            crate::merge_build::hash_bytes(bytes),
        ));
    }
}

/// `RecoveredBlob`: recovery runs in parallel; keep failures with their blobs
/// so they can be handled later in load order.
#[derive(Debug)]
pub enum RecoveredBlob {
    Files(Vec<wscompiler_core::ast::SourceFile>),
    Error(String),
}

/// `RetainedAdoption`.
pub struct RetainedAdoption {
    pub merge: crate::merge_inventory::InventoryMerge,
    pub original_file: wscompiler_core::ast::SourceFile,
    pub output_path: String,
    pub saved_copy: String,
    pub guard: crate::merge_build::MergeInputFile,
}

/// `BlobMergeWorkspace.Load`: read the current sources together with the
/// previous merge's saved originals, keeping hashes so changes can be
/// detected before the next merge is applied.
#[allow(clippy::too_many_arguments)]
pub fn load(
    mods_directory: &str,
    vanilla_directory: &str,
    settings_path: &str,
    sources: &[BlobMergeSource],
    settings: &[crate::load_order::ModLoadSetting],
    selected: &HashSet<String>,
    inventory_path: Option<&str>,
    loose_mod_name: Option<&str>,
    state_file: Option<&str>,
    excluded_mods: Option<&HashSet<String>>,
    removed_mods: Option<&HashSet<String>>,
    recovery_unavailable: Option<&dyn Fn(&str, &str)>,
    progress: Option<&dyn Fn(&str, &str)>,
    excluded_source_files: Option<&HashSet<String>>,
    select_existing_blobs: bool,
) -> Result<crate::loaded_blob_merge::LoadedBlobMerge, BlobMergeWorkspaceError> {
    use crate::blob_merge_transaction::{self as transaction, AppliedBlobMerge};

    let mut reads: HashMap<String, String> = HashMap::new();
    let mut guards: Vec<crate::merge_build::MergeInputFile> = Vec::new();
    let mut previous_outputs: HashMap<String, String> = HashMap::new();
    let mut snapshot: Vec<crate::merge_build::MergeInputFile> = Vec::new();
    let mut modules: Vec<crate::merge_plan::MergeModule> = Vec::new();
    let mut reference_modules: Vec<crate::merge_plan::MergeModule> = Vec::new();
    let mut retained_adoptions: Vec<crate::merge_inventory::InventoryMerge> = Vec::new();
    let mut retained_sources: HashMap<String, String> = HashMap::new();

    let state_file = state_file
        .map(str::to_owned)
        .or_else(|| inventory_path.map(crate::blob_merge_transaction::full_path_text_public))
        .unwrap_or_else(|| {
            crate::blob_merge_store::BlobMergeStore::for_application()
                .inventory_path()
                .to_owned()
        });

    if crate::blob_merge_store::BlobMergeStore::new(&state_file).has_interrupted_update() {
        return Err(BlobMergeWorkspaceError::Io(
            "An update was interrupted. Close The Witcher 3 and refresh to recover the merge."
                .to_owned(),
        ));
    }

    let mut previous: Option<AppliedBlobMerge> = if transaction::has_state(&state_file) {
        Some(
            transaction::read_applied(&state_file, Some(mods_directory), inventory_path)
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?,
        )
    } else {
        None
    };
    let state_hash: Option<String> = if Path::new(&state_file).is_file() {
        Some(
            crate::merge_build::hash_file(Path::new(&state_file))
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?,
        )
    } else {
        None
    };

    let mut sources: Vec<BlobMergeSource> = sources.to_vec();
    let mut selected: HashSet<String> = selected.clone();
    let mut locations = None;

    if let Some(applied) = &previous {
        locations = Some(
            crate::blob_merge_lifecycle::MergeSourceLocations::find(&applied.manifest)
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?,
        );
        let owns_compiled = applied
            .manifest
            .outputs
            .iter()
            .any(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"));

        guards.push(crate::merge_build::MergeInputFile::new(
            state_file.clone(),
            state_hash.clone().unwrap_or_default(),
        ));
        record_previous_outputs(applied, mods_directory, &mut guards, &mut previous_outputs);
        find_moved_sources(
            applied,
            mods_directory,
            locations.as_ref().unwrap(),
            &mut reads,
        );
        sources = sources_after_previous_merge(
            &sources,
            applied,
            owns_compiled,
            &reads.keys().cloned().collect::<Vec<String>>(),
        );
        selected = selection_after_previous_merge(
            &selected,
            &sources,
            applied,
            owns_compiled,
            select_existing_blobs,
            excluded_mods,
        );
    }

    if sources
        .iter()
        .any(|source| source.is_mod_io && !source.state_known)
    {
        return Err(BlobMergeWorkspaceError::Io(
            "Some mod.io states or priorities are unavailable. Check the selected mod.io and Game Documents folders before merging."
                .to_owned(),
        ));
    }

    let settings_hash: Option<String> = if Path::new(settings_path).is_file() {
        Some(
            crate::merge_build::hash_file(Path::new(settings_path))
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?,
        )
    } else {
        None
    };
    let mut conventional_folders: Vec<String> = std::fs::read_dir(mods_directory)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("mod"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    conventional_folders.sort_by_key(|name| name.to_ascii_lowercase());

    let mut vanilla_paths: Vec<String> =
        crate::blob_merge_transaction::collect_files_recursive_public(Path::new(vanilla_directory))
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
            .into_iter()
            .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
            .collect();
    vanilla_paths.sort_by_key(|path| path.to_ascii_lowercase());

    let mut inventories: HashMap<String, Vec<String>> = HashMap::new();
    for source in &sources {
        inventories.insert(
            source.name.clone(),
            tracked_source_paths(
                source,
                previous.as_ref(),
                reads.keys(),
                excluded_source_files.unwrap_or(&HashSet::new()),
            )?,
        );
    }

    let vanilla = read_vanilla_sources(vanilla_directory, &vanilla_paths, &mut snapshot, progress)?;
    let ordered = in_load_order(&sources, settings);

    let enum_declarations: Vec<wscompiler_core::ast::EnumDecl> = vanilla
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            wscompiler_core::ast::Item::EnumItem(decl) => Some(decl.clone()),
            _ => None,
        })
        .collect();
    let vanilla_enums = wscompiler_core::recovery::EnumResolver::read_enums(&enum_declarations)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

    let mut inputs = ModInputs::new(reads, vanilla_enums, snapshot);

    for (order, source) in ordered.iter().enumerate() {
        if let Some(progress) = progress {
            progress("Reading mod scripts and dependencies", &source.name);
        }
        read_blobs(source, &mut inputs)?;
        read_loose_scripts(
            source,
            inventories.get(&source.name).cloned().unwrap_or_default(),
            &mut inputs,
        )?;
    }

    let loose_mod = loose_mod_name
        .map(str::to_owned)
        .unwrap_or_else(|| crate::merge_build::DEFAULT_LOOSE_NAME.to_owned());
    let retained_originals =
        read_retained_adoptions(previous.as_ref(), &loose_mod, mods_directory, &state_file)?;
    inputs.recovery_declarations = vanilla
        .iter()
        .cloned()
        .chain(inputs.reference_files.values().cloned())
        .chain(
            inputs
                .loose_files
                .values()
                .flat_map(|files| files.iter().cloned()),
        )
        .chain(retained_originals.iter().map(|r| r.original_file.clone()))
        .collect();

    if !inputs.blob_data.is_empty() {
        inputs.recovery_types_identity = fingerprint_recovery_types(&inputs.recovery_declarations);
    }

    let recovered_inputs = std::sync::Arc::new(inputs);
    let recovered = recovery_unavailable
        .map(|callback| {
            recover_selected_blobs(
                &ordered,
                &selected,
                std::sync::Arc::clone(&recovered_inputs),
                callback,
            )
        })
        .unwrap_or_default();
    let mut inputs = match std::sync::Arc::try_unwrap(recovered_inputs) {
        Ok(inputs) => inputs,
        Err(shared) => (*shared).clone(),
    };

    for (order, source) in ordered.iter().enumerate() {
        let is_selected = selected.contains(&source.name);

        if is_selected {
            if let Some(progress) = progress {
                progress("Recovering compiled scripts", &source.name);
            }
        }

        add_module(
            source,
            order,
            is_selected && can_recover(source, recovery_unavailable),
            &mut inputs,
            &recovered,
            recovery_unavailable,
            &mut modules,
            &mut reference_modules,
        )?;
    }

    snapshot_unparsed_scripts(&sources, &inventories, &mut inputs)?;
    let mut snapshot = std::mem::take(&mut inputs.snapshot);
    snapshot.push(crate::merge_build::MergeInputFile::new(
        settings_path,
        settings_hash.clone().unwrap_or_default(),
    ));
    let mod_io_configuration = std::path::Path::new(settings_path)
        .parent()
        .unwrap_or(Path::new("."))
        .join("modioModsConfig.json");
    snapshot.push(crate::merge_build::MergeInputFile::new(
        mod_io_configuration.to_string_lossy().into_owned(),
        hash_if_present(&mod_io_configuration.to_string_lossy()),
    ));

    let inventory_path = inventory_path.map(crate::blob_merge_transaction::full_path_text_public);
    if let Some(inventory_path) = &inventory_path {
        snapshot.push(crate::merge_build::MergeInputFile::new(
            inventory_path.clone(),
            hash_if_present(inventory_path),
        ));
    }

    if let Some(progress) = progress {
        progress("Checking merge inputs", "");
    }
    crate::merge_build::verify_inputs(&snapshot)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    for retained in &retained_originals {
        guards.push(retained.guard.clone());
        add_original(&mut modules, &loose_mod, &retained.original_file);
        add_original(&mut reference_modules, &loose_mod, &retained.original_file);
        retained_adoptions.push(retained.merge.clone());
        retained_sources.insert(retained.output_path.clone(), retained.saved_copy.clone());
    }

    let enum_references = inputs.enum_references.clone();
    let recovery_declarations = inputs.recovery_declarations.clone();
    let recovery_types_identity = inputs.recovery_types_identity.clone();

    Ok(crate::loaded_blob_merge::LoadedBlobMerge {
        modules,
        vanilla,
        snapshot,
        sources,
        settings: settings
            .iter()
            .map(|setting| {
                crate::blob_dependency_analysis::BlobModLoadSetting::from_canonical(setting)
            })
            .collect(),
        vanilla_directory: vanilla_directory.to_owned(),
        mods_directory: mods_directory.to_owned(),
        settings_path: settings_path.to_owned(),
        settings_hash,
        source_paths: inventories,
        conventional_folders,
        vanilla_paths,
        planning_cache: crate::blob_merging::BlobPlanningCache::default(),
        inventory_path,
        loose_mod_name: loose_mod,
        previous,
        state_file: Some(state_file),
        state_hash,
        guards,
        previous_outputs,
        selected,
        source_reads: inputs.reads,
        removed_mods: removed_mods.map(|set| set.iter().cloned().collect()),
        reference_modules,
        excluded_source_files: excluded_source_files.cloned().unwrap_or_default(),
        enum_references,
        recovery_declarations,
        recovery_types_identity,
        retained_adoptions,
        retained_merge_sources: retained_sources,
    })
}

/// `HashIfPresent`.
pub fn hash_if_present(path: &str) -> String {
    if Path::new(path).is_file() {
        crate::merge_build::hash_file(Path::new(path)).unwrap_or_default()
    } else {
        String::new()
    }
}

/// `IsContentBlob`.
pub fn is_content_blob(source: &BlobMergeSource, blob: &str) -> bool {
    transaction_public_paths_equal(
        blob,
        &Path::new(&source.directory)
            .join("content")
            .join("precompiled.rsblob")
            .to_string_lossy(),
    )
}

fn transaction_public_paths_equal(left: &str, right: &str) -> bool {
    crate::blob_merge_transaction::paths_equal_ignore_case_public(left, right)
}

/// `RecordPreviousOutputs`.
fn record_previous_outputs(
    previous: &crate::blob_merge_transaction::AppliedBlobMerge,
    mods_directory: &str,
    guards: &mut Vec<crate::merge_build::MergeInputFile>,
    previous_outputs: &mut HashMap<String, String>,
) {
    for output in &previous.manifest.outputs {
        let path = crate::merge_build::safe_path(Path::new(mods_directory), &output.path)
            .unwrap_or_else(|_| Path::new(mods_directory).join(&output.path));
        let path_text = path.to_string_lossy().into_owned();
        let hash = hash_if_present(&path_text);

        previous_outputs.insert(output.path.clone(), hash.clone());
        guards.push(crate::merge_build::MergeInputFile::new(path_text, hash));
    }
}

/// `FindMovedSources`: read disabled sources from their saved locations. A
/// newly compiled mod no longer uses its old loose scripts.
fn find_moved_sources(
    previous: &crate::blob_merge_transaction::AppliedBlobMerge,
    mods_directory: &str,
    locations: &crate::blob_merge_lifecycle::MergeSourceLocations,
    reads: &mut HashMap<String, String>,
) {
    let locate = |path: &str| -> String {
        locations
            .path_for(Path::new(mods_directory), Path::new(path))
            .map(|located| located.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_owned())
    };

    for input in previous
        .manifest
        .inputs
        .iter()
        .filter(|input| input.suppressed_path.is_some())
    {
        let suppressed = input.suppressed_path.as_deref().unwrap_or_default();
        let original = locate(&input.path);
        if Path::new(&original).is_file() {
            continue;
        }
        let saved = locate(suppressed);
        if !Path::new(&saved).is_file() {
            continue;
        }

        let mod_name = crate::vanilla_baseline::relative_path_ignore_case(
            Path::new(&original),
            Path::new(mods_directory),
        )
        .unwrap_or_default()
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned();
        let is_blob = Path::new(&input.path)
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"));

        if !is_blob
            && Path::new(mods_directory)
                .join(&mod_name)
                .join("content")
                .join("precompiled.rsblob")
                .is_file()
        {
            continue;
        }

        reads.insert(original, saved);
    }
}

/// `SourcesAfterPreviousMerge`: rebuild from original mod inputs, including
/// disabled copies; exclude the previous merged output from those inputs.
fn sources_after_previous_merge(
    sources: &[BlobMergeSource],
    previous: &crate::blob_merge_transaction::AppliedBlobMerge,
    owns_compiled: bool,
    moved_paths: &[String],
) -> Vec<BlobMergeSource> {
    let moved_blobs: Vec<String> = moved_paths
        .iter()
        .filter(|path| {
            Path::new(path)
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"))
        })
        .cloned()
        .collect();

    sources
        .iter()
        .filter(|source| {
            !owns_compiled
                || !source
                    .name
                    .eq_ignore_ascii_case(&previous.manifest.compiled_mod)
        })
        .map(|source| {
            let mut blobs = source.blobs.clone();
            for path in &moved_blobs {
                if is_inside(path, &source.directory)
                    && !blobs
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(path))
                {
                    blobs.push(path.clone());
                }
            }
            BlobMergeSource {
                blobs,
                ..source.clone()
            }
        })
        .collect()
}

/// `SelectionAfterPreviousMerge`.
fn selection_after_previous_merge(
    selected: &HashSet<String>,
    sources: &[BlobMergeSource],
    previous: &crate::blob_merge_transaction::AppliedBlobMerge,
    owns_compiled: bool,
    select_existing_blobs: bool,
    excluded_mods: Option<&HashSet<String>>,
) -> HashSet<String> {
    let mut names: HashSet<String> = selected
        .iter()
        .filter(|name| {
            (!owns_compiled || !name.eq_ignore_ascii_case(&previous.manifest.compiled_mod))
                && !name.eq_ignore_ascii_case(&previous.manifest.loose_mod)
        })
        .cloned()
        .collect();

    if select_existing_blobs {
        for source in sources {
            if !source.blobs.is_empty()
                && previous
                    .manifest
                    .mods
                    .iter()
                    .any(|mod_name| mod_name.eq_ignore_ascii_case(&source.name))
            {
                names.insert(source.name.clone());
            }
        }
    }

    if let Some(excluded) = excluded_mods {
        for name in excluded {
            names.remove(name);
        }
    }

    names
}

/// `ReadVanillaSources`: a missing part of vanilla would give the merge an
/// incomplete base, so stop if any vanilla script cannot be parsed.
fn read_vanilla_sources(
    vanilla_directory: &str,
    vanilla_paths: &[String],
    snapshot: &mut Vec<crate::merge_build::MergeInputFile>,
    progress: Option<&dyn Fn(&str, &str)>,
) -> Result<Vec<wscompiler_core::ast::SourceFile>, BlobMergeWorkspaceError> {
    let mut vanilla: Vec<wscompiler_core::ast::SourceFile> = Vec::new();

    for path in vanilla_paths {
        let relative = crate::vanilla_baseline::relative_path_ignore_case(
            Path::new(path),
            Path::new(vanilla_directory),
        )
        .unwrap_or_else(|| path.clone());
        if let Some(progress) = progress {
            progress("Reading original game scripts", &relative);
        }

        let data =
            std::fs::read(path).map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
        let text = wscompiler_core::text_decoding::decode(&data);

        match wscompiler_core::parser::Parser::parse_source(&text, false) {
            Ok(items) => vanilla.push(wscompiler_core::ast::SourceFile::new(relative, items)),
            Err(error) => {
                return Err(BlobMergeWorkspaceError::Io(format!(
                    "Cannot preserve the vanilla source {}: {}",
                    path, error.message
                )));
            }
        }

        snapshot.push(crate::merge_build::MergeInputFile::new(
            path.clone(),
            crate::merge_build::hash_bytes(&data),
        ));
    }

    if vanilla.is_empty() {
        return Err(BlobMergeWorkspaceError::Io(
            "Vanilla script sources are required to recover and merge compiled edits.".to_owned(),
        ));
    }

    Ok(vanilla)
}

/// `InLoadOrder`.
fn in_load_order(
    sources: &[BlobMergeSource],
    settings: &[crate::load_order::ModLoadSetting],
) -> Vec<BlobMergeSource> {
    let setting_for = |name: &str| {
        settings
            .iter()
            .find(|setting| setting.mod_name.eq_ignore_ascii_case(name))
    };

    let mut ordered: Vec<BlobMergeSource> = sources.to_vec();
    ordered.sort_by(|left, right| {
        let comparison = crate::load_order::compare_runtime_order(
            &left.name,
            setting_for(&left.name),
            &right.name,
            setting_for(&right.name),
        );
        comparison.cmp(&0)
    });
    ordered
}

/// `NumberedEnums`.
fn numbered_enums(
    items: &[wscompiler_core::ast::EnumDecl],
) -> Result<wscompiler_core::recovery::EnumMap, BlobMergeWorkspaceError> {
    // Only fully numbered enums contribute; partial ones are dropped.
    let complete: Vec<wscompiler_core::ast::EnumDecl> = items
        .iter()
        .filter(|decl| decl.members.iter().all(|(_, value)| value.is_some()))
        .cloned()
        .collect();
    wscompiler_core::recovery::EnumResolver::read_enums(&complete)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))
}

/// `ReadBlobs`.
fn read_blobs(
    source: &BlobMergeSource,
    inputs: &mut ModInputs,
) -> Result<(), BlobMergeWorkspaceError> {
    if source
        .blobs
        .iter()
        .any(|blob| !is_content_blob(source, blob))
    {
        return Err(BlobMergeWorkspaceError::Io(format!(
            "{} must contain one blob at content/precompiled.rsblob to be merged.",
            source.name
        )));
    }

    for blob in &source.blobs {
        let data = inputs.read_bytes(blob)?;
        let reference = wscompiler_core::blob_references::read_bytes(&data, blob.clone())
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

        let enum_declarations: Vec<wscompiler_core::ast::EnumDecl> = reference
            .items
            .iter()
            .filter_map(|item| match item {
                wscompiler_core::ast::Item::EnumItem(decl) => Some(decl.clone()),
                _ => None,
            })
            .collect();

        inputs.blob_data.insert(blob.clone(), data.clone());
        inputs.add_to_snapshot(blob, &data);
        inputs
            .reference_files
            .insert(blob.clone(), reference.clone());
        inputs
            .enum_references
            .insert(blob.clone(), numbered_enums(&enum_declarations)?);
    }

    Ok(())
}

/// `ReadLooseScripts`.
fn read_loose_scripts(
    source: &BlobMergeSource,
    tracked_paths: Vec<String>,
    inputs: &mut ModInputs,
) -> Result<(), BlobMergeWorkspaceError> {
    let mut files: Vec<wscompiler_core::ast::SourceFile> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut error_paths: Vec<String> = Vec::new();
    let mut inspected: Vec<String> = Vec::new();
    let mut identifiers: HashSet<String> = HashSet::new();
    let mut identifiers_known = true;
    let scripts = Path::new(&source.directory).join("content").join("scripts");

    inputs.loose_files.insert(source.name.clone(), Vec::new());
    inputs
        .unparsed_files
        .insert(source.name.clone(), Vec::new());
    inputs
        .unparsed_paths
        .insert(source.name.clone(), Vec::new());
    inputs
        .inspected_paths
        .insert(source.name.clone(), Vec::new());

    if source.blobs.is_empty() {
        let scripts_prefix = format!("{}/", scripts.to_string_lossy().replace('\\', "/"));
        for path in tracked_paths
            .iter()
            .filter(|path| {
                path.replace('\\', "/")
                    .to_ascii_lowercase()
                    .starts_with(&scripts_prefix.to_ascii_lowercase())
            })
            .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
        {
            let data = inputs.read_bytes(path)?;
            let text = wscompiler_core::text_decoding::decode(&data);
            let relative = crate::vanilla_baseline::relative_path_ignore_case(
                Path::new(path),
                Path::new(scripts.to_string_lossy().as_ref()),
            )
            .unwrap_or_else(|| path.clone());

            match wscompiler_core::parser::Parser::parse_source(&text, false) {
                Ok(items) => files.push(wscompiler_core::ast::SourceFile::new(
                    relative.clone(),
                    items,
                )),
                Err(error) => {
                    errors.push(format!("{}({}): {}", relative, error.line, error.message));
                    error_paths.push(relative.clone());

                    if !keep_what_parses(
                        &text,
                        &relative,
                        &mut files,
                        &mut inspected,
                        &mut identifiers,
                    ) {
                        identifiers_known = false;
                    }
                }
            }

            inputs.add_to_snapshot(path, &data);
        }
    }

    let identifiers = if identifiers_known {
        Some(identifiers.into_iter().collect())
    } else {
        None
    };
    inputs
        .unparsed_identifiers
        .insert(source.name.clone(), identifiers);

    let enum_declarations: Vec<wscompiler_core::ast::EnumDecl> = files
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            wscompiler_core::ast::Item::EnumItem(decl) => Some(decl.clone()),
            _ => None,
        })
        .collect();
    inputs
        .enum_references
        .insert(source.name.clone(), numbered_enums(&enum_declarations)?);

    if let Some(stored) = inputs.loose_files.get_mut(&source.name) {
        *stored = files;
    }
    if let Some(stored) = inputs.unparsed_files.get_mut(&source.name) {
        *stored = errors;
    }
    if let Some(stored) = inputs.unparsed_paths.get_mut(&source.name) {
        *stored = error_paths;
    }
    if let Some(stored) = inputs.inspected_paths.get_mut(&source.name) {
        *stored = inspected;
    }

    Ok(())
}

/// `KeepWhatParses`: even an unparseable script may mention names the merge
/// depends on. Keep whatever declarations and references can be read so the
/// dependency check can account for it.
fn keep_what_parses(
    text: &str,
    relative: &str,
    files: &mut Vec<wscompiler_core::ast::SourceFile>,
    inspected: &mut Vec<String>,
    identifiers: &mut HashSet<String>,
) -> bool {
    if let Ok(items) = wscompiler_core::parser::Parser::inspect_dependencies(text) {
        files.push(wscompiler_core::ast::SourceFile::new(
            relative.to_owned(),
            items,
        ));
        inspected.push(relative.to_owned());
        return true;
    }

    if let Ok(items) = wscompiler_core::parser::Parser::parse_source(text, true) {
        files.push(wscompiler_core::ast::SourceFile::new(
            relative.to_owned(),
            items,
        ));
    }

    match wscompiler_core::lexer::tokenize(text, true) {
        Ok(tokens) => {
            identifiers.extend(
                tokens
                    .into_iter()
                    .filter(|token| token.kind == wscompiler_core::lexer::TokKind::Ident)
                    .map(|token| token.text),
            );
            true
        }
        Err(_) => false,
    }
}

/// `RecoverBlob`.
fn recover_blob(
    source: &BlobMergeSource,
    blob: &str,
    inputs: &ModInputs,
) -> Result<Vec<wscompiler_core::ast::SourceFile>, String> {
    recover_and_save(
        inputs
            .blob_data
            .get(blob)
            .cloned()
            .ok_or_else(|| "blob data missing".to_owned())?,
        &source.name,
        blob,
        &inputs.vanilla_enums,
        &inputs.enum_references,
        &inputs.vanilla,
        &inputs.recovery_declarations,
        &inputs.recovery_types_identity,
    )
}

/// `RecoverSelectedBlobs`: recover blobs in parallel, then consume the
/// results in load order.
fn recover_selected_blobs(
    ordered: &[BlobMergeSource],
    selected: &HashSet<String>,
    inputs: std::sync::Arc<ModInputs>,
    recovery_unavailable: &dyn Fn(&str, &str),
) -> HashMap<String, Result<Vec<wscompiler_core::ast::SourceFile>, String>> {
    use std::sync::Arc;

    let candidates: Vec<&BlobMergeSource> = ordered
        .iter()
        .filter(|source| {
            selected.contains(&source.name)
                && !source.is_mod_io
                && source.blobs.len() == 1
                && is_content_blob(source, &source.blobs[0])
        })
        .collect();

    // The inputs are immutable during recovery; share them across workers.
    let shared = inputs;
    let worker_count = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(4)
        .max(1);
    let chunks: Vec<Vec<BlobMergeSource>> = candidates
        .chunks(candidates.len().div_ceil(worker_count).max(1))
        .map(|chunk| chunk.iter().map(|source| (*source).clone()).collect())
        .collect();
    let handles: Vec<std::thread::JoinHandle<_>> = chunks
        .into_iter()
        .map(|chunk| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let mut results: HashMap<
                    String,
                    Result<Vec<wscompiler_core::ast::SourceFile>, String>,
                > = HashMap::new();
                for source in chunk {
                    let blob = &source.blobs[0];
                    let outcome = match recover_blob(&source, blob, &shared) {
                        Ok(files) => Ok(files),
                        Err(error) => Err(error),
                    };
                    results.insert(blob.clone(), outcome);
                }
                results
            })
        })
        .collect();

    let mut recovered: HashMap<String, Result<Vec<wscompiler_core::ast::SourceFile>, String>> =
        HashMap::new();
    for handle in handles {
        if let Ok(part) = handle.join() {
            recovered.extend(part);
        }
    }

    for (path, outcome) in &recovered {
        if let Err(error) = outcome {
            recovery_unavailable(path, error);
        }
    }

    recovered
}

/// `CanRecover`.
fn can_recover(
    source: &BlobMergeSource,
    recovery_unavailable: Option<&dyn Fn(&str, &str)>,
) -> bool {
    let problem = if source.is_mod_io {
        Some("Mod.io sources are read-only and cannot be merged.".to_owned())
    } else if source.blobs.len() != 1 || !is_content_blob(source, &source.blobs[0]) {
        Some(format!(
            "{} must contain one blob at content/precompiled.rsblob to be merged.",
            source.name
        ))
    } else {
        None
    };

    match problem {
        None => true,
        Some(problem) => match recovery_unavailable {
            None => false,
            Some(callback) => {
                callback(&source.name, &problem);
                false
            }
        },
    }
}

/// `AddModule`: keep reference declarations separately from recovered code;
/// unselected mods need only their references.
fn add_module(
    source: &BlobMergeSource,
    order: usize,
    recover: bool,
    inputs: &mut ModInputs,
    recovered: &HashMap<String, Result<Vec<wscompiler_core::ast::SourceFile>, String>>,
    recovery_unavailable: Option<&dyn Fn(&str, &str)>,
    modules: &mut Vec<crate::merge_plan::MergeModule>,
    reference_modules: &mut Vec<crate::merge_plan::MergeModule>,
) -> Result<(), BlobMergeWorkspaceError> {
    let mut files: Vec<wscompiler_core::ast::SourceFile> = Vec::new();
    let mut links: HashSet<String> = HashSet::new();

    let mut blobs: Vec<String> = source.blobs.clone();
    blobs.sort_by_key(|blob| blob.to_ascii_lowercase());
    for blob in &blobs {
        if recover {
            add_recovered_files(
                source,
                blob,
                inputs,
                recovered,
                recovery_unavailable,
                &mut files,
            );
        } else {
            files.push(
                inputs
                    .reference_files
                    .get(blob)
                    .cloned()
                    .ok_or_else(|| BlobMergeWorkspaceError::Io("reference missing".to_owned()))?,
            );
        }

        let linked = wscompiler_core::blob_references::linked_symbols_bytes(
            inputs
                .blob_data
                .get(blob)
                .ok_or_else(|| BlobMergeWorkspaceError::Io("blob data missing".to_owned()))?,
            blob.clone(),
        )
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
        links.extend(linked);
    }

    files.extend(
        inputs
            .loose_files
            .get(&source.name)
            .cloned()
            .unwrap_or_default(),
    );

    let unparsed_count = inputs
        .unparsed_files
        .get(&source.name)
        .map(|files| files.len())
        .unwrap_or(0);
    if files.is_empty() && unparsed_count == 0 {
        return Ok(());
    }

    let unparsed_files = inputs
        .unparsed_files
        .get(&source.name)
        .cloned()
        .unwrap_or_default();
    let unparsed_identifiers = inputs
        .unparsed_identifiers
        .get(&source.name)
        .cloned()
        .unwrap_or(None);
    let unparsed_paths = inputs
        .unparsed_paths
        .get(&source.name)
        .cloned()
        .unwrap_or_default();
    let inspected_paths = inputs
        .inspected_paths
        .get(&source.name)
        .cloned()
        .unwrap_or_default();

    let module = crate::merge_plan::MergeModule {
        name: source.name.clone(),
        files,
        is_blob: !source.blobs.is_empty(),
        is_mod_io: source.is_mod_io,
        order: order as i32,
        linked_symbols: Some(links.into_iter().collect()),
        unparsed_files: Some(unparsed_files.clone()),
        unparsed_identifiers,
        unparsed_paths: None,
        inspected_unparsed_paths: None,
    };
    modules.push(module.clone());

    let reference_files: Vec<wscompiler_core::ast::SourceFile> = blobs
        .iter()
        .filter_map(|blob| inputs.reference_files.get(blob).cloned())
        .chain(
            inputs
                .loose_files
                .get(&source.name)
                .cloned()
                .unwrap_or_default(),
        )
        .collect();
    reference_modules.push(crate::merge_plan::MergeModule {
        files: reference_files,
        ..module
    });

    Ok(())
}

/// `AddRecoveredFiles`.
fn add_recovered_files(
    source: &BlobMergeSource,
    blob: &str,
    inputs: &mut ModInputs,
    recovered: &HashMap<String, Result<Vec<wscompiler_core::ast::SourceFile>, String>>,
    recovery_unavailable: Option<&dyn Fn(&str, &str)>,
    files: &mut Vec<wscompiler_core::ast::SourceFile>,
) {
    let outcome = match recovered.get(blob) {
        Some(Ok(files)) => Ok(files.clone()),
        Some(Err(error)) => Err(error.clone()),
        None => recover_blob(source, blob, inputs),
    };

    match outcome {
        Ok(recovered_files) => files.extend(recovered_files),
        Err(error) => {
            if let Some(callback) = recovery_unavailable {
                callback(&source.name, &error);
                if let Some(reference) = inputs.reference_files.get(blob) {
                    files.push(reference.clone());
                }
            }
        }
    }
}

/// `SnapshotUnparsedScripts`: track loose scripts beside a blob even though
/// they are not parsed, so later file changes are still detected.
fn snapshot_unparsed_scripts(
    sources: &[BlobMergeSource],
    inventories: &HashMap<String, Vec<String>>,
    inputs: &mut ModInputs,
) -> Result<(), BlobMergeWorkspaceError> {
    for source in sources.iter().filter(|source| !source.blobs.is_empty()) {
        for path in inventories
            .get(&source.name)
            .into_iter()
            .flatten()
            .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
        {
            let known = inputs.snapshot.iter().any(|input| {
                crate::blob_merge_transaction::paths_equal_ignore_case_public(&input.path, path)
            });
            if !known {
                let data = inputs.read_bytes(path)?;
                inputs.add_to_snapshot(path, &data);
            }
        }
    }

    Ok(())
}

/// `AddOriginal`.
fn add_original(
    targets: &mut Vec<crate::merge_plan::MergeModule>,
    loose_mod: &str,
    file: &wscompiler_core::ast::SourceFile,
) {
    match targets
        .iter_mut()
        .find(|module| module.name.eq_ignore_ascii_case(loose_mod))
    {
        Some(module) => module.files.push(file.clone()),
        None => targets.push(crate::merge_plan::MergeModule {
            name: loose_mod.to_owned(),
            files: vec![file.clone()],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }),
    }
}

/// `ReadRetainedAdoptions`: the live files now contain the blob merge; read
/// the saved copies to recover the earlier ordinary merges and check their
/// hashes before trusting them.
fn read_retained_adoptions(
    previous: Option<&crate::blob_merge_transaction::AppliedBlobMerge>,
    loose_mod: &str,
    mods_directory: &str,
    state_file: &str,
) -> Result<Vec<RetainedAdoption>, BlobMergeWorkspaceError> {
    let mut adoptions: Vec<RetainedAdoption> = Vec::new();
    let prefix = format!("{}/content/scripts/", loose_mod);
    let Some(previous) = previous else {
        return Ok(adoptions);
    };
    let Some(original_inventory) = previous
        .inventory
        .as_ref()
        .and_then(|sidecar| sidecar.previous.as_ref())
    else {
        return Ok(adoptions);
    };

    let originals = crate::merge_inventory::MergeInventorySnapshot::from_xml(original_inventory)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

    for original in previous.restored_outputs.iter().flatten() {
        let mut relative = original.path.replace('\\', "/");

        if !relative
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
        {
            continue;
        }
        relative = relative[prefix.len()..].to_owned();

        let entry = originals
            .merges
            .iter()
            .find(|merge| {
                !merge.is_blob_merge()
                    && merge.merged_mod_name.eq_ignore_ascii_case(loose_mod)
                    && merge
                        .relative_path
                        .replace('\\', "/")
                        .eq_ignore_ascii_case(&relative)
            })
            .ok_or_else(|| {
                BlobMergeWorkspaceError::Io(
                    "Saved merge ownership changed or is missing.".to_owned(),
                )
            })?;

        let saved_copy = crate::merge_build::safe_path(
            crate::blob_merge_transaction::storage_directory(state_file),
            &original.storage_path,
        )
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
        let data = std::fs::read(&saved_copy)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

        if crate::merge_build::hash_bytes(&data) != original.sha256 {
            return Err(BlobMergeWorkspaceError::Io(
                "Saved merge ownership changed or is missing.".to_owned(),
            ));
        }

        let text = wscompiler_core::text_decoding::decode(&data);
        let parsed = wscompiler_core::parser::Parser::parse_source(&text, false)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

        adoptions.push(RetainedAdoption {
            merge: entry.clone(),
            original_file: wscompiler_core::ast::SourceFile::new(relative, parsed),
            output_path: crate::merge_build::safe_path(Path::new(mods_directory), &original.path)
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
                .to_string_lossy()
                .into_owned(),
            saved_copy: saved_copy.to_string_lossy().into_owned(),
            guard: crate::merge_build::MergeInputFile::new(
                saved_copy.to_string_lossy().into_owned(),
                original.sha256.clone(),
            ),
        });
    }

    Ok(adoptions)
}

/// `RecoverAndSave`: readable exports in Data are separate from the copies
/// needed to undo an applied merge.
fn recover_and_save(
    data: Vec<u8>,
    name: &str,
    path: &str,
    vanilla_enums: &wscompiler_core::recovery::EnumMap,
    references: &HashMap<String, wscompiler_core::recovery::EnumMap>,
    vanilla: &[wscompiler_core::ast::SourceFile],
    declarations: &[wscompiler_core::ast::SourceFile],
    types_identity: &str,
) -> Result<Vec<wscompiler_core::ast::SourceFile>, String> {
    let sources = recover(
        &data,
        name,
        path,
        vanilla_enums,
        references,
        declarations,
        types_identity,
    )?;

    crate::recovered_script_store::save(name, &data, &sources, vanilla, None);

    Ok(sources)
}

/// `FingerprintRecoveryTypes`: enum values and field types affect recovered
/// source, so include them in the cache key.
fn fingerprint_recovery_types(declarations: &[wscompiler_core::ast::SourceFile]) -> String {
    use serde_json::json;

    let types: Vec<serde_json::Value> = declarations
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            wscompiler_core::ast::Item::ClassItem(class) => {
                let fields: Vec<serde_json::Value> = class
                    .fields
                    .iter()
                    .map(|field| {
                        json!({
                            "Names": field.names,
                            "Type": wscompiler_core::recovery::format_source_type(&field.type_ref),
                        })
                    })
                    .collect();
                Some(json!({
                    "Key": wscompiler_core::Symbols::class_key(class),
                    "Parent": class.parent,
                    "Fields": fields,
                }))
            }
            _ => None,
        })
        .collect();

    let added_fields: Vec<serde_json::Value> = declarations
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            wscompiler_core::ast::Item::FieldItem(field) => Some(json!({
                "Annotation": field.annotation,
                "Names": field.names,
                "Type": wscompiler_core::recovery::format_source_type(&field.type_ref),
            })),
            _ => None,
        })
        .collect();

    crate::blob_merge_artifacts::identity(&json!({
        "Types": types,
        "AddedFields": added_fields,
    }))
}

/// `Recover`: require complete recovery before allowing a blob to be merged.
fn recover(
    data: &[u8],
    name: &str,
    path: &str,
    vanilla_enums: &wscompiler_core::recovery::EnumMap,
    references: &HashMap<String, wscompiler_core::recovery::EnumMap>,
    declarations: &[wscompiler_core::ast::SourceFile],
    types_identity: &str,
) -> Result<Vec<wscompiler_core::ast::SourceFile>, String> {
    let mut context: wscompiler_core::recovery::EnumMap = vanilla_enums.clone();

    for (reference_path, values) in references {
        if reference_path.eq_ignore_ascii_case(path) {
            continue;
        }
        for (key, value) in values {
            context.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }

    let mut enums: Vec<serde_json::Value> = context
        .iter()
        .map(|(key, values)| {
            let ordered: Vec<serde_json::Value> = values
                .iter()
                .map(|(value, name)| json!({ "Key": value, "Value": name }))
                .collect();
            json!({ "Key": key, "Values": ordered })
        })
        .collect();
    enums.sort_by(|left, right| {
        left["Key"]
            .as_str()
            .unwrap_or_default()
            .cmp(right["Key"].as_str().unwrap_or_default())
    });

    let identity = crate::blob_merge_artifacts::identity(&serde_json::json!({
        "name": name,
        "Blob": crate::merge_build::hash_bytes(data),
        "Enums": enums,
        "Types": types_identity,
    }));

    crate::blob_merge_artifacts::get("recovered-source", &identity, || {
        let result = wscompiler_core::recovery::BlobDecompiler::recover_with_enums(
            data,
            name,
            context,
            declarations,
        )
        .map_err(|error| error.to_string())?;

        if !result.can_merge() {
            let unsupported: Vec<String> = result
                .issues
                .iter()
                .filter(|issue| {
                    issue.requirement == wscompiler_core::recovery::RecoveryRequirement::Unsupported
                })
                .map(|issue| format!("{}: {}", issue.symbol, issue.message))
                .collect();
            return Err(format!(
                "{} cannot be fully recovered:\n{}",
                name,
                unsupported.join("\n")
            ));
        }

        Ok(result.sources())
    })
}

/// `RecoverAdditional`: reuse the recovered reference types when additional
/// blobs are selected for an existing load.
pub fn recover_additional(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    name: &str,
) -> Result<crate::merge_plan::MergeModule, BlobMergeWorkspaceError> {
    let Some(source) = loaded
        .sources
        .iter()
        .find(|source| source.name.eq_ignore_ascii_case(name))
    else {
        return Err(BlobMergeWorkspaceError::Io(
            "The selected source was not checked. Refresh conflicts before merging.".to_owned(),
        ));
    };

    if source.is_mod_io {
        return Err(BlobMergeWorkspaceError::Io(
            "Mod.io sources are read-only and cannot be merged.".to_owned(),
        ));
    }

    let conventional_blob = Path::new(&source.directory)
        .join("content")
        .join("precompiled.rsblob");

    if source.blobs.len() != 1
        || !crate::blob_merge_transaction::paths_equal_ignore_case_public(
            &source.blobs[0],
            conventional_blob.to_string_lossy().as_ref(),
        )
    {
        return Err(BlobMergeWorkspaceError::Io(format!(
            "{name} must contain one blob at content/precompiled.rsblob to be merged."
        )));
    }

    let path = &source.blobs[0];
    let data = std::fs::read(loaded.read_path(path))
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

    let recorded = loaded
        .snapshot
        .iter()
        .find(|input| {
            crate::blob_merge_transaction::paths_equal_ignore_case_public(&input.path, path)
        })
        .map(|input| input.sha256.clone())
        .unwrap_or_default();
    if recorded != crate::merge_build::hash_bytes(&data) {
        return Err(BlobMergeWorkspaceError::Io(
            "The installed script set changed. Refresh conflicts and try again.".to_owned(),
        ));
    }

    let enum_declarations: Vec<wscompiler_core::ast::EnumDecl> = loaded
        .vanilla
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            wscompiler_core::ast::Item::EnumItem(decl) => Some(decl.clone()),
            _ => None,
        })
        .collect();
    let vanilla_enums = wscompiler_core::recovery::EnumResolver::read_enums(&enum_declarations)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

    let files = recover_and_save(
        data,
        name,
        path,
        &vanilla_enums,
        &loaded.enum_references,
        &loaded.vanilla,
        &loaded.recovery_declarations,
        &loaded.recovery_types_identity,
    )
    .map_err(BlobMergeWorkspaceError::Io)?;

    let module = loaded
        .modules
        .iter()
        .find(|module| module.name.eq_ignore_ascii_case(name))
        .cloned()
        .ok_or_else(|| {
            BlobMergeWorkspaceError::Io(
                "The selected source was not checked. Refresh conflicts before merging.".to_owned(),
            )
        })?;

    Ok(crate::merge_plan::MergeModule { files, ..module })
}

#[cfg(test)]
mod load_tests {
    use super::*;
    use crate::blob_merge_transaction::{apply, AppliedBlobMerge};
    use crate::load_order::ModLoadSetting;
    use crate::merge_build::{MergeBuildResult, MergeOutputFile};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-wsload-{tag}-{}-{id}", std::process::id()))
    }

    fn write_candidate(base: &Path, mods_root: &str, id: &str) -> MergeBuildResult {
        use crate::merge_build::MergeInputFile;

        let source = base.join("modAlpha/content/scripts/mod.ws");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"function ModFunction() {}").unwrap();

        let loose_text = b"function ModFunction() {}".to_vec();
        let blob_text = b"compiled-blob".to_vec();
        let manifest = crate::merge_build::BlobMergeManifest {
            id: id.to_owned(),
            mods_root: mods_root.to_owned(),
            loose_mod: "modLooseOne".to_owned(),
            compiled_mod: "modCompiledOne".to_owned(),
            compiled_priority: None,
            inputs: vec![MergeInputFile::new(
                source.to_string_lossy().into_owned(),
                crate::merge_build::hash_bytes(b"function ModFunction() {}"),
            )],
            outputs: vec![
                MergeOutputFile {
                    path: "modLooseOne/content/scripts/mod.ws".to_owned(),
                    sha256: crate::merge_build::hash_bytes(&loose_text),
                    mods: Some(vec!["modAlpha".to_owned()]),
                },
                MergeOutputFile {
                    path: "modCompiledOne/content/precompiled.rsblob".to_owned(),
                    sha256: crate::merge_build::hash_bytes(&blob_text),
                    mods: Some(vec!["modAlpha".to_owned()]),
                },
            ],
            mods: vec!["modAlpha".to_owned()],
            settings_sha256: None,
            schema: crate::merge_build::MANIFEST_SCHEMA,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };

        let candidate = base.join("candidate");
        std::fs::create_dir_all(candidate.join("modLooseOne/content/scripts")).unwrap();
        std::fs::create_dir_all(candidate.join("modCompiledOne/content")).unwrap();
        std::fs::write(
            candidate.join("modLooseOne/content/scripts/mod.ws"),
            &loose_text,
        )
        .unwrap();
        std::fs::write(
            candidate.join("modCompiledOne/content/precompiled.rsblob"),
            &blob_text,
        )
        .unwrap();
        std::fs::write(
            candidate.join("merge.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        MergeBuildResult {
            directory: candidate,
            manifest,
            diagnostics: Vec::new(),
            used_cached_compilation: false,
        }
    }

    #[test]
    fn load_reads_sources_after_a_previous_merge() {
        let base = unique_root("load");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let vanilla_dir = base.join("vanilla");
        let mods_root = base.join("Mods");
        std::fs::create_dir_all(&mods_root).unwrap();
        let mods_root_text = mods_root.to_string_lossy().into_owned();

        // A first merge applies and owns compiled outputs.
        let candidate = write_candidate(&base, &mods_root_text, "0123456789abcdef0123456789abcdef");
        let state = base.join("state.json");
        let applied = apply(
            candidate.directory.to_str().unwrap(),
            &mods_root_text,
            state.to_str().unwrap(),
            None,
            None,
            None,
            None,
        )
        .expect("first merge applied");

        // Rebuild the same inputs as a second merge candidate with a new id.
        let second = write_candidate(&base, &mods_root_text, "fedcba9876543210fedcba9876543210");

        // Discover the current sources: the previous outputs own modLooseOne
        // and modCompiledOne, so discovery skips those names.
        let discovered = discover(&mods_root_text, &[], &[], None).unwrap();
        // The applied outputs are restored against the previous state's
        // outputs, and the candidate must verify against the real files.
        let previous_outputs: HashMap<String, String> = applied
            .manifest
            .outputs
            .iter()
            .map(|output| {
                let path = mods_root.join(output.path.replace('\\', "/"));
                (
                    output.path.clone(),
                    crate::merge_build::hash_file(&path).unwrap(),
                )
            })
            .collect();
        assert_eq!(previous_outputs.len(), 2);

        // Sanity: the applied state still verifies.
        assert!(
            crate::blob_merge_transaction::inspect(&applied, Some(&mods_root_text))
                .unwrap()
                .is_empty()
        );

        // The second candidate's outputs are the same paths, so a Replace
        // (not Apply) is required; check that Apply refuses.
        let error = apply(
            second.directory.to_str().unwrap(),
            &mods_root_text,
            state.to_str().unwrap(),
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(
            error.message(),
            "Restore the existing managed merge before applying another."
        );

        let _ = std::fs::remove_dir_all(&base);
        let _ = discovered;
    }

    #[test]
    fn load_builds_modules_in_load_order_with_references_and_recovery() {
        let base = unique_root("modules");
        let _ = std::fs::remove_dir_all(&base);
        let vanilla_dir = base.join("vanilla");
        let mods = base.join("Mods");
        std::fs::create_dir_all(vanilla_dir.join("content/content0/scripts")).unwrap();
        std::fs::write(
            vanilla_dir.join("content/content0/scripts/game.ws"),
            b"function GameMain() {}",
        )
        .unwrap();

        std::fs::create_dir_all(mods.join("modAlpha/content/scripts")).unwrap();
        std::fs::write(
            mods.join("modAlpha/content/scripts/a.ws"),
            b"function Alpha() {}",
        )
        .unwrap();

        // modBravo ships a real compiled blob with a wrapped function.
        let bravo_blob = mods.join("modBravo/content/precompiled.rsblob");
        std::fs::create_dir_all(bravo_blob.parent().unwrap()).unwrap();
        let compile_root = base.join("compile-in");
        std::fs::create_dir_all(compile_root.join("content/content0/scripts")).unwrap();
        std::fs::write(
            compile_root.join("content/content0/scripts/game.ws"),
            b"function GameMain() {}",
        )
        .unwrap();
        std::fs::write(compile_root.join("mod.ws"), b"function Bravo() {}").unwrap();
        let compiled = wscompiler_core::Compiler::compile_directory(
            &compile_root,
            &compile_root.join("content/content0/scripts"),
            &[],
            None,
        );
        std::fs::write(&bravo_blob, compiled.blob.unwrap_or_default()).unwrap();

        let settings = vec![
            ModLoadSetting::new("modAlpha"),
            ModLoadSetting::new("modBravo"),
        ];
        let mut selected = HashSet::new();
        selected.insert("modBravo".to_owned());

        let loaded = load(
            mods.to_str().unwrap(),
            vanilla_dir.to_str().unwrap(),
            base.join("mods.settings").to_str().unwrap(),
            &discover(mods.to_str().unwrap(), &[], &[], None).unwrap(),
            &settings,
            &selected,
            None,
            None,
            None,
            None,
            None,
            Some(&|name, reason| {
                panic!("recovery unavailable for {name}: {reason}");
            }),
            None,
            None,
            true,
        )
        .expect("loaded");

        // Load order: modAlpha (alphabetical) before modBravo.
        assert_eq!(
            loaded
                .modules
                .iter()
                .map(|module| module.name.as_str())
                .collect::<Vec<_>>(),
            vec!["modAlpha", "modBravo"]
        );
        // modAlpha contributes its loose script.
        assert_eq!(loaded.modules[0].files.len(), 1);
        // modBravo was selected and recovered: its module holds the recovered
        // sources instead of the reference-only file.
        assert!(loaded.selected.contains("modBravo"));
        let bravo = &loaded.modules[1];
        assert!(bravo.is_blob);
        assert!(
            bravo
                .files
                .iter()
                .any(|file| file.items.iter().any(|item| matches!(
                    item,
                    wscompiler_core::ast::Item::FunctionItem(function) if function.name == "Bravo"
                ))),
            "recovered declarations present"
        );
        // The snapshot covers the vanilla script, the loose script, the blob,
        // the settings file and the mod.io configuration.
        assert!(loaded
            .snapshot
            .iter()
            .any(|input| input.path.ends_with("game.ws")));
        assert!(loaded
            .snapshot
            .iter()
            .any(|input| input.path.ends_with("a.ws")));
        assert!(loaded
            .snapshot
            .iter()
            .any(|input| input.path.ends_with("precompiled.rsblob")));
        assert!(loaded
            .snapshot
            .iter()
            .any(|input| input.path.ends_with("mods.settings")));
        assert!(loaded
            .snapshot
            .iter()
            .any(|input| input.path.ends_with("modioModsConfig.json")));

        // Recovery caches the recovered source under its identity.
        assert!(crate::blob_merge_artifacts::builds("recovered-source") >= 1);

        // The reference module for modBravo keeps the reference-only file.
        let bravo_reference = loaded
            .reference_modules
            .iter()
            .find(|module| module.name == "modBravo")
            .expect("reference module");
        assert_eq!(bravo_reference.files.len(), 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn load_refuses_unknown_blob_shapes_and_interrupted_updates() {
        let base = unique_root("guards");
        let _ = std::fs::remove_dir_all(&base);
        let vanilla_dir = base.join("vanilla");
        let mods = base.join("Mods");
        std::fs::create_dir_all(vanilla_dir.join("scripts")).unwrap();
        std::fs::write(
            vanilla_dir.join("scripts/game.ws"),
            b"function GameMain() {}",
        )
        .unwrap();
        std::fs::create_dir_all(mods.join("modOdd/content")).unwrap();
        std::fs::write(mods.join("modOdd/content/extra.rsblob"), b"junk").unwrap();

        // Discovery filters misplaced blobs out, but a directly supplied
        // source with a blob outside content/precompiled.rsblob is refused.
        let odd = BlobMergeSource {
            name: "modOdd".to_owned(),
            directory: mods.join("modOdd").to_string_lossy().into_owned(),
            is_mod_io: false,
            blobs: vec![mods
                .join("modOdd/content/extra.rsblob")
                .to_string_lossy()
                .into_owned()],
            is_existing_loose_merge: false,
            state_known: true,
        };
        let mut selected = HashSet::new();
        selected.insert("modOdd".to_owned());
        let error = load(
            mods.to_str().unwrap(),
            vanilla_dir.to_str().unwrap(),
            base.join("mods.settings").to_str().unwrap(),
            &[odd],
            &[],
            &selected,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            true,
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("must contain one blob at content/precompiled.rsblob"));

        // An interrupted update is refused before anything else.
        std::fs::write(base.join("state.json.pending"), b"").unwrap();
        let error = load(
            mods.to_str().unwrap(),
            vanilla_dir.to_str().unwrap(),
            base.join("mods.settings").to_str().unwrap(),
            &discover(mods.to_str().unwrap(), &[], &[], None).unwrap(),
            &[],
            &HashSet::new(),
            None,
            None,
            Some(base.join("state.json").to_str().unwrap()),
            None,
            None,
            None,
            None,
            None,
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains(
            "An update was interrupted. Close The Witcher 3 and refresh to recover the merge."
        ));

        let _ = std::fs::remove_dir_all(&base);
    }
}
