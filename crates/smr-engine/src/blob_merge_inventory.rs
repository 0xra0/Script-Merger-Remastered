//! Merge-inventory updates that follow the files a blob merge applies or
//! restores.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeInventory.cs`.

use std::collections::HashSet;
use std::path::Path;

use crate::blob_merge_adoption::{BlobMergeAdoption, BlobMergeAdoptionContext};
use crate::blob_merge_removal::output_path;
use crate::blob_merge_store::{
    manifest_id, previous_inventory, restored_output_paths, BlobMergeStore,
};
use crate::blob_merge_transaction::{
    self as transaction, AppliedBlobMerge, MergeInventoryChange, TransactionError,
};
use crate::blob_merge_workspace::verify_snapshot;
use crate::compiled_output_placement::settings_for;
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_build::{hash_file, safe_path, MergeBuildResult, MergeInputFile, MergeOutputFile};
use crate::merge_inventory::{
    InventoryFileHash, InventoryMerge, InventoryMergeKind, MergeInventorySnapshot,
};
use crate::merge_inventory_store::source_hash_file;
use crate::recovered_script_store::prune_for_inventory;

/// Errors from inventory updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMergeInventoryError {
    /// C# `IOException`.
    Io(String),
    /// C# `InvalidDataException`.
    InvalidData(String),
    /// C# `InvalidOperationException`.
    InvalidOperation(String),
    /// Transaction failures passed through.
    Transaction(TransactionError),
}

