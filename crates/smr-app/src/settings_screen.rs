//! Settings screen: edits the portable `AppSettings` XML through the
//! ported engine module, mirroring the original settings tabs.

use crate::localization::tr;
use eframe::egui;
use smr_engine::app_settings::AppSettings;

/// The user-facing keys, in the order the original app.config declares
/// them. Colors and window geometry stay on the platform side for now.
const TEXT_KEYS: &[(&str, &str)] = &[
    ("GameDirectory", "Witcher 3 game folder"),
    ("ModIoDirectory", "Mod.io folder"),
    ("GameSettingsDirectory", "Game settings folder"),
    ("ModsDirectory", "Mods folder"),
    ("IgnoreModNames", "Ignored mod names (comma separated)"),
    ("MergedModName", "Merged mod name"),
    ("KDiff3Path", "KDiff3 executable"),
    ("WccLitePath", "WccLite executable"),
    ("UiLanguage", "UI language"),
];

/// The platform/appearance keys the original settings expose; the shell
/// renders them as numbers and applies the theme live.
const NUMERIC_KEYS: &[(&str, &str)] = &[
    ("ColorTheme", "Theme (0 system, 1 light, 2 dark)"),
    ("ConflictListFontSize", "Conflict list font size"),
    ("StartWidth", "Start width (0 = default)"),
    ("StartHeight", "Start height (0 = default)"),
];

const BOOL_KEYS: &[(&str, &str)] = &[
    ("AccentColor", "Use the accent color"),
    ("CollapseIdenticalConflicts", "Collapse identical conflicts"),
    ("CollapseCustomLoadOrder", "Collapse custom load order"),
    ("CollapseNotMergeable", "Collapse not mergeable conflicts"),
    ("ReviewEachMerge", "Review each merge"),
    ("ReportAfterMerge", "Report after merge"),
    ("ReportAfterPack", "Report after pack"),
    ("AutoCreateScriptMerges", "Auto create script merges"),
    ("AutoDeleteOldMerges", "Auto delete old merges"),
    ("AutoOverwriteOldMerges", "Auto overwrite old merges"),
    ("AutoSkipKDiff3InfoDialogs", "Skip KDiff3 info dialogs"),
    ("AutoExit", "Auto exit"),
    (
        "CheckForApplicationUpdates",
        "Check for application updates",
    ),
    ("RanThroughVortex", "Ran through Vortex"),
    ("StartMaximized", "Start maximized"),
];

#[derive(Default)]
pub struct SettingsScreen {
    draft: Option<AppSettings>,
    message: Option<String>,
    error: Option<String>,
}

impl SettingsScreen {
    fn draft(&mut self, live: Option<&mut AppSettings>) -> &mut AppSettings {
        if self.draft.is_none() {
            self.draft = live.map(|live| live.clone());
        }
        self.draft.as_mut().expect("draft settings")
    }

    fn save(&mut self, live: &mut Option<AppSettings>) {
        self.error = None;
        self.message = None;
        let Some(draft) = self.draft.take() else {
            return;
        };

        match draft.save() {
            Ok(()) => {
                self.message = Some(tr("Settings", "Settings saved."));
                *live = Some(draft);
            }
            Err(error) => {
                self.error = Some(error.to_string());
                // Keep the draft so the edits are not lost.
                self.draft = Some(draft);
            }
        }
    }

    fn discard(&mut self) {
        self.draft = None;
        self.message = None;
        self.error = None;
    }

    pub fn show(&mut self, ui: &mut egui::Ui, live: &mut Option<AppSettings>) {
        ui.heading(tr("Shell", "Settings"));
        if live.is_none() {
            ui.colored_label(
                egui::Color32::LIGHT_RED,
                tr(
                    "Settings",
                    "The portable settings file could not be loaded.",
                ),
            );
            return;
        }

        let draft = self.draft(live.as_mut());
        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .max_height(430.0)
            .show(ui, |ui| {
                egui::Grid::new("settings_rows")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for (key, label) in TEXT_KEYS {
                            ui.label(tr("Settings", label));
                            let mut value = draft.get(key);
                            if ui
                                .add_sized([420.0, 22.0], egui::TextEdit::singleline(&mut value))
                                .changed()
                            {
                                draft.set(key, value);
                            }
                            ui.end_row();
                        }
                        for (key, label) in BOOL_KEYS {
                            ui.label(tr("Settings", label));
                            let mut value = draft.get_bool(key).unwrap_or(false);
                            if ui.checkbox(&mut value, "").changed() {
                                draft.set(key, value);
                            }
                            ui.end_row();
                        }
                        for (key, label) in NUMERIC_KEYS {
                            ui.label(tr("Settings", label));
                            let mut value = draft.get_typed::<i32>(key).unwrap_or(0);
                            if ui
                                .add(egui::DragValue::new(&mut value).range(0..=10000))
                                .changed()
                            {
                                draft.set(key, value);
                            }
                            ui.end_row();
                        }
                    });
            });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Settings", "Save settings")).clicked() {
                self.save(live);
            }
            if ui.button(tr("Settings", "Discard changes")).clicked() {
                self.discard();
            }
            if let Some(message) = &self.message {
                ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_GREEN));
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }
}
