//! `Workflows/MergeReconciler.cs` — checks saved merges against current files
//! and applies the user's decisions. A removal can change the result of
//! earlier checks, so `run` restarts from the beginning until a pass leaves
//! the inventory unchanged.
//!
//! The C# reconciler mutates `OutdatedReason` and `IsOutdated` on the shared
//! inventory objects and reads the live `CustomLoadOrder` from the session.
//! The Rust engine keeps that per-pass state in keyed maps inside the
//! reconciler and takes the load order through `ReconcileLoadOrder` (a
//! documented platform difference with the same observable results). The game
//! process check stays on the host side, like the other workflow ports.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::blob_merge_lifecycle::{
    BlobMergeChange, BlobMergeChangeKind, BlobMergeLifecycle, BlobMergeLifecycleState,
    BlobMergeModLoadSetting, BlobRemovalScope,
};
use crate::load_order::ModLoadSetting;
use crate::merge_inventory::{
    find_unregistered_merge_outputs, remove_unregistered_merge_outputs, InventoryFileHash,
    InventoryMerge, UnregisteredMergeOutput,
};
use crate::workflow_contracts::{MergeReconcileHost, MergeReconcileResult, MergeSession};

const NO_LOAD_ORDER_FILE: &str = "no file";

fn fold(value: &str) -> String {
    value.to_ascii_lowercase()
}

fn merge_key(merge: &InventoryMerge) -> String {
    fold(&format!(
        "{}/{}",
        merge.merged_mod_name, merge.relative_path
    ))
}

fn same_merge(left: &InventoryMerge, right: &InventoryMerge) -> bool {
    left.merged_mod_name
        .eq_ignore_ascii_case(&right.merged_mod_name)
        && left
            .relative_path
            .eq_ignore_ascii_case(&right.relative_path)
}

fn source_key(merge: &InventoryMerge, name: &str) -> String {
    fold(&format!(
        "{}/{}/{}",
        merge.merged_mod_name, merge.relative_path, name
    ))
}

fn is_disabled_copy(source: &InventoryFileHash) -> bool {
    source
        .source_file_path
        .as_deref()
        .is_some_and(|path| path.to_ascii_lowercase().ends_with(".smr-disabled"))
}

fn is_affected_by(merge: &InventoryMerge, change: &BlobMergeChange) -> bool {
    match &change.output {
        Some(_) => produced_output(merge, change),
        None => uses_source(merge, change),
    }
}

fn produced_output(merge: &InventoryMerge, change: &BlobMergeChange) -> bool {
    change.output.as_ref().is_some_and(|output| {
        output
            .replace('\\', "/")
            .eq_ignore_ascii_case(&crate::blob_merge_removal::output_path(merge))
    })
}

fn uses_source(merge: &InventoryMerge, change: &BlobMergeChange) -> bool {
    merge
        .mods
        .iter()
        .any(|source| source.name.eq_ignore_ascii_case(&change.mod_name))
}

fn is_game_running() -> bool {
    // The C# engine probes the process list; the Rust engine keeps the check
    // on the host side (a documented platform difference).
    false
}

/// The load-order facts the reconciler needs. The C# session owns the live
/// `CustomLoadOrder`; the Rust engine takes a snapshot from the caller.
#[derive(Debug, Clone, Default)]
pub struct ReconcileLoadOrder {
    pub file_path: String,
    pub is_valid: bool,
    pub mods: Vec<ModLoadSetting>,
}

/// `MergeReconciler`.
pub struct MergeReconciler<'session, 'host> {
    session: &'session mut MergeSession,
    host: &'host dyn MergeReconcileHost,
    load_order: ReconcileLoadOrder,
    retained_unowned_files: Option<String>,
    unregistered_error: Option<String>,
    kept_outdated_merges: bool,
    issues: Vec<String>,
    moved_merge_folders: HashMap<String, String>,
    managed_merges_changed: bool,
    unregistered_revision: u64,
    outdated_reasons: HashMap<String, String>,
    outdated_sources: HashSet<String>,
}

impl<'session, 'host> MergeReconciler<'session, 'host> {
    pub fn new(session: &'session mut MergeSession, host: &'host dyn MergeReconcileHost) -> Self {
        Self {
            session,
            host,
            load_order: ReconcileLoadOrder::default(),
            retained_unowned_files: None,
            unregistered_error: None,
            kept_outdated_merges: false,
            issues: Vec::new(),
            moved_merge_folders: HashMap::new(),
            managed_merges_changed: false,
            unregistered_revision: 0,
            outdated_reasons: HashMap::new(),
            outdated_sources: HashSet::new(),
        }
    }

    pub fn kept_outdated_merges(&self) -> bool {
        self.kept_outdated_merges
    }

    pub fn issues(&self) -> &[String] {
        &self.issues
    }

    pub fn moved_merge_folders(&self) -> &HashMap<String, String> {
        &self.moved_merge_folders
    }

    /// The caller clears this before an operation and checks it afterward to
    /// decide whether conflicts need rescanning.
    pub fn managed_merges_changed(&self) -> bool {
        self.managed_merges_changed
    }

    pub fn set_managed_merges_changed(&mut self, value: bool) {
        self.managed_merges_changed = value;
    }

    /// A changed revision tells the caller to reread after unregistered
    /// outputs were removed.
    pub fn unregistered_revision(&self) -> u64 {
        self.unregistered_revision
    }

    pub fn has_retained_unowned_files(&self) -> bool {
        self.retained_unowned_files.is_some()
    }

    pub fn outdated_reason(&self, merge: &InventoryMerge) -> String {
        self.outdated_reasons
            .get(&merge_key(merge))
            .cloned()
            .unwrap_or_default()
    }

    pub fn is_source_outdated(&self, merge: &InventoryMerge, source: &InventoryFileHash) -> bool {
        self.outdated_sources
            .contains(&source_key(merge, &source.name))
    }

    fn set_outdated_reason(&mut self, merge: &InventoryMerge, reason: &str) {
        if reason.is_empty() {
            self.outdated_reasons.remove(&merge_key(merge));
        } else {
            self.outdated_reasons
                .insert(merge_key(merge), reason.to_owned());
        }
    }

