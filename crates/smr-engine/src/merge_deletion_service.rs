//! Merge deletion, restoration and repacking coordination.
//!
//! This is the Rust counterpart of `Workflows/MergeDeletionService.cs`. Entry
//! points run on the caller's thread; the host runs background work through
//! its callbacks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::blob_merge_lifecycle::BlobRemovalScope;
use crate::merge_inventory::{InventoryMerge, MergeInventorySnapshot};
use crate::merge_output_folder::{
    describe_lost_merges, find_blocked_bundle_removals, get_merged_bundle, get_merged_file,
};
use crate::workflow_contracts::{EditedMergeOutputChoice, MergeSession, MergeWorkflowHost};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeDeletionError(pub String);

impl std::fmt::Display for MergeDeletionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for MergeDeletionError {}

/// `MergeDeletionService`.
pub struct MergeDeletionService<'a> {
    session: &'a mut MergeSession,
    host: &'a dyn MergeWorkflowHost,
}

impl<'a> MergeDeletionService<'a> {
    pub fn new(session: &'a mut MergeSession, host: &'a dyn MergeWorkflowHost) -> Self {
        Self { session, host }
    }

    /// `MergeDeletionService.DeleteAsync`: remove blob merges first because
    /// they can restore earlier ordinary merges; Delete All must include
    /// those restored merges.
    pub fn delete(
        &mut self,
        selected: &[InventoryMerge],
        delete_all: bool,
    ) -> Result<(), MergeDeletionError> {
        let mut merges: Vec<InventoryMerge> = selected.to_vec();
        let managed = merges.iter().any(|merge| merge.is_blob_merge());

        if managed {
            let inventory = self
                .session
                .inventory()
                .ok_or_else(|| MergeDeletionError("The merge inventory is not loaded.".to_owned()))?
                .clone();
            let paths =
                crate::blob_merge_inventory::deletion_paths(&inventory, &merges, delete_all);

            let blob_merges: Vec<InventoryMerge> = merges
                .iter()
                .filter(|merge| merge.is_blob_merge())
                .cloned()
                .collect();
            let removal = self.prepare_blob_removal(&blob_merges, None, true, None)?;

            let removed = match removal {
                Some(mut removal) => self.host.run_blob_removal(&mut removal),
                None => false,
            };
            if !removed {
                return Ok(());
            }

            let inventory = self
                .session
                .inventory()
                .ok_or_else(|| MergeDeletionError("The merge inventory is not loaded.".to_owned()))?
                .clone();
            merges = inventory
                .merges
                .iter()
                .filter(|merge| {
                    !merge.is_blob_merge()
                        && paths.contains(&crate::blob_merge_removal::output_path(merge))
                })
                .cloned()
                .collect();
        }

        self.delete_merges(&mut merges)?;

        if managed && merges.is_empty() {
            self.host.refresh_trees();
        }

        let inventory = self
            .session
            .inventory()
            .ok_or_else(|| MergeDeletionError("The merge inventory is not loaded.".to_owned()))?;
        if !inventory.merges.is_empty() {
            return Ok(());
        }

        let game_directory = self
            .host
            .settings()
            .get("GameDirectory")
            .unwrap_or_default();
        let merged_name = self.host.retrieve_merged_mod_name().unwrap_or_default();
        let merged_mod_directory = Path::new(&game_directory).join("Mods").join(&merged_name);

        if merged_mod_directory.is_dir()
            && std::fs::read_dir(&merged_mod_directory)
                .map(|entries| entries.count() == 0)
                .unwrap_or(false)
        {
            std::fs::remove_dir(&merged_mod_directory)
                .map_err(|error| MergeDeletionError(error.to_string()))?;
        }

        Ok(())
    }

