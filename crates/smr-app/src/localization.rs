//! Localization: the `UiLanguage` setting selects the installed language
//! pack at startup and the Settings screen switches packs live, mirroring
//! the C# `OptionsForm.Localization` section (template export, pack import,
//! translated-CSV import).

use eframe::egui;
use smr_engine::app_settings::AppSettings;
use smr_engine::ui_text::{self, LanguageChoice, LanguagePack};

/// Every user-visible shell string as `(context, english, formatted)`.
/// Registered into the engine catalog at startup, exactly like the entries
/// the C# app declares in code, so language packs can translate them.
/// Contexts reuse `OptionsForm.Localization` where the English matches the
/// C# application verbatim.
pub const SHELL_STRINGS: &[(&str, &str, bool)] = &[
    // Shell: header, navigation, overview labels.
    ("Shell", "Witcher 3 · script merge toolkit", false),
    ("Startup", "The interface could not be started.", false),
    (
        "Startup",
        "No usable graphics renderer was found. The application needs OpenGL 2.0+ or DirectX 11. Update your graphics drivers, or on a GPU-less virtual machine place Mesa for Windows (opengl32.dll and its companion DLLs) next to the executable.\n\nDetails: {0}",
        true,
    ),
    ("Shell", "N A V I G A T I O N", false),
    ("Shell", "Aurum est potentia", false),
    ("Shell", "Overview", false),
    ("Shell", "Mods and load order", false),
    ("Shell", "Conflicts", false),
    ("Shell", "Merges", false),
    ("Shell", "Script blob merges", false),
    ("Shell", "WitcherScript compiler", false),
    ("Shell", "Tools and recovery", false),
    ("Shell", "Settings", false),
    ("Overview", "Project overview", false),
    ("Overview", "Witcher 3 game folder", false),
    ("Overview", "Game installation folder", false),
    ("Overview", "Mods folder", false),
    ("Overview", "Mods directory", false),
    ("Overview", "Merged output folder", false),
    ("Overview", "Merged mods output", false),
    // Mods and load order.
    ("Mods", "Paths come from the portable settings file.", false),
    ("Mods", "Game folder", false),
    ("Mods", "Mods folder", false),
    ("Mods", "Game settings folder", false),
    ("Mods", "Empty resolves the Witcher 3 folder in Documents", false),
    ("Mods", "Check scripts", false),
    ("Mods", "Check bundles", false),
    ("Mods", "Scan mods", false),
    ("Mods", "Reload load order", false),
    ("Mods", "The mods directory could not be created.", false),
    ("Mods", "Discovered mods: {0}", true),
    ("Mods", "Indexed files: {0}", true),
    ("Mods", "Conflicting files: {0}", true),
    ("Mods", "Script content scanned: {0}", true),
    ("Mods", "yes", false),
    ("Mods", "no", false),
    ("Mods", "Last phase: {0} ({1}%)", true),
    ("Mods", "Load order (mods.settings)", false),
    ("Mods", "No mods.settings found for the configured folders.", false),
    ("Mods", "external", false),
    ("Mods", "conventional", false),
    ("Mods", "Priority ", false),
    ("Mods", "Save mods.settings", false),
    ("Mods", "mods.settings saved.", false),
    // Conflicts.
    (
        "Conflicts",
        "Conflict analysis",
        false,
    ),
    (
        "Conflicts",
        "No scan results yet. Open \"Mods and load order\" and run a scan; this screen lists the conflicts the scan registered.",
        false,
    ),
    ("Conflicts", "{0} conflicting files out of {1} indexed files.", true),
    (
        "Conflicts",
        "Search by mod or file — wildcards like * are supported",
        false,
    ),
    ("Conflicts", "Mods", false),
    ("Conflicts", "Files", false),
    ("Conflicts", "Showing {0} conflicts.", true),
    ("Conflicts", "{0} matches for the query.", true),
    ("Conflicts", "Category: {0}", true),
    ("Conflicts", "Bundle: {0}", true),
    ("Conflicts", "Source mods:", false),
    ("Conflicts", "(none)", false),
    ("Conflicts", "Conflict kinds: {0}", true),
    ("Conflicts", "No conflict flags recorded.", false),
    ("Conflicts", "conflict", false),
    ("Conflicts", "precompiled priority", false),
    ("Conflicts", "blob/loose", false),
    ("Conflicts", "wrapper", false),
    ("Conflicts", "scoped member", false),
    // Blob merges.
    ("BlobMerges", "Script blob merges", false),
    (
        "BlobMerges",
        "No scan results yet. Open \"Mods and load order\" and run a scan; blob-merge readiness is evaluated over the scanned conflicts.",
        false,
    ),
    ("BlobMerges", "Prepare merge checks", false),
    ("BlobMerges", "Merge checks prepared.", false),
    (
        "BlobMerges",
        "No compiled-script conflicts were found, so there is nothing to merge on the blob side.",
        false,
    ),
    ("BlobMerges", "Merge plans evaluated: {0} (reused from cache: {1})", true),
    ("BlobMerges", "Conflict candidates: {0}, recovery candidates: {1}", true),
    ("BlobMerges", "Preparation took {0}s.", true),
    (
        "BlobMerges",
        "Readiness per precompiled-script conflict (single conflicts and connected groups are evaluated the same way the C# preflight does):",
        false,
    ),
    ("BlobMerges", "Merge available: {0}", true),
    ("BlobMerges", "Blocking enum: {0}", true),
    ("BlobMerges", "Merge inputs: {0}", true),
    ("BlobMerges", "Blob inputs: {0}", true),
    ("BlobMerges", "Source mods:", false),
    ("BlobMerges", "Create merge", false),
    ("BlobMerges", "Prepare the merge checks before creating a merge.", false),
    ("BlobMerges", "The conflict has no conventional compiled sources to merge.", false),
    (
        "BlobMerges",
        "The merge cannot be prepared. Refresh conflicts and try again.",
        false,
    ),
    ("BlobMerges", "Merge {0} applied ({1} inputs, {2} outputs).", true),
    ("BlobMerges", "The merge was canceled.", false),
    // Compiler.
    ("Compiler", "WitcherScript compiler", false),
    (
        "Compiler",
        "Compile a project scripts folder into a native .rsblob file, or run the same pipeline without writing output.",
        false,
    ),
    ("Compiler", "Compilation inputs", false),
    ("Compiler", "Project scripts directory", false),
    ("Compiler", "Path to the mod's uncooked scripts directory", false),
    ("Compiler", "Vanilla scripts directory", false),
    ("Compiler", "Path to the game's vanilla scripts directory", false),
    ("Compiler", "RTTI file (optional)", false),
    ("Compiler", "Output .rsblob", false),
    ("Compiler", "Required for Compile; not used by Check only", false),
    (
        "Compiler",
        "Additional references (one path per line; folders, .ws files or .rsblob files):",
        false,
    ),
    ("Compiler", "Optional dependency paths", false),
    ("Compiler", "Allow replacing an existing output file", false),
    ("Compiler", "Compile to .rsblob", false),
    ("Compiler", "Check only", false),
    ("Compiler", "Cancel", false),
    (
        "Compiler",
        "Compiler running in the background. The window remains responsive.",
        false,
    ),
    ("Compiler", "Last run", false),
    ("Compiler", "Cancelled", false),
    ("Compiler", "Output write failed", false),
    ("Compiler", "Check passed", false),
    ("Compiler", "Compilation succeeded", false),
    ("Compiler", "Compilation failed", false),
    ("Compiler", "Elapsed: {0}s", true),
    ("Compiler", "Generated blob size: {0} bytes", true),
    ("Compiler", "Output: {0}", true),
    ("Compiler", "{0} error(s), {1} warning(s)", true),
    ("Compiler", "No diagnostics.", false),
    ("Compiler", "Reference path does not exist: {0}", true),
    ("Compiler", "RTTI file does not exist: {0}", true),
    ("Compiler", "Specify an output .rsblob path before compiling.", false),
    ("Compiler", "Output path is a directory: {0}", true),
    ("Compiler", "Output already exists: {0}. Enable overwrite to replace it.", true),
    ("Compiler", "Checking project scripts…", false),
    ("Compiler", "Compiling project scripts…", false),
    ("Compiler", "Project scripts", false),
    ("Compiler", "Vanilla scripts", false),
    (
        "Compiler",
        "Leave empty to use the embedded native RTTI data",
        false,
    ),
    // Tools.
    ("Tools", "Tools and recovery", false),
    (
        "Tools",
        "The game launcher, KDiff3 path and W3Bundle/wcc_lite state are managed here.",
        false,
    ),
    ("Tools", "Game launch", false),
    ("Tools", "bin/x64/witcher3.exe inside the game folder", false),
    ("Tools", "Launch game", false),
    ("Tools", "Select the game executable first (bin/x64/witcher3.exe).", false),
    ("Tools", "The game launch request was dispatched.", false),
    ("Tools", "The settings file is unavailable.", false),
    ("Tools", "Merge and bundle tools", false),
    ("Tools", "KDiff3: {0}", true),
    ("Tools", "WccLite: {0}", true),
    ("Tools", "built-in merge engine", false),
    ("Tools", "Validate wcc_lite", false),
    ("Tools", "wcc_lite validated. Bundled tool: {0}. KDiff3 path: {1}.", true),
    // Shortcuts.
    ("Shortcuts", "Keyboard shortcuts", false),
    ("Shortcuts", "Reset to defaults", false),
    ("Shortcuts", "Press a key… (Esc cancels)", false),
    ("Shortcuts", "valid", false),
    ("Shortcuts", "unassigned", false),
    ("Shortcuts", "invalid", false),
    ("Shortcuts", "Save shortcuts", false),
    ("Shortcuts", "Shortcuts saved.", false),
    ("Shortcuts", "Defaults restored (not saved yet).", false),
    // Settings. The settings labels use the same English text the screen shows.
    ("Settings", "The portable settings file could not be loaded.", false),
    ("Settings", "Save settings", false),
    ("Settings", "Discard changes", false),
    ("Settings", "Settings saved.", false),
    ("Settings", "Witcher 3 game folder", false),
    ("Settings", "Mod.io folder", false),
    ("Settings", "Game settings folder", false),
    ("Settings", "Mods folder", false),
    ("Settings", "Ignored mod names (comma separated)", false),
    ("Settings", "Merged mod name", false),
    ("Settings", "KDiff3 executable", false),
    (
        "Settings",
        "Leave empty to use the built-in merge engine.",
        false,
    ),
    ("Settings", "WccLite executable", false),
    ("Settings", "UI language", false),
    ("Settings", "Theme (0 system, 1 light, 2 dark)", false),
    ("Settings", "Conflict list font size", false),
    ("Settings", "Start width (0 = default)", false),
    ("Settings", "Start height (0 = default)", false),
    ("Settings", "Use the accent color", false),
    ("Settings", "Collapse identical conflicts", false),
    ("Settings", "Collapse custom load order", false),
    ("Settings", "Collapse not mergeable conflicts", false),
    ("Settings", "Review each merge", false),
    ("Settings", "Report after merge", false),
    ("Settings", "Report after pack", false),
    ("Settings", "Auto create script merges", false),
    ("Settings", "Auto delete old merges", false),
    ("Settings", "Auto overwrite old merges", false),
    ("Settings", "Auto skip KDiff3 info dialogs", false),
    ("Settings", "Auto exit", false),
    ("Settings", "Check for application updates", false),
    ("Settings", "Ran through Vortex", false),
    ("Settings", "Start maximized", false),
    ("Conflicts", "yes", false),
    ("Conflicts", "no", false),
    // The language section reuses the C# `OptionsForm.Localization` strings
    // that are already in the catalog; these two interpolated messages are new.
    ("OptionsForm.Localization", "Code", false),
    ("OptionsForm.Localization", "Name", false),
    ("OptionsForm.Localization", "Install", false),
    ("OptionsForm.Localization", "{0} (unavailable)", true),
    ("OptionsForm.Localization", "Replace the installed {0} language pack?", true),
];

