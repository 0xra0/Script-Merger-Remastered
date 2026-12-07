//! Localization activation: the `UiLanguage` setting selects the installed
//! language pack at startup and the Settings screen switches packs live.

use eframe::egui;
use smr_engine::app_settings::AppSettings;
use smr_engine::ui_text::{self, LanguageChoice};

pub struct LocalizationState {
    pub choices: Vec<LanguageChoice>,
    pub active_code: String,
    pub error: Option<String>,
}

impl Default for LocalizationState {
    fn default() -> Self {
        Self {
            choices: ui_text::available_languages(),
            active_code: ui_text::language_code(),
            error: None,
        }
    }
}

impl LocalizationState {
    /// `UiText.PrepareLanguage` plus `SetLanguage` from the `UiLanguage`
    /// setting; an empty code or `en` keeps the built-in English.
    pub fn apply_setting(&mut self, settings: Option<&AppSettings>) {
        let Some(code) = settings.map(|settings| settings.get("UiLanguage")) else {
            return;
        };
        if code.eq_ignore_ascii_case(&self.active_code) {
            return;
        }

        match ui_text::prepare_language(&code) {
            Ok(pack) => {
                ui_text::set_language(pack);
                self.active_code = ui_text::language_code();
                self.error = None;
            }
            Err(error) => {
                // Keep English active, like the C# fallback when the pack is
                // missing or damaged.
                ui_text::set_language(ui_text::LanguagePack::english());
                self.active_code = ui_text::language_code();
                self.error = Some(error);
            }
        }
    }

    /// Switch to an installed pack and persist the choice in `UiLanguage`.
    pub fn select(&mut self, code: &str, settings: &mut Option<AppSettings>) {
        match ui_text::prepare_language(code) {
            Ok(pack) => {
                ui_text::set_language(pack);
                self.active_code = ui_text::language_code();
                self.error = None;
                if let Some(settings) = settings {
                    settings.set("UiLanguage", code);
                    if let Err(error) = settings.save() {
                        self.error = Some(error.to_string());
                    }
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, settings: &mut Option<AppSettings>) {
        ui.label("Language");
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.active_code.eq_ignore_ascii_case("en"), "English")
                .clicked()
            {
                self.select("en", settings);
            }
            for choice in self.choices.clone() {
                let active = self.active_code.eq_ignore_ascii_case(&choice.code);
                if ui.selectable_label(active, &choice.name).clicked() {
                    self.select(&choice.code, settings);
                }
            }
        });
        ui.label(
            egui::RichText::new(format!(
                "Active language: {} — conflict reports, tooltips and warnings \
                 re-render through the catalog on the next display.",
                self.active_code
            ))
            .weak(),
        );
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }
}