    fn add_issue(&mut self, issue: &str) {
        if !self
            .issues
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(issue))
        {
            self.issues.push(issue.to_owned());
        }
    }

    fn mods_directory(&self) -> String {
        self.session
            .game_paths()
            .mods_directory()
            .unwrap_or_default()
    }

    /// `MergeReconciler.Run`: a removal can change the result of earlier
    /// checks. Restart from the beginning until a pass leaves the inventory
    /// unchanged.
    pub fn run(&mut self, load_order: ReconcileLoadOrder) -> MergeReconcileResult {
        self.load_order = load_order;
        loop {
            if !self.prepare_inventory() {
                continue;
            }

            self.host.merge_checks_starting();
            if let Some(result) = self.check_merges() {
                return result;
            }

            self.host.merge_checks_restarting();
        }
    }

    /// `MergeReconciler.PrepareInventory`.
    fn prepare_inventory(&mut self) -> bool {
        self.reset_pass();
        self.recover_interrupted_update();
        self.refresh_managed_sources();
        let revision = self.unregistered_revision;

        if !self.check_unregistered_outputs(None) {
            self.kept_outdated_merges = true;
        }

        revision == self.unregistered_revision
    }

    fn reset_pass(&mut self) {
        self.kept_outdated_merges = false;
        self.issues.clear();
        self.moved_merge_folders.clear();
        self.outdated_reasons.clear();
        self.outdated_sources.clear();
    }

    /// `MergeReconciler.CheckMerges`: a `None` result requests another pass
    /// after the inventory changed.
    fn check_merges(&mut self) -> Option<MergeReconcileResult> {
        let mut source_hashes: HashMap<String, Option<String>> = HashMap::new();
        let mut kept_merges: Vec<InventoryMerge> = Vec::new();
        let mut merges_to_delete: Vec<InventoryMerge> = Vec::new();
        let mut pruned_bundle_merges: Vec<InventoryMerge> = Vec::new();
        let mut missing_bundles: HashMap<String, bool> = HashMap::new();
        let mut inventory_changed = false;

        let mut inventory = self.session.inventory().cloned().unwrap_or_default();

        for index in (0..inventory.merges.len()).rev() {
            let mut merge = inventory.merges[index].clone();
            let mut delete;

            if self.should_prune(&merge, &mut missing_bundles) {
                inventory.merges.remove(index);
                inventory_changed = true;

                if merge.is_bundle_content() {
                    pruned_bundle_merges.push(merge);
                }

                continue;
            }

            delete = self.check_sources(&mut merge, &mut source_hashes);

            if delete && merge.is_blob_merge() {
                if self.remove_outdated_blob_merge(&merge) {
                    return None;
                }

                self.kept_outdated_merges = true;
                delete = false;
            }

            if delete {
                merges_to_delete.push(merge);
                continue;
            }

            let merged_file =
                crate::merge_output_folder::get_output_file(&merge, &self.mods_directory())
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default();

            if self.outdated_reason(&merge).is_empty() && self.is_output_missing(&merge) {
                let reason = format!("Outdated: a merged output is missing: {0}", merged_file);
                self.set_outdated_reason(&merge, &reason);
            }

            if merge
                .mods
                .iter()
                .any(|source| self.is_source_outdated(&merge, source))
                || !self.outdated_reason(&merge).is_empty()
            {
                self.kept_outdated_merges = true;
            }

            kept_merges.push(merge);
        }

        self.keep_blocked_bundle_removals(&mut merges_to_delete, &mut kept_merges);
        let linked_outputs = self.find_linked_outputs(&merges_to_delete)?;

        self.session.set_inventory(Some(inventory));

        Some(MergeReconcileResult {
            kept_merges,
            linked_outputs,
            merges_to_delete,
            pruned_bundle_merges,
            inventory_changed,
        })
    }

    /// `MergeReconciler.KeepBlockedBundleRemovals`: check the complete batch;
    /// deleting every merge in a bundle needs no repack. Keep blocked removals
    /// visible as outdated.
    fn keep_blocked_bundle_removals(
        &mut self,
        merges_to_delete: &mut Vec<InventoryMerge>,
        kept_merges: &mut Vec<InventoryMerge>,
    ) {
        let inventory = self.session.inventory().cloned().unwrap_or_default();
        let blocked = crate::merge_output_folder::find_blocked_bundle_removals(
            &inventory,
            merges_to_delete,
            &self.mods_directory(),
        );

        if blocked.kept.is_empty() {
            return;
        }

        for merge in &blocked.kept {
            merges_to_delete.retain(|candidate| !same_merge(candidate, merge));
            kept_merges.push(merge.clone());
        }

        self.kept_outdated_merges = true;
        let issue = crate::merge_output_folder::describe_lost_merges(&blocked.unstaged);
        self.add_issue(&issue);
    }

    /// `MergeReconciler.ShouldPrune`: disabled folders still contain their
    /// output. Preserve those records, and let saved blob state govern blob
    /// removals.
    fn should_prune(
        &mut self,
        merge: &InventoryMerge,
        missing_bundles: &mut HashMap<String, bool>,
    ) -> bool {
        if merge.is_blob_merge() && self.session.has_managed_blob_state() {
            return false;
        }

        if !self.is_output_missing(merge) {
            return false;
        }

        if self.host.auto_delete_old_merges() {
            return true;
        }

        if !merge.is_bundle_content() {
            return self.host.confirm_prune_missing_output(merge);
        }

        let bundle = crate::merge_output_folder::get_merged_bundle(merge, &self.mods_directory())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let key = fold(&bundle);

        if let Some(remove) = missing_bundles.get(&key) {
            return *remove;
        }

        let remove = self.host.confirm_prune_missing_output(merge);
        missing_bundles.insert(key, remove);

        remove
    }

    /// `MergeReconciler.IsOutputMissing`: check the installed bundle for
    /// bundled merges. Missing staging text says nothing about whether the
    /// installed output exists.
    fn is_output_missing(&mut self, merge: &InventoryMerge) -> bool {
        let output =
            match crate::merge_output_folder::get_output_file(merge, &self.mods_directory()) {
                Ok(path) => path.to_string_lossy().into_owned(),
                Err(_) => return false,
            };

        if Path::new(&output).is_file() {
            return false;
        }

        if crate::merge_output_folder::is_renamed_merge(merge, &self.mods_directory()) {
            return false;
        }

        !self.cannot_confirm_missing(&output)
    }

    /// `MergeReconciler.CannotConfirmMissing`: `File.Exists` hides access
    /// failures. Confirm a file is missing before removing its record; an
    /// inaccessible Mods folder must leave the records intact.
    fn cannot_confirm_missing(&mut self, path: &str) -> bool {
        let mods = self.mods_directory();

        if !Path::new(&mods).is_dir() {
            let detail = format!("The Mods folder could not be found: {0}", mods);
            self.report_read_failure(path, &detail);
            return true;
        }

        if !crate::merge_inventory::is_path_absence_confirmed(path) && !Path::new(path).is_dir() {
            return true;
        }

        false
    }

    fn report_read_failure(&mut self, path: &str, detail: &str) {
        let issue = format!(
            "A merge was kept because {0} could not be read. {1}",
            path, detail
        );
        self.add_issue(&issue);
        self.kept_outdated_merges = true;
    }

    /// `MergeReconciler.HashSource`: a read failure leaves the source
    /// unverified; it does not prove the source changed.
    fn hash_source(&mut self, path: &str) -> Option<String> {
        match crate::merge_build::hash_file(path) {
            Ok(hash) => Some(hash),
            Err(error) => {
                self.report_read_failure(path, &error.to_string());
                None
            }
        }
    }

    /// `MergeReconciler.CheckSources`: stop at the first problem for a blob
    /// merge so later sources do not prompt for the same removal again.
    fn check_sources(
        &mut self,
        merge: &mut InventoryMerge,
        source_hashes: &mut HashMap<String, Option<String>>,
    ) -> bool {
        let sources: Vec<InventoryFileHash> = merge
            .mods
            .iter()
            .filter(|source| {
                !merge.is_blob_merge()
                    || (self.outdated_reason(merge).is_empty() && !is_disabled_copy(source))
            })
            .cloned()
            .collect();

        for source in sources {
            let source_path = self.source_path(merge, &source);

            for kind in self.source_problems(&source, &source_path, source_hashes) {
                let change = BlobMergeChange {
                    kind,
                    mod_name: source.name.clone(),
                    path: source_path.clone(),
                    removed_mods: HashSet::new(),
                    current_name: None,
                    output: None,
                };

                self.outdated_sources
                    .insert(source_key(merge, &source.name));
                let reason = BlobMergeLifecycle::describe(&change);
                self.set_outdated_reason(merge, &reason);

                if self.should_remove_change(&change, merge) {
                    return true;
                }
            }
        }

        false
    }

    fn source_path(&self, merge: &InventoryMerge, source: &InventoryFileHash) -> String {
        source.source_file_path.clone().unwrap_or_else(|| {
            crate::merge_output_folder::merge_get_mod_file(
                merge,
                &source.name,
                &self.mods_directory(),
            )
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
        })
    }

    /// `MergeReconciler.SourceProblems`.
    fn source_problems(
        &mut self,
        source: &InventoryFileHash,
        source_path: &str,
        source_hashes: &mut HashMap<String, Option<String>>,
    ) -> Vec<BlobMergeChangeKind> {
        let mut problems: Vec<BlobMergeChangeKind> = Vec::new();

        if !Path::new(source_path).is_file() {
            if !self.cannot_confirm_missing(source_path) {
                problems.push(BlobMergeChangeKind::MissingSource);
            }
            return problems;
        }

        // Only current, successfully read settings can establish that a
        // source was disabled.
        if self.load_order.is_valid
            && self
                .load_order
                .mods
                .iter()
                .find(|setting| setting.mod_name.eq_ignore_ascii_case(&source.name))
                .is_some_and(|setting| setting.is_enabled == Some(false))
        {
            problems.push(BlobMergeChangeKind::DisabledSource);
        }

        // Several merges can use one source; hash it once per pass.
        let key = fold(source_path);
        let latest_hash = if let Some(hash) = source_hashes.get(&key) {
            hash.clone()
        } else {
            let hash = self.hash_source(source_path);
            source_hashes.insert(key, hash.clone());
            hash
        };

        if let Some(latest_hash) = latest_hash {
            if source
                .hash
                .as_deref()
                .is_some_and(|hash| hash != latest_hash)
            {
                problems.push(BlobMergeChangeKind::ChangedSource);
            }
        }

        problems
    }

    /// `MergeReconciler.RemoveOutdatedBlobMerge`. C# recovery failures inside
    /// the removal workflow surface through the host callbacks; the Rust
    /// closure cannot return an error, so a failed removal keeps the merge
    /// marked outdated (a documented platform difference).
    fn remove_outdated_blob_merge(&mut self, merge: &InventoryMerge) -> bool {
        self.remove_blob_merges(std::slice::from_ref(merge))
    }

    /// `MergeReconciler.RemoveBlobMerges`.
    fn remove_blob_merges(&mut self, merges: &[InventoryMerge]) -> bool {
        let Some(mut removal) = self.host.prepare_blob_removal(merges, None) else {
            return false;
        };

        removal();
        self.host.reload_after_blob_change();

        true
    }

    /// `MergeReconciler.FindLinkedOutputs`: restart after automatic removal
    /// changes the inventory. Otherwise retain records whose recovery state is
    /// damaged.
    fn find_linked_outputs(
        &mut self,
        merges_to_delete: &[InventoryMerge],
    ) -> Option<Vec<Vec<InventoryMerge>>> {
        let state = crate::blob_merge_store::BlobMergeStore::for_application()
            .inventory_path()
            .to_owned();
        let mods = self.mods_directory();
        let inventory = self.session.inventory().cloned().unwrap_or_default();
        let remaining: Vec<InventoryMerge> = inventory
            .merges
            .iter()
            .filter(|merge| {
                !merges_to_delete
                    .iter()
                    .any(|deleted| same_merge(deleted, merge))
            })
            .cloned()
            .collect();

        match crate::blob_merge_removal::linked_outputs(&state, &mods, &remaining) {
            Ok(outputs) => Some(outputs),
            Err(error) => {
                let entries: Vec<InventoryMerge> = inventory
                    .merges
                    .iter()
                    .filter(|merge| {
                        merge.is_blob_merge()
                            && !merges_to_delete
                                .iter()
                                .any(|deleted| same_merge(deleted, merge))
                    })
                    .cloned()
                    .collect();
                let reason = format!("Merge recovery information is incomplete: {0}", error);

                if !entries.is_empty()
                    && self.host.auto_delete_old_merges()
                    && self.remove_blob_merges(&entries)
                {
                    return None;
                }

                for entry in &entries {
                    self.set_outdated_reason(entry, &reason);
                }

                self.add_issue(&reason);
                self.kept_outdated_merges = true;

                Some(if entries.is_empty() {
                    Vec::new()
                } else {
                    vec![entries]
                })
            }
        }
    }

    /// `MergeReconciler.RecoverInterruptedUpdate`: defer recovery while the
    /// game is running.
    fn recover_interrupted_update(&mut self) {
        if self.load_order.file_path.is_empty() || !Path::new(&self.mods_directory()).is_dir() {
            return;
        }

        let store = crate::blob_merge_store::BlobMergeStore::for_application();

        if !store.has_interrupted_update() {
            return;
        }

        if is_game_running() {
            return;
        }

        let inventory_path = store.inventory_path().to_owned();
        match crate::blob_merge_transaction::recover_interrupted(
            &inventory_path,
            Some(&self.load_order.file_path),
            Some(&self.mods_directory()),
            None,
            Some(&inventory_path),
        ) {
            Ok(()) => self.host.reload_after_blob_change(),
            Err(error) => {
                self.kept_outdated_merges = true;
                self.host.show_error(&error.to_string());
            }
        }
    }

    /// `MergeReconciler.RefreshManagedSources`: remove outdated inputs
    /// together so rebuilding the remaining merge cannot reuse another
    /// outdated source.
    fn refresh_managed_sources(&mut self) {
        if self.load_order.file_path.is_empty() || !Path::new(&self.mods_directory()).is_dir() {
            return;
        }

        let state = crate::blob_merge_store::BlobMergeStore::for_application()
            .inventory_path()
            .to_owned();
        let mods = self.mods_directory();
        let settings: Vec<ModLoadSetting> = if self.load_order.is_valid {
            self.load_order.mods.clone()
        } else {
            Vec::new()
        };

        let result = (|| -> Result<(), String> {
            let changes = self.find_blob_changes(&state, &mods, &settings)?;

            for change in &changes {
                if let Some(current_name) = &change.current_name {
                    self.moved_merge_folders
                        .insert(change.mod_name.to_ascii_lowercase(), current_name.clone());
                }
            }

            if changes.is_empty() {
                return Ok(());
            }

            self.mark_changed_merges(&changes, &state, &mods);
            self.offer_removal(changes, &state, &mods, &settings);
            Ok(())
        })();

        if let Err(error) = result {
            let reason = format!("Outdated: merge recovery could not be verified: {0}", error);
            self.kept_outdated_merges = true;
            self.add_issue(&reason);

            let inventory = self.session.inventory().cloned().unwrap_or_default();
            for merge in inventory
                .merges
                .iter()
                .filter(|merge| merge.is_blob_merge())
            {
                self.set_outdated_reason(merge, &reason);
            }
        }
    }

    /// `MergeReconciler.FindBlobChanges`.
    fn find_blob_changes(
        &self,
        state: &str,
        mods: &str,
        settings: &[ModLoadSetting],
    ) -> Result<Vec<BlobMergeChange>, String> {
        let mut changes: Vec<BlobMergeChange> = Vec::new();

        if crate::blob_merge_transaction::has_state(state) {
            let applied =
                crate::blob_merge_transaction::read_applied(state, Some(mods), Some(state))
                    .map_err(|error| error.to_string())?;
            let lifecycle_state = BlobMergeLifecycleState {
                has_state: true,
                has_interrupted_update: crate::blob_merge_store::BlobMergeStore::new(state)
                    .has_interrupted_update(),
            };
            let lifecycle_settings: Vec<BlobMergeModLoadSetting> = settings
                .iter()
                .map(|setting| BlobMergeModLoadSetting {
                    mod_name: setting.mod_name.clone(),
                    is_enabled: setting.is_enabled,
                    state_known: setting.state_known,
                })
                .collect();
            changes = BlobMergeLifecycle::find_changes(
                &applied.manifest,
                lifecycle_state,
                &lifecycle_settings,
            )
            .map_err(|error| error.to_string())?;
        }

        if !crate::blob_merge_transaction::has_state(state) {
            return Ok(changes);
        }

        let mut source_hashes: HashMap<String, Option<String>> = HashMap::new();
        let inventory = self.session.inventory().cloned().unwrap_or_default();
        let unaffected: Vec<InventoryMerge> = inventory
            .merges
            .iter()
            .filter(|merge| {
                merge.is_blob_merge() && !changes.iter().any(|change| is_affected_by(merge, change))
            })
            .cloned()
            .collect();

        for merge in &unaffected {
            if let Some(change) = self.first_source_change_readonly(merge, &mut source_hashes) {
                changes.push(change);
            }
        }

        Ok(changes)
    }

    /// `MergeReconciler.FirstSourceChange`: limit this change to the affected
    /// output. The same mod can contribute to unrelated merges.
    fn first_source_change_readonly(
        &self,
        merge: &InventoryMerge,
        source_hashes: &mut HashMap<String, Option<String>>,
    ) -> Option<BlobMergeChange> {
        for source in merge.mods.iter().filter(|source| !is_disabled_copy(source)) {
            let source_path = self.source_path(merge, source);

            if let Some(kind) = source_problems_readonly(source, &source_path, source_hashes)
                .into_iter()
                .next()
            {
                return Some(BlobMergeChange {
                    kind,
                    mod_name: source.name.clone(),
                    path: source_path.clone(),
                    removed_mods: HashSet::new(),
                    current_name: None,
                    output: Some(crate::blob_merge_removal::output_path(merge)),
                });
            }
        }

        None
    }

    /// `MergeReconciler.MarkChangedMerges`.
    fn mark_changed_merges(&mut self, changes: &[BlobMergeChange], state: &str, mods: &str) {
        let inventory = self.session.inventory().cloned().unwrap_or_default();
        let blob_merges: Vec<InventoryMerge> = inventory
            .merges
            .iter()
            .filter(|merge| merge.is_blob_merge())
            .cloned()
            .collect();
        let groups = crate::blob_merge_removal::linked_outputs(state, mods, &blob_merges)
            .unwrap_or_default();

        for change in changes {
            let affected: Vec<InventoryMerge> = blob_merges
                .iter()
                .filter(|merge| is_affected_by(merge, change))
                .cloned()
                .collect();

            let reason = BlobMergeLifecycle::describe(change);
            for group in &groups {
                if group.iter().any(|merge| {
                    affected
                        .iter()
                        .any(|candidate| same_merge(candidate, merge))
                }) {
                    for merge in group {
                        self.set_outdated_reason(merge, &reason);
                    }
                }
            }
        }
    }

    /// `MergeReconciler.OfferRemoval`: use the complete removal selection to
    /// decide whether to restore everything or rebuild the remaining merge.
    fn offer_removal(
        &mut self,
        changes: Vec<BlobMergeChange>,
        state: &str,
        mods: &str,
        settings: &[ModLoadSetting],
    ) {
        let Some(merge) = self.first_affected_blob_merge(&changes[0]) else {
            return;
        };
        let scope = BlobRemovalScope::of(&changes);
        let load_order_hash = if self.host.auto_delete_old_merges() {
            None
        } else {
            self.load_order_content()
        };

        for change in &changes {
            self.mark_source_outdated(change);
        }

        let should_remove = self.should_remove_changes(&changes, &merge);
        let still_current = should_remove
            && self.is_still_current(&scope, load_order_hash.as_deref(), state, mods, settings);

        if still_current {
            let removal = self
                .host
                .prepare_blob_removal(std::slice::from_ref(&merge), Some(&scope));
            if let Some(mut removal) = removal {
                removal();
                self.host.reload_after_blob_change();
                return;
            }
        }

        self.kept_outdated_merges = true;
    }

    fn first_affected_blob_merge(&self, change: &BlobMergeChange) -> Option<InventoryMerge> {
        let inventory = self.session.inventory().cloned().unwrap_or_default();
        let blob_merges: Vec<InventoryMerge> = inventory
            .merges
            .iter()
            .filter(|merge| merge.is_blob_merge())
            .cloned()
            .collect();

        blob_merges
            .iter()
            .find(|merge| produced_output(merge, change))
            .or_else(|| blob_merges.iter().find(|merge| uses_source(merge, change)))
            .or_else(|| blob_merges.first())
            .cloned()
    }

    fn mark_source_outdated(&mut self, change: &BlobMergeChange) {
        if change.kind == BlobMergeChangeKind::MissingOutput {
            return;
        }

        let inventory = self.session.inventory().cloned().unwrap_or_default();
        for merge in inventory.merges.iter().filter(|merge| {
            merge.is_blob_merge() && (change.output.is_none() || produced_output(merge, change))
        }) {
            for source in merge
                .mods
                .iter()
                .filter(|source| source.name.eq_ignore_ascii_case(&change.mod_name))
            {
                self.outdated_sources
                    .insert(source_key(merge, &source.name));
            }
        }
    }

    /// `MergeReconciler.ShouldRemove(IReadOnlyList<BlobMergeChange>, Merge)`.
    fn should_remove_changes(&self, changes: &[BlobMergeChange], merge: &InventoryMerge) -> bool {
        if changes.len() == 1 {
            return self.should_remove_change(&changes[0], merge);
        }

        self.host.auto_delete_old_merges() || self.host.confirm_remove_outdated_blob_merges(changes)
    }

    /// Inputs may change while the prompt is open. Confirm they still match
    /// what the user approved.
    fn is_still_current(
        &self,
        asked: &BlobRemovalScope,
        load_order_hash: Option<&str>,
        state: &str,
        mods: &str,
        settings: &[ModLoadSetting],
    ) -> bool {
        if self.host.auto_delete_old_merges() {
            return true;
        }

        if let Some(load_order_hash) = load_order_hash {
            if self.load_order_content().as_deref() == Some(load_order_hash) {
                let current = self
                    .find_blob_changes(state, mods, settings)
                    .unwrap_or_default();
                if asked.is_same_as(&BlobRemovalScope::of(&current)) {
                    return true;
                }
            }
        }

        false
    }

    /// A missing settings file is valid. A read failure leaves the current
    /// order unknown.
    fn load_order_content(&self) -> Option<String> {
        let path = self.load_order.file_path.clone();
        if path.is_empty() || crate::merge_inventory::is_path_absence_confirmed(&path) {
            return Some(NO_LOAD_ORDER_FILE.to_owned());
        }
        crate::merge_build::hash_file(&path).ok()
    }

    fn should_remove_change(&self, change: &BlobMergeChange, merge: &InventoryMerge) -> bool {
        if self.host.auto_delete_old_merges() {
            return true;
        }

        match change.kind {
            BlobMergeChangeKind::MissingSource => self
                .host
                .confirm_delete_for_missing_source(merge, &change.mod_name),
            BlobMergeChangeKind::DisabledSource => self
                .host
                .confirm_delete_for_disabled_source(merge, &change.mod_name),
            BlobMergeChangeKind::MissingOutput => self.host.confirm_prune_missing_output(merge),
            BlobMergeChangeKind::RenamedSource => self.host.confirm_delete_for_renamed_source(
                &change.mod_name,
                change.current_name.as_deref().unwrap_or_default(),
            ),
            BlobMergeChangeKind::ChangedSource => {
                self.host
                    .confirm_delete_for_changed_source(merge, &change.path, &change.mod_name)
            }
        }
    }

    /// `MergeReconciler.CheckUnregisteredOutputs`: unregistered outputs and
    /// their disabled originals must be handled together to avoid leaving both
    /// versions active.
    pub fn check_unregistered_outputs(
        &mut self,
        confirm_removal: Option<&mut dyn FnMut() -> bool>,
    ) -> bool {
        let result = self.check_unregistered_outputs_inner(confirm_removal);
        match result {
            Ok(removed) => removed,
            Err(error) => {
                let message = format!(
                    "Unregistered merged files could not be removed. The app will stay open.\n\n{0}",
                    error
                );

                self.retained_unowned_files = Some(message.clone());
                self.host.keep_window_open();

                if self.unregistered_error.as_deref() != Some(message.as_str()) {
                    self.unregistered_error = Some(message.clone());
                    self.host.show_unregistered_cleanup_error(&message);
                }

                false
            }
        }
    }

    fn check_unregistered_outputs_inner(
        &mut self,
        confirm_removal: Option<&mut dyn FnMut() -> bool>,
    ) -> Result<bool, String> {
        let store = crate::blob_merge_store::BlobMergeStore::for_application();
        let state = store.inventory_path().to_owned();
        let mods = self.mods_directory();

        refuse_interrupted_update(&store).map_err(|error| error.to_string())?;

        let before = std::fs::read(&state).ok();
        let inventory = match &before {
            Some(bytes) => {
                crate::merge_inventory::MergeInventorySnapshot::from_xml(bytes).unwrap_or_default()
            }
            None => self.session.inventory().cloned().unwrap_or_default(),
        };
        let mut managed = managed_outputs(&state, &mods)?;
        let name = self.host.merged_mod_name();
        let files = find_unregistered_merge_outputs(&mods, &name, &inventory, Some(&managed))
            .map_err(|error| error.to_string())?;
        let recovery = crate::disabled_script_recovery_scan::find(&mods, &state, &inventory);

        for issue in &recovery.issues {
            self.add_issue(issue);
        }

        if files.is_empty() && recovery.unclaimed.is_empty() {
            self.retained_unowned_files = None;
            self.unregistered_error = None;
            return Ok(true);
        }

        // Defer restoring unclaimed originals until the game closes.
        if files.is_empty() && is_game_running() {
            self.add_issue("Close The Witcher 3 before restoring unclaimed disabled scripts.");
            return Ok(true);
        }

        let mut signature_parts: Vec<String> = files
            .iter()
            .map(|file| file.path.to_string_lossy().into_owned())
            .chain(recovery.unclaimed.iter().cloned())
            .map(|path| path.to_ascii_uppercase())
            .collect();
        signature_parts.sort();
        let signature = signature_parts.join("\n");
        let automatic = self.host.auto_delete_old_merges();

        if !automatic && self.retained_unowned_files.as_deref() == Some(signature.as_str()) {
            return Ok(false);
        }

        let approved = if automatic {
            true
        } else if let Some(confirm) = confirm_removal {
            confirm()
        } else {
            self.host
                .confirm_remove_unregistered(&files, &recovery.unclaimed)
        };

        if !approved {
            self.retained_unowned_files = Some(signature);
            self.host.keep_window_open();
            return Ok(false);
        }

        self.retained_unowned_files = Some(signature);

        let unclaimed = recovery.unclaimed.clone();
        self.remove_confirmed_outputs(
            &store,
            &mods,
            &name,
            before,
            inventory,
            &mut managed,
            &files,
            &unclaimed,
        )
    }

    /// `MergeReconciler.RemoveConfirmedOutputs`: reread and re-check the
    /// inventory after approval so files registered while the prompt was open
    /// are preserved.
    #[allow(clippy::too_many_arguments)]
    fn remove_confirmed_outputs(
        &mut self,
        store: &crate::blob_merge_store::BlobMergeStore,
        mods: &str,
        merged_mod: &str,
        before: Option<Vec<u8>>,
        inventory: crate::merge_inventory::MergeInventorySnapshot,
        managed: &mut Vec<std::path::PathBuf>,
        files: &[UnregisteredMergeOutput],
        disabled_originals: &[String],
    ) -> Result<bool, String> {
        let state = store.inventory_path().to_owned();

        refuse_interrupted_update(store).map_err(|error| error.to_string())?;

        let after = std::fs::read(&state).ok();
        let latest = match &after {
            Some(bytes) => crate::merge_inventory::MergeInventorySnapshot::from_xml(bytes)
                .unwrap_or_else(|_| inventory.clone()),
            None => inventory.clone(),
        };
        let changed_inventory = before != after;

        if changed_inventory {
            *managed = managed_outputs(&state, mods)?;
        }

        let still_unregistered: Vec<UnregisteredMergeOutput> =
            find_unregistered_merge_outputs(mods, merged_mod, &latest, Some(managed))
                .map_err(|error| error.to_string())?
                .into_iter()
                .filter(|file| files.iter().any(|original| original.path == file.path))
                .collect();
        let still_unclaimed: Vec<String> =
            crate::disabled_script_recovery_scan::find(mods, &state, &latest)
                .unclaimed
                .into_iter()
                .filter(|path| {
                    disabled_originals
                        .iter()
                        .any(|original| original.eq_ignore_ascii_case(path))
                })
                .collect();

        let removed = remove_unregistered_merge_outputs(
            mods,
            &still_unregistered,
            |directory| self.host.generate_metadata(directory) == 0,
            is_game_running,
            &still_unclaimed,
        )
        .map_err(|error| error.to_string())?;

        if !removed {
            return Ok(false);
        }

        if changed_inventory {
            self.session.load_inventory();
        }

        if !still_unregistered.is_empty() || !still_unclaimed.is_empty() || changed_inventory {
            self.unregistered_revision += 1;
            self.managed_merges_changed = true;
        }

        self.retained_unowned_files = None;
        self.unregistered_error = None;

        Ok(true)
    }
}