/// The packs that ship with the application, embedded at compile time.
const BUNDLED_PACKS: &[(&str, &str)] = &[
    ("pl", include_str!("../assets/packs/pl.json")),
    ("uk", include_str!("../assets/packs/uk.json")),
];

/// Write the bundled packs into the `Languages` directory next to the
/// executable so the language list offers them out of the box instead of
/// only English. Bundled packs are rewritten on every start: they belong to
/// the application and must track the translations shipped with it — a pack
/// left over from an older build would otherwise keep strings untranslated.
/// Custom packs use their own language codes and are never touched.
pub fn install_bundled_packs() {
    let directory = ui_text::language_directory();
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    for (code, json) in BUNDLED_PACKS {
        let target = directory.join(format!("{code}.json"));
        let _ = std::fs::write(&target, json);
    }
}

/// Explain a failed startup in a native dialog. Runs before any UI exists,
/// so the message goes through the catalog like every other string.
pub fn show_startup_error(details: &str) {
    let message = trf(
        "Startup",
        "No usable graphics renderer was found. The application needs OpenGL 2.0+ or DirectX 11. Update your graphics drivers, or on a GPU-less virtual machine place Mesa for Windows (opengl32.dll and its companion DLLs) next to the executable.\n\nDetails: {0}",
        &[details.to_owned()],
    );
    rfd::MessageDialog::new()
        .set_title(tr("Startup", "The interface could not be started."))
        .set_description(&message)
        .set_buttons(rfd::MessageButtons::Ok)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

/// A native Yes/No question, the port's `MessageBox` with Yes/No buttons.
/// The buttons carry the pack's own Yes/No labels when available.
pub fn confirm_dialog(message: String, title: String) -> bool {
    rfd::MessageDialog::new()
        .set_title(&title)
        .set_description(&message)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

/// Register the shell strings into the engine catalog. Call once at startup,
/// before the first `ui_text::catalog()` use.
pub fn register() {
    ui_text::extend_catalog(
        SHELL_STRINGS
            .iter()
            .map(|(context, english, formatted)| {
                ((*context).to_owned(), (*english).to_owned(), *formatted)
            })
            .collect(),
    );
}

/// `UiText.T`: translate through the active language pack.
pub fn tr(context: &str, english: &str) -> String {
    ui_text::t(context, english)
}

/// `UiText.Format`: translate a `{0}`-style format string.
pub fn trf(context: &str, english: &str, values: &[String]) -> String {
    ui_text::format_text(context, english, values)
}

pub struct LocalizationState {
    pub choices: Vec<LanguageChoice>,
    pub active_code: String,
    pub error: Option<String>,
    message: Option<String>,
    /// CSV import pending its language code/name (the C#
    /// `LanguagePackDetailsForm` step).
    csv_import: Option<CsvImport>,
    /// Pack staged while the replace confirmation is pending.
    confirm_replace: Option<LanguagePack>,
}

struct CsvImport {
    path: String,
    code: String,
    name: String,
}

impl Default for LocalizationState {
    fn default() -> Self {
        Self {
            choices: ui_text::available_languages(),
            active_code: ui_text::language_code(),
            error: None,
            message: None,
            csv_import: None,
            confirm_replace: None,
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

    fn reload_choices(&mut self) {
        self.choices = ui_text::available_languages();
    }

    /// `InstallLanguagePack`: install, replace after confirmation, then
    /// apply immediately.
    fn install_pack(&mut self, pack: LanguagePack, settings: &mut Option<AppSettings>) {
        let target = ui_text::language_directory().join(format!("{}.json", pack.code));
        if target.is_file() {
            self.confirm_replace = Some(pack);
            return;
        }
        self.finish_install(pack, settings);
    }

    fn finish_install(&mut self, pack: LanguagePack, settings: &mut Option<AppSettings>) {
        match ui_text::install(pack, true) {
            Ok(installed) => {
                self.message = Some(tr(
                    "OptionsForm.Localization",
                    "Language pack imported. Choose Apply or OK to use it immediately.",
                ));
                self.reload_choices();
                self.select(&installed.code, settings);
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, settings: &mut Option<AppSettings>) {
        ui.heading(tr("OptionsForm.Localization", "Language"));
        ui.label(tr("OptionsForm.Localization", "Interface language"));

        // The combo box lists English plus every installed pack; a configured
        // code with no pack shows as "{code} (unavailable)", like the C#
        // `SelectLanguage`.
        let unavailable = self
            .choices
            .iter()
            .all(|choice| !choice.code.eq_ignore_ascii_case(&self.active_code))
            && !self.active_code.is_empty()
            && !self.active_code.eq_ignore_ascii_case("en");
        let selected_text = if unavailable {
            trf(
                "OptionsForm.Localization",
                "{0} (unavailable)",
                std::slice::from_ref(&self.active_code),
            )
        } else {
            self.choices
                .iter()
                .find(|choice| choice.code.eq_ignore_ascii_case(&self.active_code))
                .map(|choice| choice.name.clone())
                .unwrap_or_else(|| "English".to_owned())
        };

        egui::ComboBox::from_id_salt("language_choice")
            .width(240.0)
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                let choices = self.choices.clone();
                for choice in choices {
                    let selected = self.active_code.eq_ignore_ascii_case(&choice.code);
                    if ui.selectable_label(selected, &choice.name).clicked() {
                        self.select(&choice.code, settings);
                    }
                }
            });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .button(tr(
                    "OptionsForm.Localization",
                    "Export translation template…",
                ))
                .clicked()
            {
                self.export_template();
            }
            if ui
                .button(tr("OptionsForm.Localization", "Import language pack…"))
                .clicked()
            {
                self.import_pack(settings);
            }
            if ui
                .button(tr("OptionsForm.Localization", "Import translated CSV…"))
                .clicked()
            {
                self.import_csv();
            }
        });

        let mut replace_confirmed = false;
        if let Some(staged) = &self.confirm_replace {
            ui.add_space(4.0);
            let name = staged.name.clone();
            ui.horizontal(|ui| {
                ui.label(trf(
                    "OptionsForm.Localization",
                    "Replace the installed {0} language pack?",
                    std::slice::from_ref(&name),
                ));
                if ui.button(tr("Conflicts", "yes")).clicked() {
                    replace_confirmed = true;
                }
                if ui.button(tr("Conflicts", "no")).clicked() {
                    self.confirm_replace = None;
                }
            });
        }
        if replace_confirmed {
            let staged = self.confirm_replace.take().expect("staged pack");
            self.finish_install(staged, settings);
        }

        let mut install_csv = false;
        if self.csv_import.is_some() {
            ui.add_space(4.0);
            // Edit through temporaries: the mutable `self` borrow must not
            // span the UI closures.
            let mut code = self
                .csv_import
                .as_ref()
                .map(|import| import.code.clone())
                .unwrap_or_default();
            let mut name = self
                .csv_import
                .as_ref()
                .map(|import| import.name.clone())
                .unwrap_or_default();
            ui.group(|ui| {
                ui.label(tr("OptionsForm.Localization", "Import translated CSV"));
                egui::Grid::new("csv_import_fields")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(tr("OptionsForm.Localization", "Code"));
                        ui.text_edit_singleline(&mut code);
                        ui.end_row();
                        ui.label(tr("OptionsForm.Localization", "Name"));
                        ui.text_edit_singleline(&mut name);
                        ui.end_row();
                    });
                ui.horizontal(|ui| {
                    install_csv = ui
                        .button(tr("OptionsForm.Localization", "Install"))
                        .clicked();
                    if ui.button(tr("Compiler", "Cancel")).clicked() {
                        self.csv_import = None;
                    }
                });
            });
            if let Some(import) = self.csv_import.as_mut() {
                import.code = code;
                import.name = name;
            }
        }
        if install_csv {
            let import = self.csv_import.take().expect("csv import");
            match ui_text::inspect_csv(
                std::path::Path::new(&import.path),
                &import.code,
                &import.name,
            ) {
                Ok(pack) => self.install_pack(pack, settings),
                Err(error) => self.error = Some(error),
            }
        }

        ui.add_space(2.0);
        if let Some(message) = &self.message {
            ui.label(egui::RichText::new(message).weak());
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    /// `ExportLanguageTemplate`: the file extension selects the CSV or the
    /// JSON template.
    fn export_template(&mut self) {
        self.error = None;
        self.message = None;
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr(
                "OptionsForm.Localization",
                "Export translation template",
            ))
            .add_filter("Translation template", &["csv", "json"])
            .set_file_name("SMR-language-template.csv")
            .save_file()
        else {
            return;
        };

        let csv = !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
        let result = if csv {
            ui_text::export_csv_template(&path)
        } else {
            ui_text::export_template(&path)
        };
        match result {
            Ok(()) => {
                self.message = Some(if csv {
                    tr(
                        "OptionsForm.Localization",
                        "CSV template exported. Edit only the translation column, save as UTF-8 CSV, then choose Import translated CSV. Blank translations use English.",
                    )
                } else {
                    tr(
                        "OptionsForm.Localization",
                        "Template exported. Edit languageCode, languageName and the translation fields, then import the completed JSON file. Blank translations use English.",
                    )
                });
            }
            Err(error) => {
                self.error = Some(format!(
                    "{}: {}",
                    tr("OptionsForm.Localization", "Could not export template"),
                    error
                ));
            }
        }
    }

    /// `ImportLanguagePack`: inspect the JSON pack, then install.
    fn import_pack(&mut self, settings: &mut Option<AppSettings>) {
        self.error = None;
        self.message = None;
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr("OptionsForm.Localization", "Import language pack"))
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        match ui_text::inspect(&path) {
            Ok(pack) => self.install_pack(pack, settings),
            Err(error) => self.error = Some(error),
        }
    }

    /// `ImportTranslatedCsv`: pick the CSV, then collect code/name.
    fn import_csv(&mut self) {
        self.error = None;
        self.message = None;
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr("OptionsForm.Localization", "Import translated CSV"))
            .add_filter("CSV", &["csv"])
            .pick_file()
        else {
            return;
        };
        self.csv_import = Some(CsvImport {
            path: path.to_string_lossy().into_owned(),
            code: String::new(),
            name: String::new(),
        });
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The engine language state (`UiText` active pack and directory
    /// override) is global, so the tests that touch it must not interleave.
    pub(crate) static LANGUAGE_STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Dump the shell string table for the pack-generation tooling:
    /// `cargo test -p smr-app dump_shell_strings -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn dump_shell_strings() {
        let mut json = String::from("[\n");
        for (context, english, formatted) in SHELL_STRINGS {
            let escaped = english.replace('\\', "\\\\").replace('"', "\\\"");
            json.push_str(&format!("\t[\"{context}\", \"{escaped}\", {formatted}],\n"));
        }
        json.push_str("]\n");
        std::fs::write("/tmp/shell_strings.json", json).expect("write dump");
    }

    /// End-to-end: install each bundled pack, activate it and check
    /// translations and a formatted message come out in that language.
    #[test]
    fn bundled_packs_translate_the_shell() {
        let _guard = LANGUAGE_STATE_LOCK.lock().unwrap();
        for (code, overview, scan_mods, showing, shortcut, category, phase, warning) in [
            (
                "pl",
                "Przegląd",
                "Skanuj mody",
                "Wyświetlanie konfliktów: 12.",
                "Odśwież konflikty",
                "Skrypty",
                "Odczytywanie indeksów bundlów",
                "Ostrzeżenie",
            ),
            (
                "uk",
                "Огляд",
                "Сканувати моди",
                "Показано конфліктів: 12.",
                "Оновити конфлікти",
                "Скрипти",
                "Читання індексів бандлів",
                "Попередження",
            ),
        ] {
            let directory =
                std::env::temp_dir().join(format!("smr-lang-test-{code}-{}", std::process::id()));
            std::fs::create_dir_all(&directory).expect("temp languages dir");
            let pack_source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("assets/packs/{code}.json"));
            std::fs::copy(&pack_source, directory.join(format!("{code}.json"))).expect("copy pack");

            register();
            ui_text::override_language_directory(Some(directory.clone()));
            let pack = ui_text::prepare_language(code)
                .unwrap_or_else(|error| panic!("{code} pack valid: {error}"));
            ui_text::set_language(pack);

            assert_eq!(ui_text::language_code(), code);
            assert_eq!(ui_text::t("Shell", "Overview"), overview);
            assert_eq!(ui_text::t("Mods", "Scan mods"), scan_mods);
            assert_eq!(
                ui_text::format_text("Conflicts", "Showing {0} conflicts.", &["12".to_owned()],),
                showing
            );
            // Engine-side strings that render in the shell: shortcut
            // captions, conflict categories, scan phases and tool messages.
            assert_eq!(
                ui_text::t("KeyboardShortcuts", "Refresh conflicts"),
                shortcut
            );
            assert_eq!(ui_text::t("Categories", "Scripts"), category);
            assert_eq!(ui_text::t("ModFileIndex", "Reading bundle indexes"), phase);
            assert_eq!(ui_text::t("KDiff3", "Warning"), warning);

            ui_text::set_language(ui_text::LanguagePack::english());
            ui_text::override_language_directory(None);
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}
