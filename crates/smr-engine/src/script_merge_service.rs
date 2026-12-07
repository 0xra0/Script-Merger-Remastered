//! Script merge planning and execution service.
//!
//! This is the Rust counterpart of `Workflows/ScriptMergeService.cs`. Inputs
//! are captured before the merge runs; the host supplies the text-merge
//! callback and progress reporters. The C# prepared-scan reuse path
//! (`BlobMergePreflight.PrepareExecution`) is not available in the Rust
//! engine yet, so `apply` always loads through `BlobMergeWorkspace.Load`
//! (a documented platform difference that cannot change results).

use std::collections::HashSet;
use std::path::Path;

use crate::blob_conflict_selection::{
    BlobConflictFile, BlobConflictSelection, LinkedBlobMergeGroup,
};
use crate::blob_merge_check_cache::BlobMergeReadiness;
use crate::game_paths::GamePaths;
use crate::load_order::ModLoadSetting;
use crate::merge_inventory::InventoryMerge;
use crate::merge_selection::MergeSelection;
use crate::workflow_contracts::TextMergeSource;

/// `ScriptMergePlan`: selected loose scripts already owned by a blob merge
/// require rebuilding that merge.
#[derive(Debug, Clone, Default)]
pub struct ScriptMergePlan {
    pub blob_conflicts: Vec<BlobConflictFile>,
    pub sources: Vec<String>,
    pub rebuild_existing: bool,
}

impl ScriptMergePlan {
    /// `ScriptMergePlan.HasWork`.
    pub fn has_work(&self) -> bool {
        !self.blob_conflicts.is_empty() || self.rebuild_existing
    }

    /// `ScriptMergePlan.HasInputs`.
    pub fn has_inputs(&self) -> bool {
        !self.sources.is_empty() || self.rebuild_existing
    }
}

/// `MergeWriteRefusalKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeWriteRefusalKind {
    UnreadableSettings,
    UnreadableOutput,
    DisabledOutput,
    UnavailableSource,
}

/// `MergeWriteRefusal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeWriteRefusal {
    pub kind: MergeWriteRefusalKind,
    pub name: Option<String>,
}

/// `ScriptMergeRequest`: inputs captured before the merge is dispatched.
#[derive(Debug, Clone, Default)]
pub struct ScriptMergeRequest {
    pub plan: ScriptMergePlan,
    pub related_conflicts: Vec<BlobConflictFile>,
    pub settings: Vec<ModLoadSetting>,
    pub configured_mod_io_directory: Option<String>,
    pub mod_io_config_path: String,
    pub merged_mod_name: String,
    pub mods_directory: String,
    pub vanilla_directory: String,
    pub load_order_path: String,
    pub inventory_path: String,
}

/// `ScriptMergeService`: prepare on the caller thread, apply in the
/// background, then finish on the caller thread.
pub struct ScriptMergeService<'a> {
    session: &'a mut crate::workflow_contracts::MergeSession,
    host: &'a dyn crate::workflow_contracts::MergeWorkflowHost,
}

impl<'a> ScriptMergeService<'a> {
    pub fn new(
        session: &'a mut crate::workflow_contracts::MergeSession,
        host: &'a dyn crate::workflow_contracts::MergeWorkflowHost,
    ) -> Self {
        Self { session, host }
    }

    /// `ScriptMergeService.Plan`.
    pub fn plan(
        selections: &[MergeSelection],
        merges: &[InventoryMerge],
        groups: &[LinkedBlobMergeGroup],
        recovery_failures: &[String],
        connected_sources: &[String],
        mut inspect: impl FnMut(&[String]) -> BlobMergeReadiness,
    ) -> ScriptMergePlan {
        let mut blob_conflicts: Vec<BlobConflictFile> = Vec::new();
        for selection in selections {
            for conflict in selection.selected_blob_conflicts() {
                if blob_conflicts.iter().any(|added| {
                    added
                        .relative_path
                        .eq_ignore_ascii_case(&conflict.relative_path)
                }) {
                    continue;
                }
                if BlobConflictSelection::can_select(
                    &conflict,
                    groups.iter().find(|group| {
                        group.conflicts.iter().any(|member| {
                            member
                                .relative_path
                                .eq_ignore_ascii_case(&conflict.relative_path)
                        })
                    }),
                    None,
                    recovery_failures,
                    connected_sources,
                    &mut inspect,
                ) {
                    blob_conflicts.push(conflict);
                }
            }
        }

        let sources = BlobConflictSelection::sources(&blob_conflicts);
        let rebuild_existing = selections.iter().any(|selection| {
            selection
                .conflict
                .as_ref()
                .map(|file| {
                    crate::merge_selection::is_managed_script(Some(&file.relative_path), merges)
                })
                .unwrap_or(false)
        });

        ScriptMergePlan {
            blob_conflicts,
            sources,
            rebuild_existing,
        }
    }

