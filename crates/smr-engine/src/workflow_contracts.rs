//! Merge-session state and the workflow host contracts.
//!
//! This is the Rust counterpart of `Workflows/MergeSession.cs`,
//! `Workflows/MergeReconcileResult.cs`, `Workflows/EditedMergeOutputChoice.cs`,
//! the `IMergeReconcileHost`/`IMergeWorkflowHost`/`IMergePrompts`/
//! `IEngineHost`/`IEngineSettings` interfaces and the `Extensions`/`SimLink`
//! helpers. The C# interfaces dispatch UI work to the main window; Rust
//! implementations supply the same callbacks for the app layer.

use std::path::{Path, PathBuf};

use crate::blob_merge_lifecycle::{BlobMergeChange, BlobRemovalScope};
use crate::game_paths::GamePaths;
use crate::merge_inventory::{InventoryMerge, MergeInventorySnapshot, UnregisteredMergeOutput};
use crate::merge_inventory_store::MergeInventoryStore;

/// `MergeSession`: holds the main window's current inventory and scan state.
/// The C# session also owns the live `CustomLoadOrder` and `ModFileIndex`
/// instances; those remain app-layer state because the Rust engine works on
/// snapshots and settings lists (a documented platform difference).
pub struct MergeSession {
    game_paths: GamePaths,
    inventory_store: MergeInventoryStore,
    inventory: Option<MergeInventorySnapshot>,
    is_scan_current: bool,
}

impl MergeSession {
    /// `MergeSession.ForGame`.
    pub fn for_game(game_paths: GamePaths) -> Self {
        Self {
            inventory_store: MergeInventoryStore::new(inventory_store_path(&game_paths)),
            game_paths,
            inventory: None,
            is_scan_current: true,
        }
    }

    pub fn new(game_paths: GamePaths, inventory_store: MergeInventoryStore) -> Self {
        Self {
            game_paths,
            inventory_store,
            inventory: None,
            is_scan_current: true,
        }
    }

    pub fn game_paths(&self) -> &GamePaths {
        &self.game_paths
    }

    pub fn inventory_store(&self) -> &MergeInventoryStore {
        &self.inventory_store
    }

    /// `MergeSession.Inventory`: reloading replaces the records, so references
    /// kept across a reload become stale.
    pub fn inventory(&self) -> Option<&MergeInventorySnapshot> {
        self.inventory.as_ref()
    }

    pub fn set_inventory(&mut self, inventory: Option<MergeInventorySnapshot>) {
        self.inventory = inventory;
    }

    /// `MergeSession.IsScanCurrent`: clearing scan caches invalidates existing
    /// selections until a fresh scan succeeds.
    pub fn is_scan_current(&self) -> bool {
        self.is_scan_current
    }

    /// `MergeSession.HasManagedBlobState`.
    pub fn has_managed_blob_state(&self) -> bool {
        let mods_directory = match self.game_paths.mods_directory() {
            Some(directory) if !directory.trim().is_empty() => directory,
            _ => return false,
        };
        let _ = mods_directory;

        self.inventory
            .as_ref()
            .is_some_and(|inventory| inventory.blob_merge_state_present)
            || crate::blob_merge_store::BlobMergeStore::for_application().has_interrupted_update()
    }

    /// `MergeSession.LoadInventory`.
    pub fn load_inventory(&mut self) -> MergeInventorySnapshot {
        let inventory = self.inventory_store.load_and_backfill_hashes(|_, _| None);
        self.inventory = Some(inventory.clone());
        inventory
    }

    /// `MergeSession.SaveInventory`.
    pub fn save_inventory(
        &self,
    ) -> Result<(), crate::merge_inventory_store::MergeInventoryStoreError> {
        let Some(inventory) = self.inventory.as_ref() else {
            return Ok(());
        };
        self.inventory_store.save(inventory)
    }

    /// `MergeSession.InvalidateScan`: hide stale checkboxes before dropping
    /// their prepared merge checks.
    pub fn invalidate_scan(&mut self) {
        self.is_scan_current = false;
    }

    /// `MergeSession.MarkScanCurrent`.
    pub fn mark_scan_current(&mut self) {
        self.is_scan_current = true;
    }
}

fn inventory_store_path(game_paths: &GamePaths) -> PathBuf {
    // C# `MergeInventoryStore.ForApplication`: "The inventory path follows
    // the working directory on each operation" — `Path.GetFullPath("\
    // MergeInventory.xml")`, not a game subfolder.
    let _ = game_paths;
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("MergeInventory.xml")
}