impl std::fmt::Display for BlobMergeInventoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) | Self::InvalidData(message) | Self::InvalidOperation(message) => {
                write!(formatter, "{message}")
            }
            Self::Transaction(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for BlobMergeInventoryError {}

impl From<TransactionError> for BlobMergeInventoryError {
    fn from(error: TransactionError) -> Self {
        Self::Transaction(error)
    }
}

fn io_error(message: impl Into<String>) -> BlobMergeInventoryError {
    BlobMergeInventoryError::Io(message.into())
}

fn invalid_data(message: impl Into<String>) -> BlobMergeInventoryError {
    BlobMergeInventoryError::InvalidData(message.into())
}

fn invalid_operation(message: impl Into<String>) -> BlobMergeInventoryError {
    BlobMergeInventoryError::InvalidOperation(message.into())
}

/// `DeletionPaths`: deleting all merges must also remove ordinary outputs
/// that blob removal would otherwise restore.
pub fn deletion_paths(
    inventory: &MergeInventorySnapshot,
    selected: &[InventoryMerge],
    delete_all: bool,
) -> HashSet<String> {
    let mut paths: HashSet<String> = selected
        .iter()
        .filter(|merge| delete_all || !merge.is_blob_merge())
        .map(output_path)
        .map(|path| path.to_ascii_lowercase())
        .collect();

    if !delete_all {
        return paths;
    }

    let retained: HashSet<String> = inventory
        .merges
        .iter()
        .filter(|merge| !merge.is_blob_merge())
        .map(output_path)
        .map(|path| path.to_ascii_lowercase())
        .filter(|path| !paths.contains(path))
        .collect();

    if let Some(restored) = restored_output_paths(inventory.blob_merge_state_xml.as_deref()).ok() {
        for path in restored {
            if !retained.contains(&path.to_ascii_lowercase()) {
                paths.insert(path.to_ascii_lowercase());
            }
        }
    }

    paths
}

/// `Apply`: replacing a blob merge can release ordinary merges it previously
/// used. Restore those records and replace the records still covered by the
/// new plan.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    loaded: &LoadedBlobMerge,
    adoption: &BlobMergeAdoption,
    adoption_context: &BlobMergeAdoptionContext<'_>,
    candidate: &MergeBuildResult,
    state: &str,
    workspace: Option<&str>,
    workspace_guards: &[MergeInputFile],
) -> Result<AppliedBlobMerge, BlobMergeInventoryError> {
    let mut guards: Vec<MergeInputFile> = adoption.guards.clone();
    guards.extend(workspace_guards.iter().cloned());
    verify_snapshot(loaded, false, &guards)
        .map_err(|error| BlobMergeInventoryError::Io(error.to_string()))?;

    let Some(inventory_path) = &loaded.inventory_path else {
        return Err(invalid_operation("The normal merge inventory is required."));
    };

    let mut inventory = if Path::new(inventory_path).is_file() {
        let bytes = std::fs::read(inventory_path).map_err(|error| io_error(error.to_string()))?;
        MergeInventorySnapshot::from_xml(&bytes).map_err(|error| invalid_data(error.to_string()))?
    } else {
        MergeInventorySnapshot::default()
    };

    if let Some(previous) = &loaded.previous {
        let previous_id = previous.manifest.id.clone();
        let indices: Vec<usize> = inventory
            .merges
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.blob_merge_id.as_deref() == Some(previous_id.as_str()))
            .map(|(index, _)| index)
            .collect();
        for index in indices.into_iter().rev() {
            inventory.remove_merge(index);
        }
    }

    if let Some(prior_inventory) = loaded
        .previous
        .as_ref()
        .and_then(|previous| previous.inventory.as_ref())
        .and_then(|sidecar| sidecar.previous.as_ref())
    {
        let original_inventory = MergeInventorySnapshot::from_xml(prior_inventory)
            .map_err(|error| invalid_data(error.to_string()))?;

        if let Some(previous) = &loaded.previous {
            for released in previous.restored_outputs.iter().flatten() {
                if candidate
                    .manifest
                    .outputs
                    .iter()
                    .any(|output| output.path.eq_ignore_ascii_case(&released.path))
                {
                    continue;
                }

                let original = original_inventory.merges.iter().find(|merge| {
                    format!(
                        "{}/content/scripts/{}",
                        merge.merged_mod_name,
                        merge.relative_path.replace('\\', "/")
                    )
                    .eq_ignore_ascii_case(&released.path.replace('\\', "/"))
                });

                if let Some(original) = original {
                    if !inventory.merges.iter().any(|entry| {
                        entry.merged_mod_name == original.merged_mod_name
                            && entry.relative_path == original.relative_path
                    }) {
                        inventory.add_merge(original.clone());
                    }
                }
            }
        }
    }

    for adopted in &adoption.merges {
        let indices: Vec<usize> = inventory
            .merges
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.merged_mod_name == adopted.merged_mod_name
                    && entry.relative_path == adopted.relative_path
            })
            .map(|(index, _)| index)
            .collect();
        for index in indices.into_iter().rev() {
            inventory.remove_merge(index);
        }
    }

    for output in &candidate.manifest.outputs {
        let relative = output.path.replace('\\', "/");
        let (mod_name, file) = match relative.split_once('/') {
            Some((mod_name, file)) => (mod_name, file),
            None => continue,
        };

        let file = if file.to_ascii_lowercase().starts_with("content/scripts/") {
            &file["content/scripts/".len()..]
        } else if file.to_ascii_lowercase().starts_with("content/") {
            &file["content/".len()..]
        } else {
            file
        };

        if inventory.merges.iter().any(|merge| {
            merge
                .relative_path
                .replace('\\', "/")
                .eq_ignore_ascii_case(file)
        }) {
            return Err(io_error(format!(
                "An existing merge already owns {file}. Remove that merge before rebuilding."
            )));
        }

        let mut entry = InventoryMerge {
            relative_path: file.replace('/', "\\"),
            merged_mod_name: mod_name.to_owned(),
            blob_merge_id: Some(candidate.manifest.id.clone()),
            ..InventoryMerge::default()
        };

        let owners: Vec<String> = output
            .mods
            .clone()
            .unwrap_or_else(|| candidate.manifest.mods.clone());
        for name in owners {
            let root = safe_path(Path::new(&loaded.mods_directory), &name)
                .map_err(|error| io_error(error.to_string()))?;
            let source = loaded
                .sources
                .iter()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(&name));
            let owned: Vec<&MergeInputFile> = candidate
                .manifest
                .inputs
                .iter()
                .filter(|input| {
                    let path = input.path.replace('\\', "/");
                    path.to_ascii_lowercase().starts_with(
                        &format!("{}/", root.to_string_lossy().replace('\\', "/"))
                            .to_ascii_lowercase(),
                    ) && (path.to_ascii_lowercase().ends_with(".ws")
                        || path.to_ascii_lowercase().ends_with(".rsblob"))
                })
                .collect();
            let normal = root
                .join("content")
                .join("scripts")
                .join(file.replace('/', "\\"))
                .to_string_lossy()
                .replace('\\', "/");
            let sources: Vec<&MergeInputFile> =
                if source.is_some_and(|source| !source.blobs.is_empty()) {
                    owned
                        .iter()
                        .filter(|input| input.path.to_ascii_lowercase().ends_with(".rsblob"))
                        .copied()
                        .collect()
                } else if owned
                    .iter()
                    .any(|input| input.path.replace('\\', "/").eq_ignore_ascii_case(&normal))
                {
                    owned
                        .iter()
                        .filter(|input| input.path.replace('\\', "/").eq_ignore_ascii_case(&normal))
                        .copied()
                        .collect()
                } else {
                    owned.iter().copied().collect()
                };

            for input in sources {
                let read = loaded.read_path(&input.path);
                let hash = source_hash_file(Path::new(&read))
                    .map_err(|error| io_error(error.to_string()))?;
                entry.mods.push(InventoryFileHash {
                    name: name.clone(),
                    hash: Some(hash),
                    source_file_path: Some(
                        input
                            .suppressed_path
                            .clone()
                            .unwrap_or_else(|| input.path.clone()),
                    ),
                    ..InventoryFileHash::default()
                });
            }
        }

        inventory.add_merge(entry);
    }

    let snapshot_input = loaded
        .snapshot
        .iter()
        .find(|input| transaction::paths_equal_ignore_case_public(&input.path, inventory_path))
        .ok_or_else(|| io_error("The merge inventory is not a reviewed input.".to_owned()))?;
    let expected = snapshot_input.sha256.clone();
    let content = inventory
        .to_xml()
        .map_err(|error| invalid_data(error.to_string()))?;
    let change = MergeInventoryChange {
        path: inventory_path.clone(),
        expected_hash: if expected.is_empty() {
            None
        } else {
            Some(expected.clone())
        },
        content,
    };

    let previous_text = if Path::new(&loaded.settings_path).is_file() {
        std::fs::read_to_string(&loaded.settings_path)
            .map_err(|error| io_error(error.to_string()))?
    } else {
        String::new()
    };
    let mut baseline = previous_text.clone();

    if loaded.previous.as_ref().is_some_and(|previous| {
        previous
            .manifest
            .outputs
            .iter()
            .any(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"))
    }) {
        let compiled = &loaded.previous.as_ref().unwrap().manifest.compiled_mod;
        baseline = transaction::strip_sections_public(&baseline, std::slice::from_ref(compiled));
    }

    let next = settings_for(&candidate.manifest, &baseline)
        .map_err(|error| invalid_operation(error.message().to_owned()))?;

    if loaded.previous.is_none() && adoption.merges.is_empty() {
        return transaction::apply(
            &candidate.directory.to_string_lossy(),
            &loaded.mods_directory,
            state,
            Some(&loaded.settings_path),
            if next == previous_text {
                None
            } else {
                Some(next.as_str())
            },
            Some(&change),
            workspace,
        )
        .map_err(BlobMergeInventoryError::from);
    }

    let replaceable = adoption.replaceable_outputs(adoption_context);
    let adoptions: Vec<MergeOutputFile> = adoption
        .merges
        .iter()
        .map(|merge| {
            let relative = std::path::Path::new(&loaded.loose_mod_name)
                .join("content")
                .join("scripts")
                .join(merge.relative_path.replace('/', "\\"))
                .to_string_lossy()
                .into_owned();
            let hash = replaceable
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(&relative))
                .map(|(_, value)| value.clone())
                .unwrap_or_default();
            MergeOutputFile {
                path: relative,
                sha256: hash,
                mods: Some(
                    merge
                        .mods
                        .iter()
                        .map(|source| source.name.clone())
                        .collect(),
                ),
            }
        })
        .collect();

    // Treat the adopted ordinary outputs as the previous merge so Replace
    // saves their contents for restoration.
    let initial: Option<AppliedBlobMerge> = if loaded.previous.is_none() {
        let mut manifest = candidate.manifest.clone();
        manifest.id = transaction::new_guid();
        manifest.outputs = adoptions.clone();
        let adopted_names: HashSet<String> = adoption
            .merges
            .iter()
            .flat_map(|merge| merge.mods.iter().map(|source| source.name.clone()))
            .collect();
        manifest.mods = candidate
            .manifest
            .mods
            .iter()
            .filter(|name| {
                adoption.merges.iter().any(|merge| {
                    merge
                        .mods
                        .iter()
                        .any(|source| source.name.eq_ignore_ascii_case(name))
                })
            })
            .cloned()
            .collect();
        let _ = adopted_names;
        manifest.inputs = candidate
            .manifest
            .inputs
            .iter()
            .map(|input| MergeInputFile {
                suppressed_path: None,
                read_path: None,
                ..input.clone()
            })
            .collect();

        let settings_bytes = if Path::new(&loaded.settings_path).is_file() {
            Some(
                std::fs::read(&loaded.settings_path)
                    .map_err(|error| io_error(error.to_string()))?,
            )
        } else {
            None
        };
        let inventory_bytes =
            std::fs::read(inventory_path).map_err(|error| io_error(error.to_string()))?;

        Some(AppliedBlobMerge {
            manifest,
            previous_settings: settings_bytes,
            applied_settings_hash: loaded.settings_hash.clone(),
            settings_path: Some(loaded.settings_path.clone()),
            inventory: Some(transaction::MergeSidecarState {
                path: inventory_path.clone(),
                previous: Some(inventory_bytes),
                applied_hash: expected,
            }),
            created_directories: Some(Vec::new()),
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        })
    } else {
        None
    };

    transaction::replace(
        &candidate.directory.to_string_lossy(),
        &loaded.mods_directory,
        state,
        Some(&loaded.settings_path),
        if next == previous_text {
            None
        } else {
            Some(next.as_str())
        },
        &change,
        loaded.state_hash.as_deref().unwrap_or(""),
        &replaceable,
        &reconcile,
        workspace,
        loaded.removed_mods.as_deref(),
        None,
        initial.as_ref(),
        if loaded.previous.is_some() {
            Some(&adoptions)
        } else {
            None
        },
    )
    .map_err(BlobMergeInventoryError::from)
}