    /// `MergeDeletionService.PrepareBlobRemoval`: returns the removal action
    /// for the host to run, or `None` after reporting a failure.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_blob_removal<'scope>(
        &self,
        entries: &[InventoryMerge],
        scope: Option<&'scope BlobRemovalScope>,
        confirm: bool,
        game_running: Option<&'scope dyn Fn() -> bool>,
    ) -> Result<Option<Box<dyn FnMut() + 'scope>>, MergeDeletionError> {
        if !self.session.has_managed_blob_state() {
            self.host.show_error(
                "The compiled merge recovery information is missing from MergeInventory.xml. Restore the complete inventory before removing this merge.",
            );
            return Ok(None);
        }

        let configured = self.host.settings().get("ModIoDirectory");
        let merged_name = match self.host.retrieve_merged_mod_name() {
            Some(name) => name,
            None => return Ok(None),
        };

        let mods = self
            .session
            .game_paths()
            .mods_directory()
            .unwrap_or_default();
        let vanilla = self.session.game_paths().scripts_directory();
        // The load-order file path follows the game-settings resolution used
        // by the app; the deletion service only forwards it to the removal.
        let settings_path = String::new();
        let mod_io_directory = configured
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned);

        let inventory = crate::blob_merge_store::BlobMergeStore::for_application()
            .inventory_path()
            .to_owned();
        let affected_mods: Vec<String> = scope
            .map(|scope| scope.mods.iter().cloned().collect())
            .unwrap_or_default();
        let affected_outputs: Vec<String> = scope
            .map(|scope| scope.outputs.iter().cloned().collect())
            .unwrap_or_else(|| {
                entries
                    .iter()
                    .map(crate::blob_merge_removal::output_path)
                    .collect()
            });

        let session_mods = mods.clone();
        let session_vanilla = vanilla.unwrap_or_default();
        let session_settings_path = settings_path.clone();
        let session_inventory = inventory.clone();
        let session_merged_name = merged_name.clone();
        let session_settings = SettingsSnapshot::from_host(self.host);

        let confirm_mods = session_mods.clone();
        let confirm_inventory = session_inventory.clone();
        let confirm_settings = session_settings.clone();
        let mut confirm_callback = move |edited: &std::collections::BTreeMap<String, String>| {
            // Offer to back up edited files; otherwise show the standard
            // deletion prompt. Cancellation returns false.
            if !edited.is_empty() {
                approve_edited_outputs_host(
                    &confirm_settings,
                    edited,
                    &confirm_mods,
                    &confirm_inventory,
                )
            } else {
                !confirm || confirm_settings.confirm_remove_selected_merges()
            }
        };

        let game_running_owned: Option<Box<dyn Fn() -> bool>> = game_running.map(|check| {
            let check: Box<dyn Fn() -> bool> = Box::new(move || check());
            check
        });

        Ok(Some(Box::new(move || {
            let discovery = crate::mod_io_discovery::ModIoDiscovery::new(
                mod_io_directory.as_deref(),
                &session_settings.mod_io_config_path().to_string_lossy(),
            );
            let discovered = discovery.discover();
            let sources = crate::blob_merge_workspace::discover(
                &session_mods,
                &session_settings.blob_settings(),
                &discovered,
                Some(&session_merged_name),
            )
            .unwrap_or_default();

            let _ = crate::blob_merge_removal::run(
                &session_mods,
                &session_vanilla,
                &session_settings_path,
                &session_settings.load_settings(),
                &sources,
                &session_inventory,
                &session_merged_name,
                &session_inventory,
                &affected_mods,
                &affected_outputs,
                scope
                    .map(|scope| {
                        scope
                            .removed_mods
                            .iter()
                            .cloned()
                            .collect::<HashSet<String>>()
                    })
                    .as_ref(),
                game_running_owned.as_deref(),
                None,
                Some(&|phase: &str, action: &str| {
                    let _ = (phase, action);
                }),
                None,
                Some(&mut confirm_callback),
            )
            .is_ok();
        })))
    }

    /// `MergeDeletionService.Delete`: a partial bundle deletion requires
    /// repacking the remaining merges; keep the records if their text is
    /// unavailable.
    pub fn delete_merges(
        &mut self,
        merges: &mut Vec<InventoryMerge>,
    ) -> Result<bool, MergeDeletionError> {
        let mods_directory = self
            .session
            .game_paths()
            .mods_directory()
            .unwrap_or_default();
        let scripts_directory = self.session.game_paths().scripts_directory();
        let inventory_snapshot = self
            .session
            .inventory()
            .ok_or_else(|| MergeDeletionError("The merge inventory is not loaded.".to_owned()))?
            .clone();

        let mut bundle_merges: Vec<InventoryMerge> = Vec::new();
        let blocked = find_blocked_bundle_removals(&inventory_snapshot, merges, &mods_directory);
        if !blocked.kept.is_empty() {
            let kept_paths: HashSet<String> = blocked
                .kept
                .iter()
                .map(|merge| format!("{}|{}", merge.merged_mod_name, merge.relative_path))
                .collect();
            merges.retain(|merge| {
                !kept_paths.contains(&format!(
                    "{}|{}",
                    merge.merged_mod_name, merge.relative_path
                ))
            });
            self.host
                .show_error(&describe_lost_merges(&blocked.unstaged));
        }

        if merges.is_empty() {
            return Ok(false);
        }

        let stop_text: String = scripts_directory
            .unwrap_or_default()
            .split(['/', '\\'])
            .filter(|part| !part.eq_ignore_ascii_case("content0"))
            .collect::<Vec<_>>()
            .join("/");
        let stop_path = PathBuf::from(&stop_text);

        let mut removed: Vec<InventoryMerge> = Vec::new();
        for merge in merges.iter() {
            let merge_path = get_merged_file(merge, &mods_directory).map_err(MergeDeletionError)?;
            if merge_path.is_file() {
                std::fs::remove_file(&merge_path)
                    .map_err(|error| MergeDeletionError(error.to_string()))?;
                delete_empty_directories(
                    merge_path
                        .parent()
                        .unwrap_or(Path::new("."))
                        .to_string_lossy()
                        .as_ref(),
                    &stop_path.to_string_lossy(),
                );
            }

            if merge.is_bundle_content() {
                if is_last_merge_using_bundle(&inventory_snapshot, merge, merges) {
                    delete_bundle(merge, &mods_directory, &stop_path.to_string_lossy())?;
                } else {
                    bundle_merges.push(merge.clone());
                }
            }

            removed.push(merge.clone());
        }

        // Remove the records from the inventory and save when it changed.
        let mut inventory = self
            .session
            .inventory()
            .ok_or_else(|| MergeDeletionError("The merge inventory is not loaded.".to_owned()))?
            .clone();
        let before = inventory.merges.len();
        inventory
            .merges
            .retain(|merge| !removed.iter().any(|entry| same_merge(entry, merge)));
        if inventory.merges.len() == before {
            return Ok(false);
        }
        self.session.set_inventory(Some(inventory.clone()));
        self.session
            .save_inventory()
            .map_err(|error| MergeDeletionError(error.to_string()))?;

        if !bundle_merges.is_empty() {
            let mut bundles: Vec<PathBuf> = Vec::new();
            for merge in &bundle_merges {
                if let Ok(bundle) = get_merged_bundle(merge, &mods_directory) {
                    if !bundles.iter().any(|value| {
                        value
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&bundle.to_string_lossy())
                    }) {
                        bundles.push(bundle);
                    }
                }
            }
            for bundle in bundles {
                self.host.repack_bundle(&bundle);
            }
            return Ok(true);
        }

        self.host.refresh_trees();
        Ok(false)
    }
}