/// `MergeReconciler.SourceProblems` without prompt side effects, used while
/// collecting changes for merges the lifecycle report does not already cover.
fn source_problems_readonly(
    source: &InventoryFileHash,
    source_path: &str,
    source_hashes: &mut HashMap<String, Option<String>>,
) -> Vec<BlobMergeChangeKind> {
    let mut problems: Vec<BlobMergeChangeKind> = Vec::new();

    if !Path::new(source_path).is_file() {
        problems.push(BlobMergeChangeKind::MissingSource);
        return problems;
    }

    let key = fold(source_path);
    let latest_hash = if let Some(hash) = source_hashes.get(&key) {
        hash.clone()
    } else {
        let hash = crate::merge_build::hash_file(source_path).ok();
        source_hashes.insert(key, hash.clone());
        hash
    };

    if let Some(latest_hash) = latest_hash {
        if source
            .hash
            .as_deref()
            .is_some_and(|hash| hash != latest_hash)
        {
            problems.push(BlobMergeChangeKind::ChangedSource);
        }
    }

    problems
}

/// `MergeReconciler.RefuseInterruptedUpdate`.
fn refuse_interrupted_update(
    store: &crate::blob_merge_store::BlobMergeStore,
) -> Result<(), std::io::Error> {
    if store.has_interrupted_update() {
        return Err(std::io::Error::other(
            "An interrupted merge must be recovered before unregistered merged files can be removed.",
        ));
    }

    Ok(())
}