/// `Reconcile`: when a blob merge is restored or rolled back, put its adopted
/// ordinary merge records back too.
pub fn reconcile(current: Option<&[u8]>, id: &str) -> Option<Vec<u8>> {
    let bytes = current?;

    let mut inventory = match MergeInventorySnapshot::from_xml(bytes) {
        Ok(inventory) => inventory,
        Err(_) => return Some(bytes.to_vec()),
    };

    let indices: Vec<usize> = inventory
        .merges
        .iter()
        .enumerate()
        .filter(|(_, merge)| merge.blob_merge_id.as_deref() == Some(id))
        .map(|(index, _)| index)
        .collect();
    for index in indices.into_iter().rev() {
        inventory.remove_merge(index);
    }

    if let Some(state) = inventory.blob_merge_state_xml.clone() {
        // The Rust state element carries the applied state as JSON text. The
        // stored fragment is element-relative, so wrap it in a document before
        // reading it through the typed reader.
        let mut wrapped: Vec<u8> = Vec::with_capacity(state.len() + 34);
        wrapped.extend_from_slice(b"<MergeInventory>");
        wrapped.extend_from_slice(&state);
        wrapped.extend_from_slice(b"</MergeInventory>");
        if let Ok(applied) = transaction::read_state_element(&wrapped) {
            if applied.manifest.id == id {
                if applied.inventory.is_some() {
                    if let Ok(originals) = decode_previous_inventory(&wrapped) {
                        let paths: HashSet<String> = applied
                            .restored_outputs
                            .iter()
                            .flatten()
                            .map(|output| output.path.to_ascii_lowercase())
                            .collect();

                        for original in originals.merges.iter().filter(|merge| {
                            !merge.is_blob_merge()
                                && paths.contains(&output_path(merge).to_ascii_lowercase())
                        }) {
                            if !inventory.merges.iter().any(|merge| {
                                output_path(merge).eq_ignore_ascii_case(&output_path(original))
                            }) {
                                inventory.add_merge(original.clone());
                            }
                        }
                    }
                }

                inventory.blob_merge_state_xml = None;
                inventory.blob_merge_state_present = false;
            }
        } else if manifest_id(&wrapped).as_deref() == Some(id) {
            // A foreign state element shape still clears by id.
            inventory.blob_merge_state_xml = None;
            inventory.blob_merge_state_present = false;
        }
    }

    inventory.to_xml().ok().or_else(|| Some(bytes.to_vec()))
}

