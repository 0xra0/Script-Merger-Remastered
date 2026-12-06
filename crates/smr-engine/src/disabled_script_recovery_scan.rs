//! Recovery scan for disabled script copies.
//!
//! This is the Rust counterpart of
//! `BlobMerging/DisabledScriptRecoveryScan.cs`. An `.smr-disabled` file can be
//! restored only after its merge no longer needs it; the scan coordinates with
//! output removal so both versions do not become active together.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::blob_merge_lifecycle::MergeSourceLocations;
use crate::blob_merge_store::BlobMergeStore;
use crate::blob_merge_transaction::{self as transaction};
use crate::merge_build::safe_path;
use crate::merge_inventory::MergeInventorySnapshot;

/// `DisabledScriptRecovery`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisabledScriptRecovery {
    pub unclaimed: Vec<String>,
    pub issues: Vec<String>,
}

/// `BlobMergeLifecycle.RecoveryMessage`: ambiguous sources get their own
/// guidance text.
fn recovery_message_for(error: crate::blob_merge_lifecycle::BlobMergeLifecycleError) -> String {
    use crate::blob_merge_lifecycle::BlobMergeLifecycleError;

    match &error {
        BlobMergeLifecycleError::AmbiguousSource(ambiguous) => format!(
            "More than one folder matches {}. The saved originals were kept. Remove the ambiguity before deleting this merge.",
            ambiguous.mod_name
        ),
        _ => error.to_string(),
    }
}

fn is_disabled_copy(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".smr-disabled")
}

fn has_directory_separator(path: &str) -> bool {
    path.contains('/')
}

/// `DisabledScriptRecoveryScan.Find`.
pub fn find(mods: &str, state: &str, inventory: &MergeInventorySnapshot) -> DisabledScriptRecovery {
    if inventory.load_error.is_some()
        || !Path::new(mods).is_dir()
        || BlobMergeStore::new(state).has_interrupted_update()
    {
        return DisabledScriptRecovery::default();
    }

    let scan = (|| -> Result<DisabledScriptRecovery, String> {
        let mut unclaimed: Vec<String> = Vec::new();
        let mut issues: Vec<String> = Vec::new();

        let mut owned: HashSet<String> = inventory
            .merges
            .iter()
            .flat_map(|merge| merge.mods.iter())
            .filter_map(|source| source.source_file_path.clone())
            .filter(|path| is_disabled_copy(path))
            .collect();

        if transaction::has_state(state) {
            let applied = transaction::read_applied(state, Some(mods), Some(state))
                .map_err(|error| error.to_string())?;
            let folders =
                MergeSourceLocations::find(&applied.manifest).map_err(recovery_message_for)?;

            if applied.manifest.mods.iter().any(|mod_name| {
                let original = match safe_path(Path::new(mods), mod_name) {
                    Ok(path) => path,
                    Err(error) => return true,
                };
                let located = folders
                    .path_for(Path::new(mods), &original)
                    .unwrap_or(original);
                !located.is_dir()
            }) {
                return Ok(DisabledScriptRecovery::default());
            }

            for input in applied
                .manifest
                .inputs
                .iter()
                .filter(|input| input.suppressed_path.is_some())
            {
                let suppressed = input.suppressed_path.as_deref().unwrap_or_default();
                owned.insert(suppressed.to_owned());
                owned.insert(
                    folders
                        .path_for(Path::new(mods), Path::new(suppressed))
                        .unwrap_or_else(|_| PathBuf::from(suppressed))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        } else if inventory.merges.iter().any(|merge| merge.is_blob_merge()) {
            issues.push(
                "Disabled scripts were kept because their merge recovery information is missing."
                    .to_owned(),
            );
            return Ok(DisabledScriptRecovery {
                unclaimed: unclaimed.clone(),
                issues: issues.clone(),
            });
        }

        let external: Vec<String> = inventory
            .merges
            .iter()
            .flat_map(|merge| merge.mods.iter())
            .filter(|source| source.is_external())
            .filter_map(|source| source.source_directory.clone())
            .map(|directory| {
                let text = directory.replace('\\', "/");
                format!("{}/", text.trim_end_matches('/'))
            })
            .collect();

        let mut files: Vec<String> = Vec::new();
        let mut folders: Vec<PathBuf> = std::fs::read_dir(mods)
            .map_err(|error| error.to_string())?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                std::fs::symlink_metadata(path)
                    .map(|metadata| !metadata.file_type().is_symlink())
                    .unwrap_or(false)
            })
            .collect();
        folders.sort();

        for folder in folders {
            let content = folder.join("content");
            if !content.is_dir() {
                continue;
            }

            let mut rsblobs: Vec<PathBuf> = std::fs::read_dir(&content)
                .map_err(|error| error.to_string())?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| {
                                name.to_ascii_lowercase().ends_with(".rsblob.smr-disabled")
                            })
                })
                .collect();

            if content.join("scripts").is_dir() {
                rsblobs.extend(collect_disabled_scripts(&content.join("scripts"))?);
            }

            rsblobs.sort();
            for path in rsblobs {
                files.push(path.to_string_lossy().into_owned());
            }
        }

        for path in files {
            if is_owned(&path, &owned, &external) {
                continue;
            }

            let original = path[..path.len() - ".smr-disabled".len()].to_owned();
            if !original.to_ascii_lowercase().ends_with(".ws")
                && !original.to_ascii_lowercase().ends_with(".rsblob")
            {
                continue;
            }

            // Validate the saved path stays inside the Mods folder.
            let relative = crate::vanilla_baseline::relative_path_ignore_case(
                Path::new(path.as_str()),
                Path::new(mods),
            );
            match relative {
                Some(relative) => {
                    if safe_path(Path::new(mods), &relative).is_err() {
                        continue;
                    }
                }
                None => continue,
            }

            if Path::new(&original).is_file() || Path::new(&original).is_dir() {
                issues.push(format!(
                    "An active script already exists. The unclaimed disabled copy was kept: {path}"
                ));
                continue;
            }

            unclaimed.push(path);
        }

        Ok(DisabledScriptRecovery { unclaimed, issues })
    })();

    match scan {
        Ok(result) => result,
        Err(error) => DisabledScriptRecovery {
            unclaimed: Vec::new(),
            issues: vec![format!("Disabled scripts could not be reconciled: {error}")],
        },
    }
}