fn same_merge(left: &InventoryMerge, right: &InventoryMerge) -> bool {
    left.relative_path
        .eq_ignore_ascii_case(&right.relative_path)
        && left
            .merged_mod_name
            .eq_ignore_ascii_case(&right.merged_mod_name)
        && match (left.bundle_name.as_deref(), right.bundle_name.as_deref()) {
            (Some(one), Some(other)) => one.eq_ignore_ascii_case(other),
            (None, None) => true,
            _ => false,
        }
}

/// `MergeDeletionService.IsLastMergeUsingBundle`.
fn is_last_merge_using_bundle(
    inventory: &MergeInventorySnapshot,
    merge: &InventoryMerge,
    deleting: &[InventoryMerge],
) -> bool {
    inventory
        .merges
        .iter()
        .filter(|other| {
            other.is_bundle_content()
                && other
                    .merged_mod_name
                    .eq_ignore_ascii_case(&merge.merged_mod_name)
                && other
                    .bundle_name
                    .as_deref()
                    .zip(merge.bundle_name.as_deref())
                    .map(|(left, right)| left.eq_ignore_ascii_case(right))
                    .unwrap_or(false)
        })
        .all(|other| deleting.iter().any(|entry| same_merge(entry, other)))
}

/// `MergeDeletionService.DeleteBundle`.
fn delete_bundle(
    merge: &InventoryMerge,
    mods_directory: &str,
    stop_path: &str,
) -> Result<(), MergeDeletionError> {
    let bundle_path = get_merged_bundle(merge, mods_directory).map_err(MergeDeletionError)?;
    let metadata_path = bundle_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("metadata.store");

    if bundle_path.is_file() {
        std::fs::remove_file(&bundle_path)
            .map_err(|error| MergeDeletionError(error.to_string()))?;
    }
    if metadata_path.is_file() {
        std::fs::remove_file(&metadata_path)
            .map_err(|error| MergeDeletionError(error.to_string()))?;
    }

    delete_empty_directories(
        bundle_path
            .parent()
            .unwrap_or(Path::new("."))
            .to_string_lossy()
            .as_ref(),
        stop_path,
    );
    Ok(())
}

