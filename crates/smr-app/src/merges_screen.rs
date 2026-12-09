//! The Merges screen: the ported merges tree. Every merge recorded in
//! `MergeInventory.xml` is listed with its source mods, with the C# merge
//! search (mod or file, wildcards supported) and the delete actions
//! (`BtnDeleteMerges_Click` / `BtnDeleteAllMerges_Click`, which the C# runs
//! through `MergeDeletionService`).

use std::collections::HashSet;

use eframe::egui;
use smr_engine::app_settings::AppSettings;
use smr_engine::conflict_search;
use smr_engine::game_paths::GamePaths;
use smr_engine::merge_deletion_service::MergeDeletionService;
use smr_engine::merge_inventory::{InventoryMerge, InventoryMergeKind};
use smr_engine::mod_file_categories::{self, CategoryId};
use smr_engine::workflow_contracts::MergeSession;

use crate::host::AppMergeHost;
use crate::localization::{tr, trf};
use crate::scan_state::ScanState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Mods,
    Files,
}

/// A stable selection key: the inventory can be reloaded between frames.
type MergeKey = (String, String, Option<String>);

fn merge_key(merge: &InventoryMerge) -> MergeKey {
    (
        merge.merged_mod_name.clone(),
        merge.relative_path.clone(),
        merge.bundle_name.clone(),
    )
}

pub struct MergesScreen {
    query: String,
    pub mode: SearchMode,
    selected: HashSet<MergeKey>,
    /// The game directory the loaded session belongs to; a settings change
    /// rebuilds it.
    session_game: String,
    session: Option<MergeSession>,
    error: Option<String>,
    outcome: Option<String>,
    progress: Vec<String>,
    /// The modification time of `MergeInventory.xml` at the last load; a
    /// different mtime forces a reload, so merges created on other screens
    /// (and external changes) show up on the next frame.
    loaded_mtime: Option<std::time::SystemTime>,
}

impl Default for MergesScreen {
    fn default() -> Self {
        Self {
            query: String::new(),
            mode: SearchMode::Mods,
            selected: HashSet::new(),
            session_game: String::new(),
            session: None,
            error: None,
            outcome: None,
            progress: Vec::new(),
            loaded_mtime: None,
        }
    }
}

impl MergesScreen {
    /// The session's inventory, reloading when the game directory changes.
    fn session(&mut self, settings: &AppSettings) -> Option<&MergeSession> {
        let game_directory = settings.get("GameDirectory");
        if game_directory.trim().is_empty() {
            return None;
        }
        if self.session.is_none() || self.session_game != game_directory {
            let mods_directory = settings.get("ModsDirectory");
            let game_paths =
                GamePaths::from_parts(Some(&game_directory), Some(&mods_directory), None);
            let mut session = MergeSession::for_game(game_paths);
            session.load_inventory();
            self.session_game = game_directory;
            self.session = Some(session);
        }
        self.session.as_ref()
    }

    /// The visible merges: the query filters through the ported search
    /// helpers; an empty query shows every merge in inventory order.
    fn visible(&self, merges: &[InventoryMerge]) -> Vec<usize> {
        if self.query.trim().is_empty() {
            return (0..merges.len()).collect();
        }

        merges
            .iter()
            .enumerate()
            .filter(|(_, merge)| match self.mode {
                SearchMode::Mods => merge
                    .mods
                    .iter()
                    .any(|source| conflict_search::is_mod_name_match(&source.name, &self.query)),
                SearchMode::Files => {
                    conflict_search::is_file_match(&merge.relative_path, &self.query)
                }
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        scan: &mut ScanState,
        settings: Option<&AppSettings>,
    ) {
        ui.heading(tr("Shell", "Merges"));
        let Some(settings) = settings else {
            ui.label(tr(
                "Merges",
                "No settings file found. Configure the game folder on the Settings screen.",
            ));
            return;
        };

        let merges: Vec<InventoryMerge> = match self.load(settings) {
            Some(inventory) => inventory.merges.clone(),
            None => {
                ui.label(tr(
                    "Merges",
                    "No game folder configured. Set it on the Settings screen.",
                ));
                return;
            }
        };

        if merges.is_empty() {
            ui.label(tr(
                "Merges",
                "No merges recorded yet. Create merges on the Conflicts screen; they are recorded in MergeInventory.xml.",
            ));
            return;
        }

        ui.label(trf(
            "Merges",
            "{0} merges recorded.",
            &[merges.len().to_string()],
        ));

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                [360.0, 24.0],
                egui::TextEdit::singleline(&mut self.query).hint_text(tr(
                    "Conflicts",
                    "Search by mod or file — wildcards like * are supported",
                )),
            );
            if ui
                .selectable_label(self.mode == SearchMode::Mods, tr("Conflicts", "Mods"))
                .clicked()
            {
                self.mode = SearchMode::Mods;
            }
            if ui
                .selectable_label(self.mode == SearchMode::Files, tr("Conflicts", "Files"))
                .clicked()
            {
                self.mode = SearchMode::Files;
            }
        });