/// `MergeReconcileResult`: linked outputs must be removed together and pruned
/// bundle merges require repacking.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeReconcileResult {
    pub kept_merges: Vec<InventoryMerge>,
    pub linked_outputs: Vec<Vec<InventoryMerge>>,
    pub merges_to_delete: Vec<InventoryMerge>,
    pub pruned_bundle_merges: Vec<InventoryMerge>,
    pub inventory_changed: bool,
}

/// `EditedMergeOutputChoice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditedMergeOutputChoice {
    Cancel,
    BackUpAndDelete,
    Delete,
}

/// `IEngineSettings`.
pub trait EngineSettings {
    fn get(&self, key: &str) -> Option<String>;
}

/// The C# typed `Get<T>` reads settings through serializers; the Rust engine
/// parses the string value through a free function.
pub fn get_setting_value<T: serde::de::DeserializeOwned>(
    settings: &dyn EngineSettings,
    key: &str,
) -> Option<T> {
    let value = settings.get(key)?;
    serde_json::from_str(&value).ok()
}

/// `IEngineHost`.
pub trait EngineHost {
    fn settings(&self) -> &dyn EngineSettings;

    /// Keep this absolute path fixed even if the working directory changes.
    fn merged_bundle_content_directory(&self) -> PathBuf;

    fn show_message(&self, message: &str);

    fn show_warning(&self, message: &str, title: &str);

    fn retrieve_merged_mod_name(&self) -> Option<String>;

    /// Called on a timer thread after reloading mods.settings; UI
    /// implementations must marshal control updates.
    fn load_order_file_changed(&self);

    /// External tools return zero on success. The host reports failures to
    /// the user before returning. `vanilla_file` is the common original, when
    /// available.
    fn run_text_merge(
        &self,
        first: &TextMergeSource,
        second: &TextMergeSource,
        vanilla_file: Option<&Path>,
        output_path: &Path,
        follow_file_links: bool,
    ) -> i32;

    /// Packs `source_directory` into a `bundle0.bundle` inside
    /// `output_directory`.
    fn pack_bundle(&self, source_directory: &Path, output_directory: &Path) -> i32;

    fn generate_metadata(&self, bundle_directory: &Path) -> i32;
}

/// `FileMerger.MergeSource`: one text input to a text merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMergeSource {
    pub path: PathBuf,
    pub mod_name: String,
}

/// `IMergeReconcileHost`: calls originate on a worker thread; UI
/// implementations must dispatch prompts and control updates.
pub trait MergeReconcileHost {
    fn auto_delete_old_merges(&self) -> bool;

    fn merged_mod_name(&self) -> String;

    fn confirm_prune_missing_output(&self, merge: &InventoryMerge) -> bool;

    fn confirm_delete_for_missing_source(&self, merge: &InventoryMerge, mod_name: &str) -> bool;

    fn confirm_delete_for_disabled_source(&self, merge: &InventoryMerge, mod_name: &str) -> bool;

    fn confirm_delete_for_changed_source(
        &self,
        merge: &InventoryMerge,
        mod_file_path: &str,
        mod_name: &str,
    ) -> bool;

    fn confirm_delete_for_renamed_source(&self, old_name: &str, new_name: &str) -> bool;

    fn confirm_remove_unregistered(
        &self,
        files: &[UnregisteredMergeOutput],
        disabled_originals: &[String],
    ) -> bool;

    fn confirm_remove_outdated_blob_merges(&self, changes: &[BlobMergeChange]) -> bool;

    fn show_error(&self, message: &str);

    fn show_unregistered_cleanup_error(&self, message: &str);

    fn prepare_blob_removal(
        &self,
        merges: &[InventoryMerge],
        scope: Option<&BlobRemovalScope>,
    ) -> Option<Box<dyn FnMut()>>;

    /// Return zero on success and report tool failures before returning.
    fn generate_metadata(&self, bundle_directory: &Path) -> i32;

    fn reload_after_blob_change(&self);

    fn keep_window_open(&self);

    fn merge_checks_starting(&self);

    fn merge_checks_restarting(&self);
}

/// `IMergeWorkflowHost`.
pub trait MergeWorkflowHost {
    fn settings(&self) -> &dyn EngineSettings;

    fn show_message(&self, message: &str);

    fn show_error(&self, message: &str);

    fn validate_scripts_directory(&self) -> bool;

    fn retrieve_merged_mod_name(&self) -> Option<String>;

    fn confirm_remove_selected_merges(&self) -> bool;

    /// This prompt can come from a worker thread; dispatch it to the UI thread.
    fn confirm_edited_merge_outputs(
        &self,
        paths: &[String],
        backup_directory: &Path,
    ) -> EditedMergeOutputChoice;