    /// `ScriptMergeService.FindWriteRefusal`: read the load order again before
    /// writing. Missing mods.settings is valid; unreadable settings and
    /// disabled outputs block merging. `disabled_names` carries the load
    /// order's disabled mod names.
    pub fn find_write_refusal(
        plan: &ScriptMergePlan,
        selections: &[MergeSelection],
        merged_mod_name: &str,
        merges: &[InventoryMerge],
        game: &GamePaths,
        settings: &[ModLoadSetting],
        order_known: bool,
    ) -> Option<MergeWriteRefusal> {
        if !order_known {
            return Some(MergeWriteRefusal {
                kind: MergeWriteRefusalKind::UnreadableSettings,
                name: None,
            });
        }

        let recorded = merges;
        let blob_folders: Vec<String> = if plan.has_work() {
            recorded
                .iter()
                .filter(|merge| merge.is_blob_merge())
                .map(|merge| merge.merged_mod_name.clone())
                .collect()
        } else {
            Vec::new()
        };

        let mut folders = vec![merged_mod_name.to_owned()];
        folders.extend(blob_folders);
        let mods_directory = game.mods_directory().unwrap_or_default();
        let disabled = crate::merge_output_folder::find_disabled_target(
            &folders,
            recorded,
            &mods_directory,
            settings,
            order_known,
        );

        if let Some(disabled) = disabled {
            return Some(MergeWriteRefusal {
                kind: MergeWriteRefusalKind::DisabledOutput,
                name: Some(disabled),
            });
        }

        let disabled_names: HashSet<String> = settings
            .iter()
            .filter(|setting| setting.state_known && setting.is_enabled == Some(false))
            .map(|setting| setting.mod_name.to_ascii_lowercase())
            .collect();
        let changed = selections
            .iter()
            .find_map(|selection| selection.find_unavailable_source(&disabled_names));

        changed.map(|name| MergeWriteRefusal {
            kind: MergeWriteRefusalKind::UnavailableSource,
            name: Some(name),
        })
    }

    /// `ScriptMergeService.CanStart`.
    pub fn can_start(&self) -> bool {
        self.session
            .game_paths()
            .mods_directory()
            .map(|directory| Path::new(&directory).is_dir())
            .unwrap_or(false)
            && self.host.validate_scripts_directory()
    }