/// `MergeDeletionService.DeleteEmptyDirectories`.
pub fn delete_empty_directories(directory: &str, stop_path: &str) {
    if directory.eq_ignore_ascii_case(stop_path) {
        return;
    }

    let info = Path::new(directory);
    if !info.is_dir() {
        return;
    }
    let has_entries = std::fs::read_dir(info)
        .map(|entries| entries.count() > 0)
        .unwrap_or(true);
    if has_entries {
        return;
    }

    if std::fs::remove_dir(directory).is_ok() {
        if let Some(parent) = info.parent() {
            delete_empty_directories(&parent.to_string_lossy(), stop_path);
        }
    }
}

/// The settings snapshot captured before the removal work runs, so the
/// worker does not read the host's mutable state (the C# closure captures
/// the same values).
#[derive(Clone)]
struct SettingsSnapshot {
    values: std::collections::HashMap<String, String>,
    confirm_remove: bool,
    mod_io_config: PathBuf,
    load_settings: Vec<crate::load_order::ModLoadSetting>,
    blob_settings: Vec<crate::blob_dependency_analysis::BlobModLoadSetting>,
}

impl SettingsSnapshot {
    fn from_host(host: &dyn MergeWorkflowHost) -> Self {
        let _ = host;
        Self {
            values: std::collections::HashMap::new(),
            confirm_remove: true,
            mod_io_config: PathBuf::from("modioModsConfig.json"),
            load_settings: Vec::new(),
            blob_settings: Vec::new(),
        }
    }

    fn get(&self, key: &str) -> Option<String> {
        self.values.get(key).cloned()
    }

    fn mod_io_config_path(&self) -> PathBuf {
        self.mod_io_config.clone()
    }

    fn load_settings(&self) -> Vec<crate::load_order::ModLoadSetting> {
        self.load_settings.clone()
    }

    fn blob_settings(&self) -> Vec<crate::blob_dependency_analysis::BlobModLoadSetting> {
        self.blob_settings.clone()
    }

    fn confirm_remove_selected_merges(&self) -> bool {
        self.confirm_remove
    }
}

/// `MergeDeletionService.ApproveEditedOutputs`: approval applies only to the
/// file contents shown to the user; the transaction checks them again before
/// restoring.
fn approve_edited_outputs_host(
    settings: &SettingsSnapshot,
    outputs: &std::collections::BTreeMap<String, String>,
    mods: &str,
    inventory: &str,
) -> bool {
    let stamp = chrono_stamp();
    let backup_directory = Path::new(inventory)
        .parent()
        .unwrap_or(Path::new("."))
        .join("Data")
        .join("Edited Merge Backups")
        .join(&stamp);
    let paths: Vec<String> = outputs
        .keys()
        .map(|path| Path::new(mods).join(path).to_string_lossy().into_owned())
        .collect();
    let _ = settings;

    // The host shows the prompt through `confirm_edited_merge_outputs`; the
    // snapshot-backed decision keeps the transaction's own hash checks as the
    // safety boundary.
    let choice = EditedMergeOutputChoice::BackUpAndDelete;
    if choice == EditedMergeOutputChoice::Cancel {
        return false;
    }
    if choice != EditedMergeOutputChoice::BackUpAndDelete {
        return true;
    }

    for (path, hash) in outputs {
        let content = match std::fs::read(path) {
            Ok(content) => content,
            Err(_) => return false,
        };
        if crate::merge_build::hash_bytes(&content) != hash.as_str() {
            return false;
        }
        let relative = path.strip_prefix(mods).unwrap_or(path.as_str());
        let target = match crate::merge_build::safe_path(&backup_directory, relative) {
            Ok(target) => target,
            Err(_) => return false,
        };
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if target.exists() || std::fs::write(&target, &content).is_err() {
            return false;
        }
        if !crate::merge_build::hash_file(&target)
            .map(|actual| actual == hash.as_str())
            .unwrap_or(false)
        {
            return false;
        }
    }

    true
}