    fn create_progress_reporter(&self) -> Box<dyn FnMut(&str, &str) + '_>;

    /// The host displays progress and reports failures before returning.
    fn run_blob_removal(&self, removal: &mut dyn FnMut()) -> bool;

    fn repack_bundle(&self, bundle_path: &Path);

    fn refresh_trees(&self);
}

/// `IMergePrompts`: FileMerger calls these from its worker thread. UI
/// implementations must dispatch dialogs to the UI thread.
pub trait MergePrompts {
    fn retrieve_merged_bundle_path(&self) -> Option<String>;

    fn confirm_overwrite(&self, output_path: &Path) -> bool;

    fn confirm_continue_after_canceled_merge(
        &self,
        message: &str,
        has_remaining_merges: bool,
    ) -> bool;

    fn show_unpack_error(&self, message: &str);

    fn show_cleanup_warning(&self, message: &str);

    fn show_merge_report(
        &self,
        merge_num: usize,
        merge_total: usize,
        file1: &str,
        file2: &str,
        output_file: &str,
        mod_name1: &str,
        mod_name2: &str,
    );

    fn show_pack_report(&self, bundle_path: &Path);
}

/// `Extensions.EqualsIgnoreCase`.
pub fn equals_ignore_case(value: &str, other: &str) -> bool {
    value.eq_ignore_ascii_case(other)
}

/// `Extensions.IndexOfIgnoreCase`.
pub fn index_of_ignore_case(value: &str, needle: &str) -> Option<usize> {
    let lower = value.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    lower.find(&needle)
}

/// `Extensions.StartsWithIgnoreCase`.
pub fn starts_with_ignore_case(value: &str, prefix: &str) -> bool {
    value
        .to_ascii_lowercase()
        .starts_with(&prefix.to_ascii_lowercase())
}

/// `Extensions.EndsWithIgnoreCase`.
pub fn ends_with_ignore_case(value: &str, suffix: &str) -> bool {
    value
        .to_ascii_lowercase()
        .ends_with(&suffix.to_ascii_lowercase())
}

/// `Extensions.IsAlphaNumeric` with the C# `^[_a-zA-Z0-9]*$` pattern.
pub fn is_alpha_numeric(value: &str) -> bool {
    value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// `Extensions.ResolveTargetFileFullName` through `SimLink`. The C# version
/// opens the file handle and asks Windows for the final path; Rust resolves
/// the path with the filesystem (a documented platform difference).
pub fn resolve_target_file_full_name(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_helpers_mirror_the_extensions() {
        assert!(equals_ignore_case("ModA", "moda"));
        assert!(!equals_ignore_case("ModA", "modB"));
        assert_eq!(
            index_of_ignore_case("Game/Scripts/A.ws", "SCRIPTS"),
            Some(5)
        );
        assert_eq!(index_of_ignore_case("abc", "z"), None);
        assert!(starts_with_ignore_case("MOD0000", "mod"));
        assert!(ends_with_ignore_case("file.WS", ".ws"));
        assert!(is_alpha_numeric("mod0000_MergedScripts"));
        assert!(!is_alpha_numeric("mod-0000"));
        assert!(!is_alpha_numeric("with space"));
        assert!(is_alpha_numeric(""));
    }

    #[test]
    fn resolve_target_follows_links_and_keeps_missing_paths() {
        let root = std::env::temp_dir().join(format!("smr-workflow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let missing = root.join("missing.ws");
        assert_eq!(resolve_target_file_full_name(&missing), missing);

        let target = root.join("real.ws");
        std::fs::write(&target, b"content").unwrap();
        let link = root.join("link.ws");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert_eq!(resolve_target_file_full_name(&link), target);
        }
        assert_eq!(resolve_target_file_full_name(&target), target);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn session_tracks_scan_state_and_managed_blob_state() {
        let root = std::env::temp_dir().join(format!("smr-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let game_paths = GamePaths::for_folders(Some(root.to_string_lossy().as_ref()), "", "");
        let mut session = MergeSession::for_game(game_paths);
        assert!(session.is_scan_current());
        assert!(!session.has_managed_blob_state());

        session.invalidate_scan();
        assert!(!session.is_scan_current());
        session.mark_scan_current();
        assert!(session.is_scan_current());

        let mut inventory = MergeInventorySnapshot::default();
        inventory.blob_merge_state_present = true;
        session.set_inventory(Some(inventory));
        assert!(session.has_managed_blob_state());

        session.set_inventory(None);
        assert!(!session.has_managed_blob_state());

        std::fs::remove_dir_all(&root).unwrap();
    }
}