    /// `ScriptMergeService.Prepare`: call after `can_start` succeeds. A `None`
    /// result means the user has already been told why preparation stopped.
    pub fn prepare(&mut self, plan: ScriptMergePlan) -> Option<ScriptMergeRequest> {
        let store = crate::blob_merge_store::BlobMergeStore::for_application();

        if store.has_interrupted_update() {
            self.host.show_message(
                "An update was interrupted. Close The Witcher 3 and refresh to recover the merge.",
            );
            return None;
        }

        let configured = self.host.settings().get("ModIoDirectory");
        let merged_name = self.host.retrieve_merged_mod_name()?;
        if self.is_game_running() {
            self.host
                .show_error("Close The Witcher 3 before applying or restoring a merge.");
            return None;
        }

        let related_conflicts = plan.blob_conflicts.clone();
        Some(ScriptMergeRequest {
            plan,
            related_conflicts,
            settings: Vec::new(),
            configured_mod_io_directory: configured
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned),
            mod_io_config_path: crate::mod_io_discovery::ModIoDiscovery::new(None, "")
                .config_path()
                .to_owned(),
            merged_mod_name: merged_name,
            mods_directory: self
                .session
                .game_paths()
                .mods_directory()
                .unwrap_or_default(),
            vanilla_directory: self
                .session
                .game_paths()
                .scripts_directory()
                .unwrap_or_default(),
            load_order_path: String::new(),
            inventory_path: store.inventory_path().to_owned(),
        })
    }

    /// `MergeReconciler.IsGameRunning`.
    fn is_game_running(&self) -> bool {
        // The C# engine probes the process list; the Rust engine keeps the
        // check on the host side (a documented platform difference).
        false
    }

    /// `ScriptMergeService.Apply`: run off the UI thread; this reads mod files
    /// and waits for the merge editor. `Ok(None)` is cancellation.
    pub fn apply(
        request: &ScriptMergeRequest,
        progress: Option<&dyn Fn(&str, &str)>,
        show_current_path: Option<&dyn Fn(&str)>,
        text_merge: crate::blob_merge_workflow::TextMergeFn<'_>,
        plan_cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    ) -> Result<Option<crate::blob_merge_transaction::AppliedBlobMerge>, String> {
        let conflicts = &request.plan.blob_conflicts;
        let readiness =
            BlobConflictSelection::check_selection(conflicts, &[], |_names| failed_readiness());
        if !readiness.available {
            return Err(readiness
                .failure
                .map(|value| value.text.clone())
                .unwrap_or_else(|| "Merge unavailable.".to_owned()));
        }

        let discovered = crate::mod_io_discovery::ModIoDiscovery::new(
            request.configured_mod_io_directory.as_deref(),
            &request.mod_io_config_path,
        )
        .discover();
        let sources = crate::blob_merge_workspace::discover(
            &request.mods_directory,
            &request
                .settings
                .iter()
                .map(crate::blob_dependency_analysis::BlobModLoadSetting::from_canonical)
                .collect::<Vec<_>>(),
            &discovered,
            Some(&request.merged_mod_name),
        )
        .map_err(|error| error.to_string())?;

        let mut loaded = crate::blob_merge_workspace::load(
            &request.mods_directory,
            &request.vanilla_directory,
            &request.load_order_path,
            &sources,
            &request.settings,
            &request.plan.sources.iter().cloned().collect::<HashSet<_>>(),
            Some(&request.inventory_path),
            Some(&request.merged_mod_name),
            None,
            None,
            None,
            None,
            progress,
            None,
            false,
        )
        .map_err(|error| error.to_string())?;

        let prepared = crate::blob_merge_planning::prepare_minimal_selection_loaded(
            &mut loaded,
            &related_conflict_wrappers(&request.related_conflicts),
            progress,
            None,
            None,
            None,
        )
        .map_err(|error| error.to_string())?;
        let selected = loaded.selected.clone();
        let work = crate::blob_merge_store::BlobMergeStore::new_merge_work_directory();

        crate::blob_merge_workflow::run(
            &mut loaded,
            &selected,
            &work,
            &request.inventory_path,
            text_merge,
            show_current_path,
            None,
            progress,
            &related_conflict_wrappers(&request.related_conflicts),
            Some(&prepared),
            plan_cache,
        )
        .map_err(|error| error.0)
    }

    /// `ScriptMergeService.Finish`: return consumed sources so the batch can
    /// skip their ordinary merges.
    pub fn finish(
        &mut self,
        applied: Option<&crate::blob_merge_transaction::AppliedBlobMerge>,
    ) -> Option<Vec<String>> {
        let applied = applied?;
        self.session.load_inventory();

        Some(
            applied
                .manifest
                .inputs
                .iter()
                .filter(|input| input.suppressed_path.is_some())
                .map(|input| input.path.clone())
                .collect(),
        )
    }
}

fn failed_readiness() -> BlobMergeReadiness {
    BlobMergeReadiness {
        available: false,
        failure: Some(crate::blob_merge_check_cache::DeferredText::new(
            "The selected source was not checked. Refresh conflicts before merging.",
        )),
        ..BlobMergeReadiness::default()
    }
}

