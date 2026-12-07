//! Tools screen: the game launcher, the KDiff3 path and the W3Bundle/
//! wcc_lite tool state, all through the ported engine modules.

use eframe::egui;
use smr_engine::app_settings::AppSettings;
use smr_engine::game_tools;
use smr_engine::wcc_lite;

pub struct ToolsScreen {
    game_executable: String,
    launch_message: Option<String>,
    launch_error: Option<String>,
    wcc_message: Option<String>,
    wcc_error: Option<String>,
}

impl Default for ToolsScreen {
    fn default() -> Self {
        Self {
            game_executable: String::new(),
            launch_message: None,
            launch_error: None,
            wcc_message: None,
            wcc_error: None,
        }
    }
}

impl ToolsScreen {
    fn launch_game(&mut self, settings: Option<&AppSettings>) {
        self.launch_error = None;
        self.launch_message = None;

        if self.game_executable.trim().is_empty() {
            self.launch_error =
                Some("Select the game executable first (bin/x64/witcher3.exe).".to_owned());
            return;
        }

        match game_tools::launch_game(self.game_executable.trim()) {
            Ok(()) => {
                self.launch_message = Some("The game launch request was dispatched.".to_owned());
                let _ = settings;
            }
            Err(error) => self.launch_error = Some(error),
        }
    }

    fn check_wcc_lite(&mut self, settings: Option<&AppSettings>) {
        self.wcc_error = None;
        self.wcc_message = None;
        let Some(settings) = settings else {
            self.wcc_error = Some("The settings file is unavailable.".to_owned());
            return;
        };

        let configured = settings.get(game_tools::K_DIFF3_PATH_KEY);
        let application_directory = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.parent()
                    .map(|parent| parent.to_string_lossy().into_owned())
            })
            .unwrap_or_default();

        // The bundled W3Bundle.exe resolution mirrors the C# tool discovery.
        let bundled = wcc_lite::find_bundled_executable(&application_directory);
        let configured_wcc = settings.get(wcc_lite::W_CC_LITE_PATH_KEY);

        match wcc_lite::try_validate_installation(
            if configured_wcc.trim().is_empty() {
                &bundled
            } else {
                &configured_wcc
            },
            &application_directory,
        ) {
            Ok(()) => {
                self.wcc_message = Some(format!(
                    "wcc_lite validated. Bundled tool: {bundled}. KDiff3 path: {configured}."
                ));
            }
            Err(error) => self.wcc_error = Some(error),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, settings: Option<&AppSettings>) {
        ui.heading("Tools and recovery");
        ui.label(
            "The game launcher, KDiff3 path and W3Bundle/wcc_lite state run on \
             the ported engine tool modules.",
        );
        ui.add_space(10.0);

        ui.group(|ui| {
            ui.label("Game launch");
            ui.add_sized(
                [440.0, 24.0],
                egui::TextEdit::singleline(&mut self.game_executable)
                    .hint_text("bin/x64/witcher3.exe inside the game folder"),
            );
            ui.horizontal(|ui| {
                if ui.button("Launch game").clicked() {
                    self.launch_game(settings);
                }
                if let Some(message) = &self.launch_message {
                    ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_GREEN));
                }
            });
            if let Some(error) = &self.launch_error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
        });

        ui.add_space(10.0);
        ui.group(|ui| {
            ui.label("Merge and bundle tools");
            if let Some(settings) = settings {
                ui.label(format!(
                    "KDiff3: {}",
                    settings.get(game_tools::K_DIFF3_PATH_KEY)
                ));
                ui.label(format!(
                    "WccLite: {}",
                    settings.get(wcc_lite::W_CC_LITE_PATH_KEY)
                ));
            }
            ui.horizontal(|ui| {
                if ui.button("Validate wcc_lite").clicked() {
                    self.check_wcc_lite(settings);
                }
                if let Some(message) = &self.wcc_message {
                    ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_GREEN));
                }
            });
            if let Some(error) = &self.wcc_error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
        });
    }
}
