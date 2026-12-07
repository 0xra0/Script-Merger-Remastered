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
use smr_engine::mod_file_index::{ModFileIndex, ScanProgress, ScanSettings};

pub struct ModsScreen {
    settings: Option<AppSettings>,
    game_directory: String,
    mods_directory: String,
    game_settings_directory: String,
    check_scripts: bool,
    check_bundles: bool,
    scan_result: Option<ScanSummary>,
    scan_error: Option<String>,
    progress: Option<ScanProgress>,
    load_order: Vec<ModLoadSetting>,
    load_order_path: Option<String>,
    load_order_error: Option<String>,
    load_order_message: Option<String>,
}

#[derive(Debug, Clone)]
struct ScanSummary {
    mod_count: usize,
    file_count: usize,
    conflict_count: usize,
    scripts_scanned: bool,
}

impl Default for ModsScreen {
    fn default() -> Self {
        let settings = AppSettings::new(
            &std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
        .ok();

        let (game, mods, game_settings, check_scripts, check_bundles) = settings
            .as_ref()
            .map(|settings| {
                (
                    settings.get("GameDirectory"),
                    settings.get("ModsDirectory"),
                    settings.get("GameSettingsDirectory"),
                    settings.get_bool("CheckScripts").unwrap_or(true),
                    settings.get_bool("CheckBundles").unwrap_or(true),
                )
            })
            .unwrap_or_default();

        let mut screen = Self {
            settings,
            game_directory: game,
            mods_directory: mods,
            game_settings_directory: game_settings,
            check_scripts,
            check_bundles,
            scan_result: None,
            scan_error: None,
            progress: None,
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

    fn run_scan(&mut self) {
        self.scan_error = None;
        self.scan_result = None;

        let mods = self.mods_directory.trim().to_owned();
        if !app_paths::validate_mods_directory(&mods) {
            self.scan_error = Some("The mods directory could not be created.".to_owned());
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
        let progress = std::sync::Mutex::new(None::<ScanProgress>);
        let progress_capture = |reported: ScanProgress| {
            *progress.lock().unwrap() = Some(reported);
        };
        index.build(
            &game,
            &ScanSettings {
                check_scripts: self.check_scripts,
                check_bundles: self.check_bundles,
                merged_mod_name: self
                    .settings
                    .as_ref()
                    .map(|settings| {
                        let merged = settings.get("MergedModName");
                        if merged.trim().is_empty() {
                            None
                        } else {
                            Some(merged)
                        }
                    })
                    .unwrap_or_else(|| Some("mod0000_MergedFiles".to_owned())),
                ignore_mod_names: self
                    .settings
                    .as_ref()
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
            },
            &[],
            Some(&&progress_capture),
        );

        self.progress = progress.into_inner().unwrap();
        self.scan_result = Some(ScanSummary {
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
                self.load_order_message = Some("mods.settings saved.".to_owned());
                self.reload_load_order();
            }
            Err(error) => self.load_order_error = Some(error),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.heading("Mods and load order");
        ui.label(
            "Paths come from the portable settings file; the scan and the \
             load-order editor run on the ported engine modules.",
        );
        ui.add_space(10.0);

        egui::Grid::new("mods_paths")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("Game folder");
                ui.add_sized(
                    [440.0, 24.0],
                    egui::TextEdit::singleline(&mut self.game_directory),
                );
                ui.end_row();
                ui.label("Mods folder");
                ui.add_sized(
                    [440.0, 24.0],
                    egui::TextEdit::singleline(&mut self.mods_directory),
                );
                ui.end_row();
                ui.label("Game settings folder");
                ui.add_sized(
                    [440.0, 24.0],
                    egui::TextEdit::singleline(&mut self.game_settings_directory)
                        .hint_text("Empty resolves the Witcher 3 folder in Documents"),
                );
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.check_scripts, "Check scripts");
            ui.checkbox(&mut self.check_bundles, "Check bundles");
            if ui.button("Scan mods").clicked() {
                self.run_scan();
            }
            if ui.button("Reload load order").clicked() {
                self.reload_load_order();
            }
        });

        if let Some(error) = &self.scan_error {
            ui.add_space(8.0);
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(summary) = &self.scan_result {
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.label(format!("Discovered mods: {}", summary.mod_count));
                ui.label(format!("Indexed files: {}", summary.file_count));
                ui.label(format!("Conflicting files: {}", summary.conflict_count));
                ui.label(format!(
                    "Script content scanned: {}",
                    if summary.scripts_scanned { "yes" } else { "no" }
                ));
                if let Some(progress) = &self.progress {
                    ui.label(
                        egui::RichText::new(format!(
                            "Last phase: {} ({}%)",
                            progress.phase, progress.percent
                        ))
                        .weak(),
                    );
                }
            });
        }

        ui.add_space(14.0);
        ui.heading("Load order (mods.settings)");
        if let Some(error) = &self.load_order_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(file) = &self.load_order_path {
            ui.label(egui::RichText::new(file).weak());
        } else {
            ui.label(
                egui::RichText::new("No mods.settings found for the configured folders.").weak(),
            );
        }

        ui.add_space(6.0);
        let mut changed = false;
        egui::ScrollArea::vertical()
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
                            ui.label(if setting.is_external {
                                "external"
                            } else {
                                "conventional"
                            });
                            let mut priority = setting.priority.unwrap_or(0);
                            if ui
                                .add(egui::DragValue::new(&mut priority).prefix("Priority "))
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
                .add_enabled(changed, egui::Button::new("Save mods.settings"))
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