/// `MergeReconciler.ManagedOutputs`.
fn managed_outputs(state: &str, mods: &str) -> Result<Vec<std::path::PathBuf>, String> {
    if !crate::blob_merge_transaction::has_state(state) {
        return Ok(Vec::new());
    }

    let applied = crate::blob_merge_transaction::read_applied(state, Some(mods), Some(state))
        .map_err(|error| error.to_string())?;

    applied
        .manifest
        .outputs
        .iter()
        .map(|output| {
            crate::merge_build::safe_path(mods, &output.path).map_err(|error| error.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory_store::MergeInventoryStore as StoreAlias;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-reconciler-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[allow(dead_code)]
    struct StubHost {
        auto_delete: bool,
        confirm_prune: bool,
        confirm_missing: bool,
        confirm_disabled: bool,
        confirm_changed: bool,
        confirm_renamed: bool,
        confirm_unregistered: bool,
        removed_outputs: Vec<String>,
        errors: Vec<String>,
        reloads: usize,
    }

    impl StubHost {
        fn new() -> Self {
            Self {
                auto_delete: false,
                confirm_prune: true,
                confirm_missing: true,
                confirm_disabled: true,
                confirm_changed: true,
                confirm_renamed: true,
                confirm_unregistered: true,
                removed_outputs: Vec::new(),
                errors: Vec::new(),
                reloads: 0,
            }
        }
    }

    impl crate::workflow_contracts::MergeReconcileHost for StubHost {
        fn auto_delete_old_merges(&self) -> bool {
            self.auto_delete
        }

        fn merged_mod_name(&self) -> String {
            "mod0000_MergedFiles".to_owned()
        }

        fn confirm_prune_missing_output(&self, merge: &InventoryMerge) -> bool {
            self.confirm_prune && !merge.relative_path.is_empty()
        }

        fn confirm_delete_for_missing_source(&self, _merge: &InventoryMerge, _name: &str) -> bool {
            self.confirm_missing
        }

        fn confirm_delete_for_disabled_source(&self, _merge: &InventoryMerge, _name: &str) -> bool {
            self.confirm_disabled
        }

        fn confirm_delete_for_changed_source(
            &self,
            _merge: &InventoryMerge,
            path: &str,
            _name: &str,
        ) -> bool {
            self.confirm_changed && !path.is_empty()
        }

        fn confirm_delete_for_renamed_source(&self, _old: &str, _new: &str) -> bool {
            self.confirm_renamed
        }

        fn confirm_remove_unregistered(
            &self,
            _files: &[UnregisteredMergeOutput],
            _originals: &[String],
        ) -> bool {
            self.confirm_unregistered
        }

        fn confirm_remove_outdated_blob_merges(&self, _changes: &[BlobMergeChange]) -> bool {
            false
        }

        fn show_error(&self, _message: &str) {}

        fn show_unregistered_cleanup_error(&self, _message: &str) {}

        fn prepare_blob_removal(
            &self,
            _merges: &[InventoryMerge],
            _scope: Option<&BlobRemovalScope>,
        ) -> Option<Box<dyn FnMut()>> {
            None
        }

        fn generate_metadata(&self, _directory: &Path) -> i32 {
            0
        }

        fn reload_after_blob_change(&self) {}

        fn keep_window_open(&self) {}

        fn merge_checks_starting(&self) {}

        fn merge_checks_restarting(&self) {}
    }

    fn session_with(root: &Path) -> MergeSession {
        let mods = root.join("Mods");
        std::fs::create_dir_all(&mods).unwrap();
        let game_paths = crate::game_paths::GamePaths::for_folders(
            Some(root.to_string_lossy().as_ref()),
            &mods.to_string_lossy(),
            "",
        );
        let store = StoreAlias::new(root.join("Data").join("MergeInventory.xml"));
        MergeSession::new(game_paths, store)
    }

    fn script_merge(relative: &str, source_name: &str) -> InventoryMerge {
        InventoryMerge {
            relative_path: relative.to_owned(),
            bundle_name: None,
            merged_mod_name: "mod0000_MergedFiles".to_owned(),
            blob_merge_id: None,
            mods: vec![InventoryFileHash {
                hash: Some("hash".to_owned()),
                bundle_name: None,
                source_directory: None,
                source_file_path: None,
                origin: None,
                mod_io_id: 0,
                name: source_name.to_owned(),
                is_outdated: false,
            }],
        }
    }

    #[test]
    fn run_deletes_confirmed_merges_with_missing_outputs() {
        let root = unique_root("prune");
        let mut session = session_with(&root);
        let mut inventory = crate::merge_inventory::MergeInventorySnapshot::default();
        inventory.merges.push(script_merge("game/gone.ws", "modA"));
        session.set_inventory(Some(inventory));

        let host = StubHost::new();
        let mut reconciler = MergeReconciler::new(&mut session, &host);
        let result = reconciler.run(ReconcileLoadOrder::default());

        // A confirmed prune removes the record from the inventory directly.
        assert!(result.merges_to_delete.is_empty());
        assert!(result.kept_merges.is_empty());
        assert!(result.inventory_changed);
        assert!(session.inventory().unwrap().merges.is_empty());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn run_keeps_merges_whose_outputs_exist() {
        let root = unique_root("keep");
        let mut session = session_with(&root);
        let mut inventory = crate::merge_inventory::MergeInventorySnapshot::default();
        inventory.merges.push(script_merge("game/here.ws", "modA"));
        let output = root
            .join("Mods")
            .join("mod0000_MergedFiles")
            .join("content")
            .join("scripts")
            .join("game")
            .join("here.ws");
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        std::fs::write(&output, b"merged").unwrap();
        // The contributing source file must exist with a hash that matches
        // the record.
        let source = root
            .join("Mods")
            .join("modA")
            .join("content")
            .join("scripts")
            .join("game")
            .join("here.ws");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"source").unwrap();
        inventory.merges[0].mods[0].hash = Some(crate::merge_build::hash_file(&source).unwrap());
        session.set_inventory(Some(inventory));

        let host = StubHost::new();
        let mut reconciler = MergeReconciler::new(&mut session, &host);
        let result = reconciler.run(ReconcileLoadOrder::default());

        assert_eq!(result.kept_merges.len(), 1);
        assert!(result.merges_to_delete.is_empty());
        assert!(!result.inventory_changed);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn refused_prunes_keep_the_record_and_report_an_issue() {
        let root = unique_root("refuse");
        let mut session = session_with(&root);
        let mut inventory = crate::merge_inventory::MergeInventorySnapshot::default();
        inventory.merges.push(script_merge("game/gone.ws", "modA"));
        session.set_inventory(Some(inventory));

        let mut host = StubHost::new();
        host.confirm_prune = false;
        // The missing source must also be refused so the record survives the pass.
        host.confirm_missing = false;
        let mut reconciler = MergeReconciler::new(&mut session, &host);
        let result = reconciler.run(ReconcileLoadOrder::default());

        assert_eq!(result.kept_merges.len(), 1);
        assert!(!reconciler
            .outdated_reason(&result.kept_merges[0])
            .is_empty());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn run_reports_changed_and_missing_sources() {
        let root = unique_root("sources");
        let mut session = session_with(&root);
        let mut inventory = crate::merge_inventory::MergeInventorySnapshot::default();
        // The source file exists with different content: ChangedSource.
        let mut changed = script_merge("game/a.ws", "modA");
        changed.mods[0].source_file_path = Some(
            root.join("Mods")
                .join("modA")
                .join("game")
                .join("a.ws")
                .to_string_lossy()
                .into_owned(),
        );
        std::fs::create_dir_all(root.join("Mods").join("modA").join("game")).unwrap();
        std::fs::write(
            root.join("Mods").join("modA").join("game").join("a.ws"),
            b"changed",
        )
        .unwrap();
        inventory.merges.push(changed);
        // The source file is missing: MissingSource.
        let mut missing = script_merge("game/b.ws", "modB");
        missing.mods[0].source_file_path = Some(
            root.join("Mods")
                .join("modB")
                .join("game")
                .join("b.ws")
                .to_string_lossy()
                .into_owned(),
        );
        inventory.merges.push(missing);
        session.set_inventory(Some(inventory));
        // The merged outputs must exist so the merges reach the source checks
        // instead of being pruned for a missing output.
        for relative in ["game/a.ws", "game/b.ws"] {
            let output = root
                .join("Mods")
                .join("mod0000_MergedFiles")
                .join("content")
                .join("scripts")
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            std::fs::create_dir_all(output.parent().unwrap()).unwrap();
            std::fs::write(&output, b"merged").unwrap();
        }

        let host = StubHost::new();
        let mut reconciler = MergeReconciler::new(&mut session, &host);
        let result = reconciler.run(ReconcileLoadOrder::default());

        assert_eq!(result.merges_to_delete.len(), 2);
        assert!(result
            .merges_to_delete
            .iter()
            .any(|merge| merge.relative_path == "game/a.ws"));
        assert!(result
            .merges_to_delete
            .iter()
            .any(|merge| merge.relative_path == "game/b.ws"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn check_unregistered_outputs_removes_approved_files() {
        let root = unique_root("unregistered");
        let mut session = session_with(&root);
        // An output under the managed merged-mod folder that no record owns.
        let unregistered = root
            .join("Mods")
            .join("mod0000_MergedFiles")
            .join("content")
            .join("scripts")
            .join("game")
            .join("stray.ws");
        std::fs::create_dir_all(unregistered.parent().unwrap()).unwrap();
        std::fs::write(&unregistered, b"stray").unwrap();
        // An unclaimed disabled original with no active script.
        let disabled = root
            .join("Mods")
            .join("modA")
            .join("content")
            .join("scripts")
            .join("game")
            .join("orphan.ws.smr-disabled");
        std::fs::create_dir_all(disabled.parent().unwrap()).unwrap();
        std::fs::write(&disabled, b"disabled").unwrap();

        let host = StubHost::new();
        {
            let mut reconciler = MergeReconciler::new(&mut session, &host);
            let removed = reconciler.check_unregistered_outputs(None);
            assert!(removed, "removal should succeed");
            assert!(reconciler.unregistered_revision() > 0);
            assert!(reconciler.managed_merges_changed());
        }

        assert!(!unregistered.exists());
        assert!(!disabled.exists());
        assert!(root
            .join("Mods")
            .join("modA")
            .join("content")
            .join("scripts")
            .join("game")
            .join("orphan.ws")
            .is_file());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn check_unregistered_outputs_refuses_when_the_game_is_clean() {
        let root = unique_root("clean");
        let mut session = session_with(&root);
        let host = StubHost::new();
        let mut reconciler = MergeReconciler::new(&mut session, &host);
        assert!(reconciler.check_unregistered_outputs(None));
        assert!(!reconciler.has_retained_unowned_files());
        assert_eq!(reconciler.unregistered_revision(), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn remove_unregistered_rolls_back_bundle_metadata_rebuild_failures() {
        let root = unique_root("rollback");
        let mods = root.join("Mods");
        // One .bundle output plus its metadata.store: a failed metadata
        // rebuild must restore the original bytes and move the bundle back.
        let bundle_dir = mods
            .join("mod0000_MergedFiles")
            .join("content")
            .join("merged");
        std::fs::create_dir_all(&bundle_dir).unwrap();
        let bundle = bundle_dir.join("x.bundle");
        std::fs::write(&bundle, b"bundle").unwrap();
        // An owned bundle that stays behind forces the metadata rebuild.
        std::fs::write(bundle_dir.join("keep.bundle"), b"kept").unwrap();
        let metadata = bundle_dir.join("metadata.store");
        std::fs::write(&metadata, b"original").unwrap();

        let outputs = vec![UnregisteredMergeOutput {
            path: bundle.clone(),
            mod_root: mods.join("mod0000_MergedFiles"),
        }];
        let result =
            remove_unregistered_merge_outputs(&mods, &outputs, |_directory| false, || false, &[]);
        assert!(result.is_err());
        assert!(bundle.is_file());
        assert_eq!(std::fs::read(&metadata).unwrap(), b"original");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