fn is_owned(path: &str, owned: &HashSet<String>, external_roots: &[String]) -> bool {
    if owned
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(path))
    {
        return true;
    }

    external_roots.iter().any(|root| {
        path.to_ascii_lowercase()
            .starts_with(&root.to_ascii_lowercase())
    })
}

fn collect_disabled_scripts(scripts: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut stack = vec![scripts.to_path_buf()];

    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory).map_err(|error| error.to_string())?;
        for entry in entries.flatten() {
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "Managed paths cannot traverse links: {}",
                    path.to_string_lossy()
                ));
            }
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().ends_with(".ws.smr-disabled"))
            {
                files.push(path);
            }
        }
    }

    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory::{InventoryFileHash, InventoryMerge};

    fn unique_root(tag: &str) -> PathBuf {
        static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-recovery-{tag}-{}-{id}", std::process::id()))
    }

    fn external_source(directory: &str) -> InventoryFileHash {
        InventoryFileHash {
            source_directory: Some(directory.to_owned()),
            ..InventoryFileHash::default()
        }
    }

    #[test]
    fn unclaimed_disabled_copies_are_listed_and_owned_ones_skipped() {
        let base = unique_root("unclaimed");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/scripts")).unwrap();
        std::fs::create_dir_all(mods.join("modB/content")).unwrap();

        std::fs::write(mods.join("modA/content/scripts/old.ws.smr-disabled"), b"x").unwrap();
        std::fs::write(
            mods.join("modB/content/precompiled.rsblob.smr-disabled"),
            b"x",
        )
        .unwrap();
        // An active file at the original path keeps the copy with an issue.
        std::fs::write(mods.join("modA/content/scripts/kept.ws.smr-disabled"), b"x").unwrap();
        std::fs::write(mods.join("modA/content/scripts/kept.ws"), b"x").unwrap();
        // Not a script copy: skipped silently.
        std::fs::write(
            mods.join("modA/content/scripts/readme.txt.smr-disabled"),
            b"x",
        )
        .unwrap();

        let inventory = MergeInventorySnapshot::default();
        let result = find(
            mods.to_str().unwrap(),
            base.join("MergeInventory.xml").to_str().unwrap(),
            &inventory,
        );

        assert_eq!(result.unclaimed.len(), 2);
        assert!(result
            .unclaimed
            .iter()
            .any(|path| path.ends_with("old.ws.smr-disabled")));
        assert!(result
            .unclaimed
            .iter()
            .any(|path| path.ends_with("precompiled.rsblob.smr-disabled")));
        assert!(result
            .issues
            .iter()
            .any(|issue| issue.contains("An active script already exists")
                && issue.contains("kept.ws.smr-disabled")));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn inventory_ownership_and_external_roots_are_respected() {
        let base = unique_root("owned");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/scripts")).unwrap();
        std::fs::create_dir_all(mods.join("modExternal/content/scripts")).unwrap();

        let disabled = mods.join("modA/content/scripts/old.ws.smr-disabled");
        std::fs::write(&disabled, b"x").unwrap();
        std::fs::write(
            mods.join("modExternal/content/scripts/ext.ws.smr-disabled"),
            b"x",
        )
        .unwrap();

        let mut merge = InventoryMerge {
            relative_path: "old.ws".to_owned(),
            merged_mod_name: "modMerged".to_owned(),
            ..InventoryMerge::default()
        };
        merge.mods.push(InventoryFileHash {
            source_file_path: Some(disabled.to_string_lossy().into_owned()),
            ..InventoryFileHash::default()
        });

        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(merge);

        let result = find(
            mods.to_str().unwrap(),
            base.join("MergeInventory.xml").to_str().unwrap(),
            &inventory,
        );

        assert!(
            !result
                .unclaimed
                .iter()
                .any(|path| path.ends_with("old.ws.smr-disabled")),
            "owned copy is not unclaimed"
        );
        assert!(result
            .unclaimed
            .iter()
            .any(|path| path.ends_with("ext.ws.smr-disabled")));

        // An external source directory roots its own copies.
        let mut external = InventoryMerge::default();
        external
            .mods
            .push(external_source(mods.join("modExternal").to_str().unwrap()));
        inventory.merges.push(external);
        let result = find(
            mods.to_str().unwrap(),
            base.join("MergeInventory.xml").to_str().unwrap(),
            &inventory,
        );
        assert!(
            !result
                .unclaimed
                .iter()
                .any(|path| path.ends_with("ext.ws.smr-disabled")),
            "external root is excluded"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn load_errors_and_interrupted_updates_keep_everything() {
        let base = unique_root("guarded");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/scripts")).unwrap();
        std::fs::write(mods.join("modA/content/scripts/old.ws.smr-disabled"), b"x").unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        inventory.load_error = Some("unreadable".to_owned());
        let result = find(
            mods.to_str().unwrap(),
            base.join("MergeInventory.xml").to_str().unwrap(),
            &inventory,
        );
        assert!(result.unclaimed.is_empty());

        inventory.load_error = None;
        std::fs::write(base.join("MergeInventory.xml.pending"), b"").unwrap();
        let result = find(
            mods.to_str().unwrap(),
            base.join("MergeInventory.xml").to_str().unwrap(),
            &inventory,
        );
        assert!(result.unclaimed.is_empty());

        // Without recovery state, blob merges keep their copies with a reason.
        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(InventoryMerge {
            blob_merge_id: Some("0123456789abcdef0123456789abcdef".to_owned()),
            ..InventoryMerge::default()
        });
        std::fs::remove_file(base.join("MergeInventory.xml.pending")).unwrap();
        let result = find(
            mods.to_str().unwrap(),
            base.join("MergeInventory.xml").to_str().unwrap(),
            &inventory,
        );
        assert!(result.unclaimed.is_empty());
        assert!(result
            .issues
            .iter()
            .any(|issue| issue.contains("recovery information is missing")));

        let _ = std::fs::remove_dir_all(&base);
    }
}
