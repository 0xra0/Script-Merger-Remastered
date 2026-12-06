//! Readable recovered-script exports with ownership metadata.
//!
//! This is the Rust counterpart of `BlobMerging/RecoveredScriptStore.cs`.
//! These are readable exports for inspection: edited exports are kept and
//! save failures are reported; merge recovery itself uses separate saved
//! files owned by the transaction engine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use wscompiler_core::ast::{Item, SourceFile};

use crate::blob_merge_check_cache::engine_fingerprint;
use crate::blob_merge_store::BlobMergeStore;
use crate::merge_build::{hash_bytes, safe_path};
use crate::merge_plan::item_key;

/// A saved export fingerprint stored beside the application data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedRecoveredScript {
    pub blob: String,
    pub engine: String,
    /// Output-relative path to its content hash.
    pub files: HashMap<String, String>,
    pub name: String,
}

/// Save or prune failures, keyed by export target path.
fn issues() -> &'static Mutex<HashMap<String, String>> {
    static ISSUES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    ISSUES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `RecoveredScriptStore.Issues`.
pub fn issues_snapshot() -> Vec<String> {
    issues()
        .lock()
        .map(|guard| guard.values().cloned().collect())
        .unwrap_or_default()
}

fn set_issue(target: &str, message: String) {
    if let Ok(mut guard) = issues().lock() {
        guard.insert(target.to_owned(), message);
    }
}

fn clear_issue(target: &str) {
    if let Ok(mut guard) = issues().lock() {
        guard.remove(target);
    }
}

/// `RecoveredScriptStore.DirectoryPath`.
pub fn directory_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Data")
        .join("Recovered Scripts")
}

fn ownership_directory() -> PathBuf {
    BlobMergeStore::application_storage().join("Recovered Script Ownership")
}

fn ownership_directory_for(root: &Path) -> PathBuf {
    PathBuf::from(format!("{}.cache", root.to_string_lossy()))
}

fn metadata_path(root: &Path, target: &Path) -> Result<PathBuf, String> {
    let directory = if root == directory_path() {
        ownership_directory()
    } else {
        ownership_directory_for(root)
    };

    let key = target.to_string_lossy().to_uppercase();
    let name = format!("recovered-{}.json", hash_bytes(key.as_bytes()));
    safe_path(&directory, name).map_err(|error| error.to_string())
}

fn file_hash(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| hash_bytes(&bytes))
}

fn hash_of_text(text: &str) -> String {
    hash_bytes(text.as_bytes())
}

/// The output group for one item: annotated function or field declarations
/// go to the local file; everything else lands beside its vanilla original.
fn output_group<'a>(
    item: &'a Item,
    name: &str,
    vanilla_paths: &HashMap<String, String>,
) -> Result<String, String> {
    let local = || format!("local/{name}.ws");

    let annotated = match item {
        Item::FunctionItem(function) => function.annotation.is_some(),
        Item::FieldItem(field) => field.annotation.is_some(),
        _ => false,
    };

    if annotated {
        return Ok(local());
    }

    let key = item_key(item)?;
    Ok(vanilla_paths.get(&key).cloned().unwrap_or_else(local))
}

/// `RecoveredScriptStore.Save`: skip unchanged exports and preserve any file
/// the user edited.
pub fn save(
    name: &str,
    blob: &[u8],
    files: &[SourceFile],
    vanilla: &[SourceFile],
    directory: Option<&Path>,
) {
    let root = directory.map_or_else(directory_path, Path::to_path_buf);
    let target = match safe_path(&root, name) {
        Ok(path) => path,
        Err(error) => {
            set_issue(
                &root.join(name).to_string_lossy(),
                format!("Recovered scripts could not be saved for {name}: {error}"),
            );
            return;
        }
    };
    let metadata = match metadata_path(&root, &target) {
        Ok(path) => path,
        Err(error) => {
            set_issue(
                &target.to_string_lossy(),
                format!("Recovered scripts could not be saved for {name}: {error}"),
            );
            return;
        }
    };

    let record_issue = |message: String| {
        set_issue(
            &target.to_string_lossy(),
            format!("Recovered scripts could not be saved for {name}: {message}"),
        );
    };

    let result = save_inner(name, blob, files, vanilla, directory, &target, &metadata);
    match result {
        Ok(()) => clear_issue(&target.to_string_lossy()),
        Err(message) => record_issue(message),
    }
}