        ui.add_space(6.0);
        let visible = self.visible(&merges);
        if visible.is_empty() {
            ui.label(egui::RichText::new(tr("MainForm.MergeSearch", "No matching merges")).weak());
        }

        egui::ScrollArea::vertical()
            .id_salt("merges_scroll")
            .max_height(280.0)
            .show(ui, |ui| {
                for position in &visible {
                    let merge = &merges[*position];
                    let sources: Vec<&str> = merge
                        .mods
                        .iter()
                        .map(|source| source.name.as_str())
                        .collect();
                    let label = format!(
                        "{} — {} ({})",
                        merge.relative_path,
                        sources.join(", "),
                        kind_display(merge.kind())
                    );
                    let mut checked = self.selected.contains(&merge_key(merge));
                    if ui.checkbox(&mut checked, &label).changed() {
                        if checked {
                            self.selected.insert(merge_key(merge));
                        } else {
                            self.selected.remove(&merge_key(merge));
                        }
                    }
                }
            });

        ui.add_space(10.0);
        let selected_merges: Vec<InventoryMerge> = merges
            .iter()
            .filter(|merge| self.selected.contains(&merge_key(merge)))
            .cloned()
            .collect();
        ui.horizontal(|ui| {
            let delete_selected = ui.add_enabled(
                !selected_merges.is_empty(),
                egui::Button::new(tr("MainForm", "Delete Selected Merges")),
            );
            let search_active = !self.query.trim().is_empty();
            let delete_all_label = if search_active {
                tr("MainForm.MergeSearch", "Delete Matching Merges")
            } else {
                tr("MainForm", "Delete All Merges")
            };
            let delete_all =
                ui.add_enabled(!visible.is_empty(), egui::Button::new(delete_all_label));

            if delete_selected.clicked() {
                self.run_deletion(&selected_merges, false, scan, settings);
            } else if delete_all.clicked() {
                let targets: Vec<InventoryMerge> = visible
                    .iter()
                    .filter_map(|position| merges.get(*position).cloned())
                    .collect();
                self.run_deletion(&targets, !search_active, scan, settings);
            }
        });

        if let Some(outcome) = &self.outcome {
            ui.add_space(6.0);
            ui.label(outcome);
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        for line in &self.progress {
            ui.label(egui::RichText::new(line).weak());
        }
    }

    /// The session's inventory, reloading when the game directory changed.
    fn load(
        &mut self,
        settings: &AppSettings,
    ) -> Option<&smr_engine::merge_inventory::MergeInventorySnapshot> {
        if inventory_mtime() != self.loaded_mtime {
            self.session = None;
        }
        self.session(settings)?;
        self.loaded_mtime = inventory_mtime();
        self.session.as_ref()?.inventory()
    }

    /// C# `DeleteMerges`: run the deletion through the ported
    /// `MergeDeletionService`, then reload the inventory and refresh the
    /// scan results.
    fn run_deletion(
        &mut self,
        selected: &[InventoryMerge],
        delete_all: bool,
        scan: &mut ScanState,
        settings: &AppSettings,
    ) {
        if selected.is_empty() {
            return;
        }

        let game_directory = settings.get("GameDirectory");
        let mods_directory = settings.get("ModsDirectory");
        let game_paths = GamePaths::from_parts(Some(&game_directory), Some(&mods_directory), None);
        let mut session = MergeSession::for_game(game_paths);
        session.load_inventory();

        let host = AppMergeHost::new(settings.clone());
        let outcome = {
            let mut service = MergeDeletionService::new(&mut session, &host);
            service.delete(selected, delete_all)
        };

        self.progress = host.take_progress();
        let errors = host.take_messages();
        match outcome {
            Ok(()) => {
                self.outcome = Some(trf(
                    "Merges",
                    "Deleted {0} merges.",
                    &[selected.len().to_string()],
                ));
                self.error = (!errors.is_empty()).then(|| errors.join("\n"));
            }
            Err(error) => {
                self.outcome = None;
                let mut all = errors;
                all.push(error.0);
                self.error = Some(all.join("\n"));
            }
        }

        // Reload the saved inventory for the next visit and clear the stale
        // scan, whose conflicts changed with the removed merges.
        session.load_inventory();
        self.session = Some(session);
        self.session_game = game_directory;
        self.loaded_mtime = inventory_mtime();
        self.selected.clear();
        scan.index = None;
        scan.summary = None;
    }
}

