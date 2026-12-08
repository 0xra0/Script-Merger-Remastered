//! The "Mods and load order" screen wired to the ported engine modules:
//! `AppSettings` supplies the paths, `GamePaths`/`app_paths` validate them,
//! `ModFileIndex::build` runs the conflict scan and `CustomLoadOrder`
//! edits and saves `mods.settings`.

use eframe::egui;
use smr_engine::app_paths;
use smr_engine::app_settings::AppSettings;
use smr_engine::custom_load_order;
use smr_engine::game_paths::GamePaths;
use smr_engine::game_settings_location;
use smr_engine::load_order::ModLoadSetting;
use smr_engine::mod_file_index::{ModFileIndex, ScanSettings};

use crate::localization::{tr, trf};
use crate::scan_state::{ScanState, ScanSummary};

pub struct ModsScreen {
    game_directory: String,
    mods_directory: String,
    game_settings_directory: String,
    check_scripts: bool,
    check_bundles: bool,
    load_order: Vec<ModLoadSetting>,
    load_order_path: Option<String>,
    load_order_error: Option<String>,
    load_order_message: Option<String>,
}

impl Default for ModsScreen {
    fn default() -> Self {
        let mut screen = Self {
            game_directory: String::new(),
            mods_directory: String::new(),
            game_settings_directory: String::new(),
            check_scripts: true,
            check_bundles: true,
            load_order: Vec::new(),
            load_order_path: None,
            load_order_error: None,
            load_order_message: None,
        };
        screen.reload_load_order();
        screen
    }
}

impl ModsScreen {
    fn settings_directory(&self) -> String {
        if !self.game_settings_directory.trim().is_empty() {
            return self.game_settings_directory.trim().to_owned();
        }
        game_settings_location::directory_path(
            if self.game_settings_directory.trim().is_empty() {
                None
            } else {
                Some(self.game_settings_directory.trim())
            },
            None,
        )
    }

    fn load_order_file(&self) -> Option<String> {
        self.load_order_path
            .clone()
            .or_else(|| Some(format!("{}/mods.settings", self.settings_directory())))
    }

    fn reload_load_order(&mut self) {
        self.load_order_error = None;
        self.load_order_path = None;
        self.load_order = Vec::new();

        let Some(file) = self.load_order_file() else {
            return;
        };
        let path = std::path::Path::new(&file);
        if !path.is_file() {
            return;
        }

        match custom_load_order::parse_file_to_mods(path, false) {
            Ok(mods) => {
                self.load_order = mods;
                self.load_order_path = Some(file);
            }
            Err(error) => self.load_order_error = Some(error),
        }
    }

    pub(crate) fn run_scan(&mut self, scan: &mut ScanState, settings: Option<&AppSettings>) {
        scan.error = None;
        scan.summary = None;
        scan.progress = None;

        // Global shortcuts run the scan with the configured paths even when
        // the Mods screen was never visited.
        if self.game_directory.is_empty() || self.mods_directory.is_empty() {
            if let Some(settings) = settings {
                if self.game_directory.is_empty() {
                    self.game_directory = settings.get("GameDirectory");
                }
                if self.mods_directory.is_empty() {
                    self.mods_directory = settings.get("ModsDirectory");
                }
                if self.game_settings_directory.is_empty() {
                    self.game_settings_directory = settings.get("GameSettingsDirectory");
                }
            }
        }

        let mods = self.mods_directory.trim().to_owned();
        if !app_paths::validate_mods_directory(&mods) {
            scan.error = Some(tr("Mods", "The mods directory could not be created."));
            return;
        }

        let game = GamePaths::from_parts(
            if self.game_directory.trim().is_empty() {
                None
            } else {
                Some(self.game_directory.trim())
            },
            Some(&mods),
            None,
        );

        let mut index = ModFileIndex::new(None);
        let progress = std::sync::Mutex::new(None::<smr_engine::mod_file_index::ScanProgress>);
        let progress_capture = |reported: smr_engine::mod_file_index::ScanProgress| {
            *progress.lock().unwrap() = Some(reported);
        };
        index.build(
            &game,
            &ScanSettings {
                check_scripts: self.check_scripts,
                check_bundles: self.check_bundles,
                merged_mod_name: settings
                    .map(|settings| {
                        let merged = settings.get("MergedModName");
                        if merged.trim().is_empty() {
                            None
                        } else {
                            Some(merged)
                        }
                    })
                    .unwrap_or_else(|| Some("mod0000_MergedFiles".to_owned())),
                ignore_mod_names: settings
                    .map(|settings| {
                        settings
                            .get("IgnoreModNames")
                            .split(',')
                            .map(|name| name.trim().to_owned())
                            .filter(|name| !name.is_empty())
                            .collect()
                    })
                    .unwrap_or_default(),
                load_order: None,
                settings_path: self
                    .load_order_file()
                    .filter(|file| std::path::Path::new(file).is_file()),
            },
            &[],
            Some(&&progress_capture),
        );

        scan.index = Some(index);
        scan.progress = progress.into_inner().unwrap();
        let index = scan.index.as_ref().unwrap();
        scan.summary = Some(ScanSummary {
            mod_count: index.mod_count,
            file_count: index.files.len(),
            conflict_count: index.conflicts().len(),
            scripts_scanned: index.scripts_scanned,
        });
    }