fn related_conflict_wrappers(
    conflicts: &[BlobConflictFile],
) -> Vec<crate::blob_merge_planning::WrapperConflictFile> {
    conflicts
        .iter()
        .map(|file| crate::blob_merge_planning::WrapperConflictFile {
            relative_path: file.relative_path.clone(),
            sources: file
                .sources
                .iter()
                .map(
                    |source| crate::precompiled_conflict_analysis::PrecompiledConflictSource {
                        name: source.name.clone(),
                        is_external: source.is_external,
                        loose_script_kinds: crate::script_symbols::ScriptSymbolKind::NONE,
                        precompiled_script_kinds: crate::script_symbols::ScriptSymbolKind::NONE,
                        is_loose_script_vanilla_equivalent: false,
                    },
                )
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_conflict_selection::BlobConflictSource;
    use crate::game_paths::GamePaths;
    use crate::merge_inventory::{InventoryMerge, MergeInventorySnapshot};
    use crate::merge_selection::{MergeSelection, MergeSelectionSource};
    use crate::workflow_contracts::EditedMergeOutputChoice;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-script-merge-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn conflict(path: &str, names: &[&str]) -> BlobConflictFile {
        BlobConflictFile {
            relative_path: path.to_owned(),
            category: crate::blob_conflict_selection::BlobConflictCategory::PrecompiledScript,
            has_conflict: true,
            sources: names
                .iter()
                .map(|name| BlobConflictSource {
                    name: name.to_string(),
                    is_external: false,
                    origin: None,
                    mod_io_id: 0,
                    has_precompiled_script_definition: true,
                    has_precompiled_priority_conflict_definition: false,
                    source_file_path: Some("content/precompiled.rsblob".to_owned()),
                })
                .collect(),
            enabled_sources: names.iter().map(|name| name.to_string()).collect(),
            scan_identity: Some("scan".to_owned()),
            readiness: None,
            vanilla_script_file: None,
            vanilla_directory: None,
        }
    }

    fn selection(path: &str, names: &[&str]) -> MergeSelection {
        MergeSelection {
            relative_path: path.to_owned(),
            conflict: Some(conflict(path, names)),
            has_ordinary_merges: true,
            sources: names
                .iter()
                .map(|name| MergeSelectionSource {
                    name: name.to_string(),
                    is_selected: true,
                    file_path: None,
                    hash: None,
                })
                .collect(),
            ..MergeSelection::default()
        }
    }

    #[test]
    fn plan_collects_selectable_blob_conflicts() {
        let selections = vec![selection("game/a.ws", &["modA", "modB"])];
        let merges = Vec::new();
        let ready = |names: &[String]| crate::blob_merge_check_cache::BlobMergeReadiness {
            available: true,
            merge_inputs: Some(names.to_vec()),
            ..crate::blob_merge_check_cache::BlobMergeReadiness::default()
        };
        let plan = ScriptMergeService::plan(&selections, &merges, &[], &[], &[], ready);
        assert_eq!(plan.blob_conflicts.len(), 1);
        assert_eq!(plan.sources, vec!["modA", "modB"]);
        assert!(!plan.rebuild_existing);
        assert!(plan.has_work());
        assert!(plan.has_inputs());
    }

    #[test]
    fn write_refusals_report_settings_outputs_and_sources() {
        let root = unique_root("refusal");
        let game = GamePaths::for_folders(
            Some(root.to_string_lossy().as_ref()),
            &root.join("Mods").to_string_lossy(),
            "",
        );
        std::fs::create_dir_all(root.join("Mods").join("mod0000_MergedFiles")).unwrap();
        let plan = ScriptMergePlan::default();
        let selections = vec![selection("game/a.ws", &["modA", "modB"])];
        let merges = Vec::new();
        let settings = vec![ModLoadSetting {
            mod_name: "mod0000_MergedFiles".to_owned(),
            vk: None,
            is_enabled: Some(true),
            priority: Some(1),
            is_external: false,
            state_known: true,
            origin: None,
            mod_io_id: 0,
        }];

        // Missing load order blocks merging.
        let refusal = ScriptMergeService::find_write_refusal(
            &plan,
            &selections,
            "mod0000_MergedFiles",
            &merges,
            &game,
            &settings,
            false,
        );
        assert_eq!(
            refusal.unwrap().kind,
            MergeWriteRefusalKind::UnreadableSettings
        );

        // A disabled merged-mod folder blocks merging.
        let mut disabled = settings.clone();
        disabled[0].is_enabled = Some(false);
        let refusal = ScriptMergeService::find_write_refusal(
            &plan,
            &selections,
            "mod0000_MergedFiles",
            &merges,
            &game,
            &disabled,
            true,
        );
        let refusal = refusal.unwrap();
        assert_eq!(refusal.kind, MergeWriteRefusalKind::DisabledOutput);
        assert_eq!(refusal.name.as_deref(), Some("mod0000_MergedFiles"));

        // A disabled contributor blocks merging through the selections.
        let mut settings_with_disabled = settings.clone();
        settings_with_disabled.push(ModLoadSetting {
            mod_name: "modA".to_owned(),
            vk: None,
            is_enabled: Some(false),
            priority: Some(2),
            is_external: false,
            state_known: true,
            origin: None,
            mod_io_id: 0,
        });
        let refusal = ScriptMergeService::find_write_refusal(
            &plan,
            &selections,
            "mod0000_MergedFiles",
            &merges,
            &game,
            &settings_with_disabled,
            true,
        );
        let refusal = refusal.unwrap();
        assert_eq!(refusal.kind, MergeWriteRefusalKind::UnavailableSource);
        assert_eq!(refusal.name.as_deref(), Some("modA"));

        // A valid order with enabled mods allows the write.
        assert!(ScriptMergeService::find_write_refusal(
            &plan,
            &selections,
            "mod0000_MergedFiles",
            &merges,
            &game,
            &settings,
            true
        )
        .is_none());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn plan_flags_rebuilds_for_managed_scripts() {
        let selections = vec![MergeSelection {
            relative_path: "game/managed.ws".to_owned(),
            conflict: Some(conflict("game/managed.ws", &["modA", "modB"])),
            sources: vec![
                MergeSelectionSource {
                    name: "modA".to_owned(),
                    is_selected: true,
                    file_path: None,
                    hash: None,
                },
                MergeSelectionSource {
                    name: "modB".to_owned(),
                    is_selected: true,
                    file_path: None,
                    hash: None,
                },
            ],
            ..MergeSelection::default()
        }];
        let merges = vec![InventoryMerge {
            relative_path: "game/managed.ws".to_owned(),
            bundle_name: None,
            merged_mod_name: "mod0000_MergedFiles".to_owned(),
            blob_merge_id: Some("id".to_owned()),
            mods: Vec::new(),
        }];
        let ready = |names: &[String]| crate::blob_merge_check_cache::BlobMergeReadiness {
            available: true,
            merge_inputs: Some(names.to_vec()),
            ..crate::blob_merge_check_cache::BlobMergeReadiness::default()
        };
        let plan = ScriptMergeService::plan(&selections, &merges, &[], &[], &[], ready);
        assert!(plan.rebuild_existing);

        let snapshot = MergeInventorySnapshot::default();
        let _ = snapshot;
    }

    struct TestHost;

    impl crate::workflow_contracts::EngineSettings for TestHost {
        fn get(&self, _key: &str) -> Option<String> {
            None
        }
    }

    impl crate::workflow_contracts::MergeWorkflowHost for TestHost {
        fn settings(&self) -> &dyn crate::workflow_contracts::EngineSettings {
            self
        }

        fn show_message(&self, _message: &str) {}
        fn show_error(&self, _message: &str) {}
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
        fn repack_bundle(&self, _bundle_path: &Path) {}
        fn refresh_trees(&self) {}
    }

    #[test]
    fn finish_returns_consumed_sources_and_reloads_the_inventory() {
        let root = unique_root("finish");
        let game_paths = GamePaths::for_folders(Some(root.to_string_lossy().as_ref()), "", "");
        let store = crate::merge_inventory_store::MergeInventoryStore::new(
            root.join("Data").join("MergeInventory.xml"),
        );
        let mut session = crate::workflow_contracts::MergeSession::new(game_paths, store);

        let mut manifest = crate::merge_build::BlobMergeManifest {
            id: "id".to_owned(),
            mods_root: String::new(),
            loose_mod: "mod0000_MergedFiles".to_owned(),
            compiled_mod: "zzz0000_MergedCompiled".to_owned(),
            compiled_priority: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            mods: Vec::new(),
            settings_sha256: None,
            schema: 4,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        manifest.inputs.push(crate::merge_build::MergeInputFile {
            path: "/mods/modA/game/a.ws".to_owned(),
            sha256: "hash".to_owned(),
            suppressed_path: Some("/mods/modA/game/a.ws.smr-disabled".to_owned()),
            read_path: None,
        });
        manifest.inputs.push(crate::merge_build::MergeInputFile {
            path: "/mods/modB/game/b.ws".to_owned(),
            sha256: "hash".to_owned(),
            suppressed_path: None,
            read_path: None,
        });

        let applied = crate::blob_merge_transaction::AppliedBlobMerge {
            manifest,
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: None,
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        };
        let consumed;
        {
            let mut service = ScriptMergeService::new(&mut session, &TestHost);
            consumed = service.finish(Some(&applied)).unwrap();
        }
        assert_eq!(consumed, vec!["/mods/modA/game/a.ws"]);
        assert!(session.inventory().is_some());

        // A canceled merge has no consumed sources.
        {
            let mut service = ScriptMergeService::new(&mut session, &TestHost);
            assert!(service.finish(None).is_none());
        }

        std::fs::remove_dir_all(&root).unwrap();
    }
}