/// Decode the previous-inventory bytes recorded in the applied state element.
fn decode_previous_inventory(state: &[u8]) -> Result<MergeInventorySnapshot, String> {
    transaction::read_state_sidecar_previous(state).and_then(|bytes| {
        MergeInventorySnapshot::from_xml(&bytes).map_err(|error| error.to_string())
    })
}

/// `IsRegistered`: the inventory must carry exactly the applied outputs.
pub fn is_registered(applied: &AppliedBlobMerge) -> Result<bool, BlobMergeInventoryError> {
    let Some(inventory_state) = &applied.inventory else {
        return Ok(true);
    };

    let inventory = if Path::new(&inventory_state.path).is_file() {
        let bytes =
            std::fs::read(&inventory_state.path).map_err(|error| io_error(error.to_string()))?;
        MergeInventorySnapshot::from_xml(&bytes).map_err(|error| invalid_data(error.to_string()))?
    } else {
        MergeInventorySnapshot::default()
    };

    let entries: Vec<&InventoryMerge> = inventory
        .merges
        .iter()
        .filter(|merge| merge.blob_merge_id.as_deref() == Some(applied.manifest.id.as_str()))
        .collect();

    Ok(entries.len() == applied.manifest.outputs.len()
        && applied.manifest.outputs.iter().all(|output| {
            entries.iter().any(|merge| {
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
                .eq_ignore_ascii_case(&output.path.replace('\\', "/"))
            })
        }))
}