    fn save_load_order(&mut self) {
        self.load_order_message = None;
        self.load_order_error = None;
        let Some(directory) = self.load_order_file().and_then(|file| {
            std::path::Path::new(&file)
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
        }) else {
            return;
        };

        match custom_load_order::save(&self.load_order, &directory) {
            Ok(()) => {
                self.load_order_message = Some(tr("Mods", "mods.settings saved."));
                self.reload_load_order();
            }
            Err(error) => self.load_order_error = Some(error),
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        scan: &mut ScanState,
        settings: Option<&AppSettings>,
    ) {
        if self.game_directory.is_empty() && self.mods_directory.is_empty() {
            if let Some(settings) = settings {
                self.game_directory = settings.get("GameDirectory");
                self.mods_directory = settings.get("ModsDirectory");
                self.game_settings_directory = settings.get("GameSettingsDirectory");
                self.check_scripts = settings.get_bool("CheckScripts").unwrap_or(true);
                self.check_bundles = settings.get_bool("CheckBundles").unwrap_or(true);
            }
        }
        ui.heading(tr("Shell", "Mods and load order"));
        ui.label(tr("Mods", "Paths come from the portable settings file."));
        ui.add_space(10.0);

        egui::Grid::new("mods_paths")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label(tr("Mods", "Game folder"));
                ui.add_sized(
                    [440.0, 24.0],
                    egui::TextEdit::singleline(&mut self.game_directory),
                );
                ui.end_row();
                ui.label(tr("Mods", "Mods folder"));
                ui.add_sized(
                    [440.0, 24.0],
                    egui::TextEdit::singleline(&mut self.mods_directory),
                );
                ui.end_row();
                ui.label(tr("Mods", "Game settings folder"));
                ui.add_sized(
                    [440.0, 24.0],
                    egui::TextEdit::singleline(&mut self.game_settings_directory).hint_text(tr(
                        "Mods",
                        "Empty resolves the Witcher 3 folder in Documents",
                    )),
                );
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.check_scripts, tr("Mods", "Check scripts"));
            ui.checkbox(&mut self.check_bundles, tr("Mods", "Check bundles"));
            if ui.button(tr("Mods", "Scan mods")).clicked() {
                self.run_scan(scan, settings);
            }
            if ui.button(tr("Mods", "Reload load order")).clicked() {
                self.reload_load_order();
            }
        });

        if let Some(error) = &scan.error {
            ui.add_space(8.0);
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(summary) = &scan.summary {
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.label(trf(
                    "Mods",
                    "Discovered mods: {0}",
                    &[summary.mod_count.to_string()],
                ));
                ui.label(trf(
                    "Mods",
                    "Indexed files: {0}",
                    &[summary.file_count.to_string()],
                ));
                ui.label(trf(
                    "Mods",
                    "Conflicting files: {0}",
                    &[summary.conflict_count.to_string()],
                ));
                ui.label(trf(
                    "Mods",
                    "Script content scanned: {0}",
                    &[tr(
                        "Mods",
                        if summary.scripts_scanned { "yes" } else { "no" },
                    )],
                ));
                if let Some(progress) = &scan.progress {
                    ui.label(
                        egui::RichText::new(trf(
                            "Mods",
                            "Last phase: {0} ({1}%)",
                            &[
                                tr("ModFileIndex", &progress.phase),
                                progress.percent.to_string(),
                            ],
                        ))
                        .weak(),
                    );
                }
            });
        }

        ui.add_space(14.0);
        ui.heading(tr("Mods", "Load order (mods.settings)"));
        if let Some(error) = &self.load_order_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(file) = &self.load_order_path {
            ui.label(egui::RichText::new(file).weak());
        } else {
            ui.label(
                egui::RichText::new(tr(
                    "Mods",
                    "No mods.settings found for the configured folders.",
                ))
                .weak(),
            );
        }

        ui.add_space(6.0);
        let mut changed = false;
        egui::ScrollArea::vertical()
            .id_salt("load_order_scroll")
            .max_height(280.0)
            .show(ui, |ui| {
                egui::Grid::new("load_order_rows")
                    .num_columns(4)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for index in 0..self.load_order.len() {
                            let setting = &mut self.load_order[index];
                            let mut enabled = setting.is_enabled.unwrap_or(false);
                            if ui.checkbox(&mut enabled, &setting.mod_name).changed() {
                                setting.is_enabled = Some(enabled);
                                changed = true;
                            }
                            ui.label(tr(
                                "Mods",
                                if setting.is_external {
                                    "external"
                                } else {
                                    "conventional"
                                },
                            ));
                            let mut priority = setting.priority.unwrap_or(0);
                            if ui
                                .add(
                                    egui::DragValue::new(&mut priority)
                                        .prefix(tr("Mods", "Priority ")),
                                )
                                .changed()
                            {
                                setting.priority = Some(priority);
                                changed = true;
                            }
                            ui.end_row();
                        }
                    });
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(changed, egui::Button::new(tr("Mods", "Save mods.settings")))
                .clicked()
            {
                self.save_load_order();
            }
            if let Some(message) = &self.load_order_message {
                ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_GREEN));
            }
        });
    }
}