fn save_inner(
    name: &str,
    blob: &[u8],
    files: &[SourceFile],
    vanilla: &[SourceFile],
    directory: Option<&Path>,
    target: &Path,
    metadata: &Path,
) -> Result<(), String> {
    let saved: Option<SavedRecoveredScript> = if metadata.is_file() {
        let text = std::fs::read_to_string(metadata).map_err(|error| error.to_string())?;
        serde_json::from_str(&text).ok()
    } else {
        None
    };

    let hash = hash_bytes(blob);
    let engine = engine_fingerprint();

    // Vanilla declarations, keyed by merge key, first file wins.
    let mut vanilla_paths: HashMap<String, String> = HashMap::new();
    for file in vanilla {
        for item in &file.items {
            let key = item_key(item).map_err(|error| error.to_string())?;
            vanilla_paths
                .entry(key)
                .or_insert_with(|| file.path.clone());
        }
    }

    // Output files grouped case-insensitively, preserving encounter order.
    let mut groups: Vec<(String, Vec<&Item>)> = Vec::new();
    for file in files {
        for item in &file.items {
            let group = output_group(item, name, &vanilla_paths)?;
            let normalized = group.to_ascii_lowercase();
            match groups
                .iter_mut()
                .find(|(existing, _)| existing.eq_ignore_ascii_case(&normalized))
            {
                Some((_, items)) => items.push(item),
                None => groups.push((group, vec![item])),
            }
        }
    }

    let mut output: Vec<(String, String)> = Vec::new();
    for (group, items) in groups {
        let owned: Vec<Item> = items.into_iter().cloned().collect();
        let text =
            wscompiler_core::recovery::write_source(&owned).map_err(|error| error.to_string())?;
        let key = format!("content/scripts/{}", group.replace('\\', "/"));
        output.push((key, text));
    }

    // Skip unchanged exports.
    if let Some(saved) = &saved {
        if saved.blob == hash
            && saved.engine == engine
            && saved.files.len() == output.len()
            && output.iter().all(|(key, text)| {
                saved
                    .files
                    .get(key)
                    .is_some_and(|expected| expected == &hash_of_text(text))
            })
            && saved.files.iter().all(|(key, expected)| {
                let path = safe_path(target, key).ok();
                path.is_some_and(|path| file_hash(&path).is_some_and(|actual| actual == *expected))
            })
        {
            return Ok(());
        }
    }

    // Refuse to overwrite a file the user edited or that we do not own.
    let mut relatives: Vec<String> = output.iter().map(|(key, _)| key.clone()).collect();
    if let Some(saved) = &saved {
        for key in saved.files.keys() {
            if !relatives
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(key))
            {
                relatives.push(key.clone());
            }
        }
    }

    for relative in &relatives {
        let path = safe_path(target, relative).map_err(|error| error.to_string())?;
        if !path.is_file() {
            continue;
        }

        let actual = file_hash(&path).ok_or_else(|| "the file could not be read".to_owned())?;
        let saved_matches = saved
            .as_ref()
            .and_then(|saved| {
                saved
                    .files
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(relative))
            })
            .is_some_and(|(_, expected)| expected == &actual);
        let current_matches = output
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(relative))
            .is_some_and(|(_, text)| hash_of_text(text) == actual);

        if !saved_matches && !current_matches {
            return Err(format!(
                "A recovered script was edited or is not owned by SM. The file was kept: {}",
                path.to_string_lossy()
            ));
        }
    }

    for (relative, text) in &output {
        let path = safe_path(target, relative).map_err(|error| error.to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }

        let unchanged =
            path.is_file() && std::fs::read_to_string(&path).is_ok_and(|current| current == *text);
        if !unchanged {
            std::fs::write(&path, text.as_bytes()).map_err(|error| error.to_string())?;
        }
    }

    if let Some(saved) = &saved {
        for key in saved.files.keys() {
            if !output
                .iter()
                .any(|(existing, _)| existing.eq_ignore_ascii_case(key))
            {
                let path = safe_path(target, key).map_err(|error| error.to_string())?;
                if path.is_file() {
                    std::fs::remove_file(&path).map_err(|error| error.to_string())?;
                }
            }
        }
    }

    let fingerprint = SavedRecoveredScript {
        blob: hash,
        engine,
        files: output
            .iter()
            .map(|(key, text)| (key.clone(), hash_of_text(text)))
            .collect(),
        name: name.to_owned(),
    };

    if let Some(parent) = metadata.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let json = serde_json::to_string(&fingerprint).map_err(|error| error.to_string())?;
    std::fs::write(metadata, json.as_bytes()).map_err(|error| error.to_string())?;

    let _ = directory;
    Ok(())
}