/// `Restore`: recover interrupted updates, restore the applied merge and prune
/// recovered exports.
pub fn restore(
    mods_directory: &str,
    settings_path: &str,
    inventory_path: &str,
    removed_mods: Option<&[String]>,
) -> Result<(), BlobMergeInventoryError> {
    let store = BlobMergeStore::new(inventory_path);

    if store.has_interrupted_update() {
        transaction::recover_interrupted(
            store.inventory_path(),
            Some(settings_path),
            Some(mods_directory),
            None,
            Some(inventory_path),
        )
        .map_err(BlobMergeInventoryError::from)?;
    }

    if transaction::has_state(store.inventory_path()) {
        transaction::restore(
            store.inventory_path(),
            Some(settings_path),
            Some(mods_directory),
            Some(&reconcile),
            Some(inventory_path),
            removed_mods.unwrap_or(&[]),
            &std::collections::HashMap::new(),
        )
        .map_err(BlobMergeInventoryError::from)?;
    }

    prune_for_inventory(inventory_path, &std::collections::HashMap::new());
    Ok(())
}

/// Convenience wrapper mirroring the C# `File.Exists` hash contract.
pub fn hash_path(path: &str) -> Result<String, BlobMergeInventoryError> {
    hash_file(Path::new(path)).map_err(|error| io_error(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_merge_transaction::{set_inventory_state, AppliedBlobMerge, MergeSidecarState};
    use crate::merge_build::{BlobMergeManifest, MergeOutputFile};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-bminv-{tag}-{}-{id}", std::process::id()))
    }

    fn manifest(id: &str) -> BlobMergeManifest {
        BlobMergeManifest {
            id: id.to_owned(),
            mods_root: "/mods".to_owned(),
            loose_mod: "modLooseOne".to_owned(),
            compiled_mod: "modCompiledOne".to_owned(),
            compiled_priority: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            mods: vec!["modAlpha".to_owned()],
            settings_sha256: None,
            schema: crate::merge_build::MANIFEST_SCHEMA,
            shared_loose_folder: false,
            vanilla_baseline: None,
        }
    }

    fn inventory_xml(merges: &str) -> Vec<u8> {
        format!("<MergeInventory><Merge>{merges}</Merge></MergeInventory>").into_bytes()
    }

    fn merge(relative: &str, mod_name: &str, blob_id: Option<&str>) -> String {
        let blob = blob_id
            .map(|id| format!("<BlobMergeId>{id}</BlobMergeId>"))
            .unwrap_or_default();
        format!(
            "<RelativePath>{relative}</RelativePath><MergedModName>{mod_name}</MergedModName>{blob}"
        )
    }

    #[test]
    fn deletion_paths_cover_retained_and_restored_outputs() {
        let mut inventory = MergeInventorySnapshot::from_xml(&inventory_xml(&merge(
            "a.ws",
            "modLooseOne",
            Some("0123456789abcdef0123456789abcdef"),
        )))
        .unwrap();
        inventory.merges.push(InventoryMerge {
            relative_path: "b.ws".to_owned(),
            merged_mod_name: "modLooseOne".to_owned(),
            blob_merge_id: None,
            mods: Vec::new(),
            bundle_name: None,
        });

        // Selecting only the blob merge without delete-all removes nothing.
        let paths = deletion_paths(&inventory, &inventory.merges[..1], false);
        assert!(paths.is_empty());

        // With delete-all every selected record is deleted; the ordinary
        // record is selected here, so it is deleted too.
        let all = deletion_paths(&inventory, &inventory.merges, true);
        assert!(all.contains("modlooseone/content/scripts/a.ws"));
        assert!(all.contains("modlooseone/content/scripts/b.ws"));

        // A retained ordinary record that is not selected stays out.
        let blob_only = deletion_paths(&inventory, &inventory.merges[..1], true);
        assert!(blob_only.contains("modlooseone/content/scripts/a.ws"));
        assert!(!blob_only.contains("modlooseone/content/scripts/b.ws"));

        // A restored output not covered by a retained record is deleted too.
        inventory.blob_merge_state_present = true;
        inventory.blob_merge_state_xml = Some(
            br#"<BlobMergeState><RestoredOutputs><Entry><Path>modLooseOne/content/scripts/c.ws</Path></Entry></RestoredOutputs></BlobMergeState>"#.to_vec(),
        );
        let all = deletion_paths(&inventory, &inventory.merges, true);
        assert!(all.contains("modlooseone/content/scripts/c.ws"));
    }

    #[test]
    fn reconcile_removes_the_merge_and_restores_adopted_records() {
        let base = unique_root("reconcile");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let id = "0123456789abcdef0123456789abcdef";
        // The previous inventory holds an ordinary merge for a restored output.
        let previous_inventory = inventory_xml(&merge("c.ws", "modLooseOne", None));
        // The applied state's sidecar records that previous inventory.
        let applied = AppliedBlobMerge {
            manifest: manifest(id),
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: Some(MergeSidecarState {
                path: "/inventory/MergeInventory.xml".to_owned(),
                previous: Some(previous_inventory.clone()),
                applied_hash: "0".repeat(64),
            }),
            created_directories: None,
            workspace: None,
            restored_outputs: Some(vec![crate::blob_merge_transaction::MergeRestoredOutput {
                path: "modLooseOne/content/scripts/c.ws".to_owned(),
                storage_path: "original-outputs-x/modLooseOne/content/scripts/c.ws".to_owned(),
                sha256: "0".repeat(64),
            }]),
            inventory_embedded: true,
        };

        let inventory = MergeInventorySnapshot::from_xml(&inventory_xml(&merge(
            "a.ws",
            "modLooseOne",
            Some(id),
        )))
        .unwrap();
        // Splice the state element into the merge-bearing inventory.
        let spliced = set_inventory_state(&inventory.to_xml().unwrap(), Some(&applied)).unwrap();

        let reconciled = reconcile(Some(&spliced), id).unwrap();
        let restored = MergeInventorySnapshot::from_xml(&reconciled).unwrap();

        // The blob merge record is gone.
        assert!(!restored
            .merges
            .iter()
            .any(|entry| entry.blob_merge_id.as_deref() == Some(id)));
        // The adopted ordinary merge came back.
        assert!(restored
            .merges
            .iter()
            .any(|entry| entry.relative_path == "c.ws" && entry.merged_mod_name == "modLooseOne"));
        // The state element is cleared.
        assert!(!restored.blob_merge_state_present);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn is_registered_requires_matching_outputs() {
        let base = unique_root("registered");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let inventory_path = base.join("MergeInventory.xml");

        let mut applied = AppliedBlobMerge {
            manifest: manifest("0123456789abcdef0123456789abcdef"),
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: Some(MergeSidecarState {
                path: inventory_path.to_string_lossy().into_owned(),
                previous: None,
                applied_hash: "0".repeat(64),
            }),
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        };
        applied.manifest.outputs.push(MergeOutputFile {
            path: "modLooseOne/content/scripts/a.ws".to_owned(),
            sha256: "0".repeat(64),
            mods: None,
        });

        // No inventory sidecar at all counts as registered.
        assert!(is_registered(&AppliedBlobMerge {
            inventory: None,
            ..applied.clone()
        })
        .unwrap());

        // An empty inventory does not match the applied outputs.
        std::fs::write(&inventory_path, inventory_xml("")).unwrap();
        assert!(!is_registered(&applied).unwrap());

        // The matching record registers the merge.
        std::fs::write(
            &inventory_path,
            inventory_xml(&merge(
                "a.ws",
                "modLooseOne",
                Some("0123456789abcdef0123456789abcdef"),
            )),
        )
        .unwrap();
        assert!(is_registered(&applied).unwrap());

        let _ = std::fs::remove_dir_all(&base);
    }
}