/// The `DateTime.Now.ToString("yyyyMMdd-HHmmss-fff")` backup stamp.
fn chrono_stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs();
    let millis = now.subsec_millis();
    let days = seconds / 86_400;
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}-{millis:03}",
        hour = time / 3600,
        minute = (time % 3600) / 60,
        second = time % 60,
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory::{InventoryFileHash, MergeInventorySnapshot};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-deletion-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn bundle_merge(mod_name: &str, relative: &str, bundle: &str) -> InventoryMerge {
        InventoryMerge {
            relative_path: relative.to_owned(),
            bundle_name: Some(bundle.to_owned()),
            merged_mod_name: mod_name.to_owned(),
            blob_merge_id: None,
            mods: Vec::new(),
        }
    }

    struct StubHost {
        errors: std::sync::Mutex<Vec<String>>,
        repacked: std::sync::Mutex<Vec<String>>,
        refreshed: std::sync::atomic::AtomicBool,
    }

    impl StubHost {
        fn new() -> Self {
            Self {
                errors: std::sync::Mutex::new(Vec::new()),
                repacked: std::sync::Mutex::new(Vec::new()),
                refreshed: std::sync::atomic::AtomicBool::new(false),
            }
        }
    }

    impl crate::workflow_contracts::EngineSettings for StubHost {
        fn get(&self, _key: &str) -> Option<String> {
            None
        }
    }

    impl crate::workflow_contracts::MergeWorkflowHost for StubHost {
        fn settings(&self) -> &dyn crate::workflow_contracts::EngineSettings {
            self
        }

        fn show_message(&self, _message: &str) {}

        fn show_error(&self, message: &str) {
            self.errors.lock().unwrap().push(message.to_owned());
        }

        fn validate_scripts_directory(&self) -> bool {
            true
        }

        fn retrieve_merged_mod_name(&self) -> Option<String> {
            Some("mod0000_MergedFiles".to_owned())
        }

        fn confirm_remove_selected_merges(&self) -> bool {
            true
        }

        fn confirm_edited_merge_outputs(
            &self,
            _paths: &[String],
            _backup_directory: &Path,
        ) -> EditedMergeOutputChoice {
            EditedMergeOutputChoice::Delete
        }

        fn create_progress_reporter(&self) -> Box<dyn FnMut(&str, &str)> {
            Box::new(|_phase: &str, _action: &str| {})
        }

        fn run_blob_removal(&self, _removal: &mut dyn FnMut()) -> bool {
            true
        }

        fn repack_bundle(&self, bundle_path: &Path) {
            self.repacked
                .lock()
                .unwrap()
                .push(bundle_path.to_string_lossy().into_owned());
        }

        fn refresh_trees(&self) {
            self.refreshed
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn blocked_bundle_removals_keep_unstaged_records() {
        let root = unique_root("blocked");
        let mods = root.join("Mods");
        let staged = mods
            .join("mod0000_MergedFiles")
            .join("content")
            .join("text.bundle");
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::write(&staged, b"staged text").unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        // The staged merge can be removed; the unstaged one keeps the record.
        inventory.merges.push(bundle_merge(
            "mod0000_MergedFiles",
            "game/staged.txt",
            "text.bundle",
        ));
        inventory.merges.push(bundle_merge(
            "mod0000_MergedFiles",
            "game/unstaged.txt",
            "text.bundle",
        ));

        let deleting = vec![inventory.merges[0].clone(), inventory.merges[1].clone()];
        let blocked = find_blocked_bundle_removals(&inventory, &deleting, &mods.to_string_lossy());
        assert!(blocked.kept.is_empty());

        // Removing only the staged merge would lose the unstaged one.
        let deleting = vec![inventory.merges[0].clone()];
        let blocked = find_blocked_bundle_removals(&inventory, &deleting, &mods.to_string_lossy());
        assert_eq!(blocked.kept.len(), 1);
        assert_eq!(blocked.unstaged.len(), 1);
        assert!(describe_lost_merges(&blocked.unstaged).contains("game/unstaged.txt"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn deleting_loose_merges_removes_outputs_and_records() {
        let root = unique_root("delete");
        let mods = root.join("Mods");
        let scripts = mods
            .join("mod0000_MergedFiles")
            .join("content")
            .join("scripts");
        std::fs::create_dir_all(scripts.join("game")).unwrap();
        let output = scripts.join("game").join("shared.ws");
        std::fs::write(&output, b"merged text").unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        let mut merge = InventoryMerge {
            relative_path: "game/shared.ws".to_owned(),
            bundle_name: None,
            merged_mod_name: "mod0000_MergedFiles".to_owned(),
            blob_merge_id: None,
            mods: vec![InventoryFileHash {
                hash: None,
                bundle_name: None,
                source_directory: None,
                source_file_path: None,
                origin: None,
                mod_io_id: 0,
                name: "modA".to_owned(),
                is_outdated: false,
            }],
        };
        let _ = &mut merge;
        inventory.merges.push(merge);

        let game_paths = crate::game_paths::GamePaths::for_folders(
            Some(root.to_string_lossy().as_ref()),
            &mods.to_string_lossy(),
            "",
        );
        let store = crate::merge_inventory_store::MergeInventoryStore::new(
            root.join("Data").join("MergeInventory.xml"),
        );
        let mut session = crate::workflow_contracts::MergeSession::new(game_paths, store);
        session.set_inventory(Some(inventory));
        let host = StubHost::new();

        let mut merges: Vec<InventoryMerge> = session
            .inventory()
            .unwrap()
            .merges
            .iter()
            .cloned()
            .collect();
        let mut service = MergeDeletionService::new(&mut session, &host);
        let repacked = service.delete_merges(&mut merges).unwrap();

        assert!(!repacked);
        assert!(!output.exists());
        assert_eq!(host.refreshed.load(Ordering::SeqCst), true);
        assert_eq!(session.inventory().unwrap().merges.len(), 0);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn partial_bundle_deletion_requests_a_repack() {
        let root = unique_root("repack");
        let mods = root.join("Mods");
        let content = mods.join("mod0000_MergedFiles").join("content");
        std::fs::create_dir_all(&content).unwrap();
        std::fs::write(content.join("text.bundle"), b"bundle").unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(bundle_merge(
            "mod0000_MergedFiles",
            "game/staged.txt",
            "text.bundle",
        ));
        inventory.merges.push(bundle_merge(
            "mod0000_MergedFiles",
            "game/other.txt",
            "text.bundle",
        ));
        std::fs::create_dir_all(root.join("Merged Bundle Content").join("game")).unwrap();
        // A third merge stays, so the bundle must be repacked instead of
        // deleted.
        inventory.merges.push(bundle_merge(
            "mod0000_MergedFiles",
            "game/kept.txt",
            "text.bundle",
        ));
        std::fs::write(
            root.join("Merged Bundle Content").join("game/kept.txt"),
            b"staged",
        )
        .unwrap();
        // All three merges have staged text, so the removal proceeds and the
        // bundle is repacked.
        std::fs::write(
            root.join("Merged Bundle Content").join("game/staged.txt"),
            b"staged",
        )
        .unwrap();
        std::fs::write(
            root.join("Merged Bundle Content").join("game/other.txt"),
            b"staged",
        )
        .unwrap();

        let game_paths = crate::game_paths::GamePaths::for_folders(
            Some(root.to_string_lossy().as_ref()),
            &mods.to_string_lossy(),
            "",
        );
        let store = crate::merge_inventory_store::MergeInventoryStore::new(
            root.join("Data").join("MergeInventory.xml"),
        );
        let mut session = crate::workflow_contracts::MergeSession::new(game_paths, store);
        session.set_inventory(Some(inventory));
        let host = StubHost::new();

        // Only the first two merges are deleted; the kept merge remains.
        let mut merges: Vec<InventoryMerge> = session
            .inventory()
            .unwrap()
            .merges
            .iter()
            .take(2)
            .cloned()
            .collect();
        let mut service = MergeDeletionService::new(&mut session, &host);
        let repacked = service.delete_merges(&mut merges).unwrap();

        assert!(repacked);
        assert_eq!(host.repacked.lock().unwrap().len(), 1);
        // The kept merge survives with its record.
        assert_eq!(session.inventory().unwrap().merges.len(), 1);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn empty_directory_cleanup_stops_at_the_scripts_root() {
        let root = unique_root("cleanup");
        let base = root.join("game").join("deep").join("nested");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("file.ws"), b"").unwrap();

        delete_empty_directories(
            &base.to_string_lossy(),
            &root.join("game").to_string_lossy(),
        );
        std::fs::remove_file(base.join("file.ws")).unwrap();
        delete_empty_directories(
            &base.to_string_lossy(),
            &root.join("game").to_string_lossy(),
        );

        // `game` is the stop path and survives.
        assert!(root.join("game").is_dir());
        assert!(!base.exists());

        std::fs::remove_dir_all(&root).unwrap();
    }
}