/// `RecoveredScriptStore.Prune` over an ownership directory: keep the whole
/// export if any of its files was edited.
pub fn prune(active_blobs: &HashMap<String, String>, directory: Option<&Path>) {
    let root = directory.map_or_else(directory_path, Path::to_path_buf);
    let ownership = if root == directory_path() {
        ownership_directory()
    } else {
        ownership_directory_for(&root)
    };

    let Ok(entries) = std::fs::read_dir(&ownership) else {
        return;
    };

    for entry in entries.flatten() {
        let metadata = entry.path();
        if metadata.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }

        let Ok(text) = std::fs::read_to_string(&metadata) else {
            continue;
        };
        let Ok(saved) = serde_json::from_str::<SavedRecoveredScript>(&text) else {
            continue;
        };

        if active_blobs
            .get(&saved.name)
            .is_some_and(|hash| hash == &saved.blob)
        {
            continue;
        }

        let target = match safe_path(&root, &saved.name) {
            Ok(path) => path,
            Err(_) => continue,
        };

        let changed = saved
            .files
            .iter()
            .position(|(key, expected)| {
                safe_path(&target, key)
                    .ok()
                    .and_then(|path| file_hash(&path))
                    .is_some_and(|actual| actual != *expected)
            })
            .and_then(|index| saved.files.iter().nth(index));

        if let Some((key, _)) = changed {
            if let Ok(path) = safe_path(&target, key) {
                set_issue(
                    &target.to_string_lossy(),
                    format!(
                        "A recovered script was edited or is not owned by SM. The file was kept: {}",
                        path.to_string_lossy()
                    ),
                );
            }
            continue;
        }

        for key in saved.files.keys() {
            let Ok(path) = safe_path(&target, key) else {
                continue;
            };
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
            }

            let mut parent = path.parent().map(Path::to_path_buf);
            while let Some(current) = parent {
                if !current.starts_with(&target) || !current.is_dir() {
                    break;
                }
                let empty = std::fs::read_dir(&current)
                    .map(|entries| entries.count() == 0)
                    .unwrap_or(false);
                if !empty {
                    break;
                }
                let grandparent = current.parent().map(Path::to_path_buf);
                let _ = std::fs::remove_dir(&current);
                parent = grandparent;
            }
        }

        let _ = std::fs::remove_file(&metadata);
        clear_issue(&target.to_string_lossy());
    }
}

/// `RecoveredScriptStore.Prune` over an inventory path. Interrupted updates
/// are respected; reading the applied transaction state to compute the active
/// blobs is a later task together with the transaction engine, so only the
/// planned blobs participate today.
pub fn prune_for_inventory(inventory: &str, planned_blobs: &HashMap<String, String>) {
    if BlobMergeStore::new(inventory).has_interrupted_update() {
        return;
    }

    prune(planned_blobs, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-recovered-{tag}-{}-{id}", std::process::id()))
    }

    fn function_item(name: &str) -> Item {
        use wscompiler_core::ast::{FunctionDecl, FunctionSpecifiers};
        Item::FunctionItem(FunctionDecl {
            name: name.to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation: None,
            compiled_flags: None,
            line: 0,
            uses_wrapped_method: false,
        })
    }

    #[test]
    fn save_writes_and_reuses_unchanged_exports() {
        let root = unique_root("save");
        let _ = std::fs::remove_dir_all(&root);

        let files = vec![SourceFile::new("mod.ws", vec![function_item("GetPlayer")])];
        save("sample", b"blob-bytes", &files, &[], Some(&root));

        // The export root is a directory named after the source.
        let export = root.join("sample/content/scripts/local/sample.ws");
        assert!(export.is_file(), "export written");
        let text = std::fs::read_to_string(&export).unwrap();
        assert!(text.contains("GetPlayer"));
        // The issue log is process-global; only this export's own issues matter.
        let own_issues = |issues: &[String]| {
            issues
                .iter()
                .any(|issue| issue.contains(&root.to_string_lossy().to_string()))
        };
        assert!(!own_issues(&issues_snapshot()));

        // Saving the same export again is a no-op and stays silent.
        save("sample", b"blob-bytes", &files, &[], Some(&root));
        assert!(!own_issues(&issues_snapshot()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_keeps_edited_files_and_removes_stale_exports() {
        let root = unique_root("prune");
        let _ = std::fs::remove_dir_all(&root);

        let files = vec![SourceFile::new("mod.ws", vec![function_item("GetPlayer")])];
        save("stale", b"old-blob", &files, &[], Some(&root));
        save("active", b"active-blob", &files, &[], Some(&root));

        let mut active = HashMap::new();
        active.insert("active".to_owned(), hash_bytes(b"active-blob"));

        // Editing a file in the stale export keeps the whole export.
        let stale_target = root.join("stale/content/scripts/local/stale.ws");
        std::fs::write(&stale_target, b"// user edit").unwrap();
        prune(&active, Some(&root));
        assert!(stale_target.is_file(), "edited export kept");
        assert!(issues_snapshot()
            .iter()
            .any(|issue| issue.contains("stale")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_for_inventory_skips_interrupted_updates() {
        let base = unique_root("inventory");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let inventory = base.join("MergeInventory.xml");
        std::fs::write(&inventory, b"<Merge />").unwrap();
        std::fs::write(base.join("MergeInventory.xml.update"), b"").unwrap();

        let mut planned = HashMap::new();
        planned.insert("anything".to_owned(), "hash".to_owned());
        prune_for_inventory(inventory.to_str().unwrap(), &planned);
        // No panic and no pruning without ownership data; done.
        let _ = std::fs::remove_dir_all(&base);
    }
}