/// The modification time of the application's `MergeInventory.xml` (C#
/// `GamePaths.InventoryFile`, resolved against the working directory).
fn inventory_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join("MergeInventory.xml"),
    )
    .ok()
    .and_then(|metadata| metadata.modified().ok())
}

fn kind_display(kind: InventoryMergeKind) -> String {
    let id = match kind {
        InventoryMergeKind::Script => CategoryId::Script,
        InventoryMergeKind::Xml => CategoryId::Xml,
        InventoryMergeKind::Bundle => CategoryId::BundleText,
        InventoryMergeKind::PrecompiledScript => CategoryId::PrecompiledScript,
        InventoryMergeKind::Other => CategoryId::FlatNotMergeable,
    };
    mod_file_categories::category(id).display_name_with(tr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_actions::create_all_script_merges;
    use smr_engine::app_settings::AppSettings;

    /// End-to-end: create a script merge through the app wiring, then delete
    /// it through the merges screen's deletion path. The merged output must
    /// disappear and the inventory must end up empty — this also pins the
    /// inventory location (the application's working directory, like the C#).
    #[test]
    fn deletion_removes_the_output_and_the_record() {
        let _cwd_guard = crate::host::CWD_LOCK.lock().unwrap();
        let root = std::env::temp_dir().join(format!("smr-merges-e2e-{:?}", std::process::id()));
        let game = root.join("game");
        for (folder, body) in [
            ("content/content0/scripts", "function GetDamage(): int\r\n{\r\n\treturn 5;\r\n}\r\n"),
            ("mods/modAlpha/content/scripts", "function GetDamage(): int\r\n{\r\n\treturn 15;\r\n}\r\n"),
            (
                "mods/modBeta/content/scripts",
                "function GetDamage(): int\r\n{\r\n\treturn 5;\r\n}\r\n\r\nfunction GetArmor(): int\r\n{\r\n\treturn 7;\r\n}\r\n",
            ),
        ] {
            let base = game.join(folder);
            std::fs::create_dir_all(&base).unwrap();
            std::fs::write(base.join("game.ws"), body).unwrap();
        }

        let game_root = game.to_string_lossy().into_owned();
        let settings_file = root.join("settings.xml");
        let mut settings =
            AppSettings::new(&settings_file.to_string_lossy()).expect("portable settings file");
        settings.set("GameDirectory", &game_root);
        settings.set(
            "ModsDirectory",
            game.join("mods").to_string_lossy().as_ref(),
        );
        settings.set("MergedModName", "modMerged");

        // Scan and create the merge first.
        let game_paths =
            smr_engine::game_paths::GamePaths::from_parts(Some(&game_root), None, None);
        let scan_settings = smr_engine::mod_file_index::ScanSettings {
            check_scripts: true,
            check_bundles: false,
            ..Default::default()
        };
        let mut index = smr_engine::mod_file_index::ModFileIndex::default();
        index.build(&game_paths, &scan_settings, &[], None);
        assert_eq!(index.conflicts().len(), 1);
        let mut scan = ScanState {
            index: Some(index),
            ..Default::default()
        };

        let previous = std::env::current_dir().unwrap();
        std::env::set_current_dir(&root).unwrap();
        let outcome = create_all_script_merges(&mut scan, Some(&settings));
        let outcome = outcome.expect("the merge must run");
        assert!(
            outcome.warnings.is_empty(),
            "{}",
            outcome.warnings.join("\n")
        );

        let merged_output = game
            .join("mods")
            .join("modMerged")
            .join("content")
            .join("scripts")
            .join("game.ws");
        assert!(merged_output.is_file(), "the merged output must exist");

        // The inventory lives next to the application (the working
        // directory), not under the game folder.
        assert!(root.join("MergeInventory.xml").is_file());

        // Now delete the merge through the screen's deletion path.
        let mut session = {
            let game_directory = settings.get("GameDirectory");
            let mods_directory = settings.get("ModsDirectory");
            let paths = GamePaths::from_parts(Some(&game_directory), Some(&mods_directory), None);
            let mut session = MergeSession::for_game(paths);
            session.load_inventory();
            session
        };
        let merges: Vec<InventoryMerge> = session
            .inventory()
            .expect("inventory loaded")
            .merges
            .clone();
        assert_eq!(merges.len(), 1);

        let host = AppMergeHost::new(settings.clone());
        {
            let mut service = MergeDeletionService::new(&mut session, &host);
            service
                .delete(&merges, false)
                .expect("the deletion must run");
        }
        session.load_inventory();
        assert!(
            session
                .inventory()
                .expect("inventory loaded")
                .merges
                .is_empty(),
            "the inventory must be empty after the deletion"
        );
        assert!(
            !merged_output.is_file(),
            "the merged output must be deleted"
        );
        std::env::set_current_dir(previous).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
