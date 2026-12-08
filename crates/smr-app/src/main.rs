mod blob_merges_screen;
mod compiler_screen;
mod conflicts_screen;
mod localization;
mod mods_screen;
mod scan_state;
mod settings_screen;
mod shortcuts_screen;
mod tools_screen;

use blob_merges_screen::BlobMergesScreen;
use compiler_screen::CompilerScreen;
use conflicts_screen::ConflictsScreen;
use eframe::egui;
use localization::LocalizationState;
use mods_screen::ModsScreen;
use scan_state::ScanState;
use settings_screen::SettingsScreen;
use shortcuts_screen::ShortcutsScreen;
use smr_engine::app_settings::AppSettings;
use smr_engine::PRODUCT_NAME;
use tools_screen::ToolsScreen;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([960.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        PRODUCT_NAME,
        options,
        Box::new(|_creation_context| Ok(Box::new(SmrApp::default()))),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Mods,
    Conflicts,
    BlobMerges,
    Compiler,
    Tools,
    Settings,
}

impl Page {
    const ALL: [(Self, &'static str); 7] = [
        (Self::Overview, "Overview"),
        (Self::Mods, "Mods and load order"),
        (Self::Conflicts, "Conflicts"),
        (Self::BlobMerges, "Script blob merges"),
        (Self::Compiler, "WitcherScript compiler"),
        (Self::Tools, "Tools and recovery"),
        (Self::Settings, "Settings"),
    ];
}

struct SmrApp {
    page: Page,
    game_path: String,
    mods_path: String,
    output_path: String,
    compiler: CompilerScreen,
    mods: ModsScreen,
    conflicts: ConflictsScreen,
    blob_merges: BlobMergesScreen,
    tools: ToolsScreen,
    settings_screen: SettingsScreen,
    shortcuts: ShortcutsScreen,
    localization: LocalizationState,
    settings: Option<AppSettings>,
    scan: ScanState,
}

impl Default for SmrApp {
    fn default() -> Self {
        let settings = AppSettings::new(
            &std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
        .ok();

        let mut app = Self {
            page: Page::Overview,
            game_path: String::new(),
            mods_path: String::new(),
            output_path: String::new(),
            compiler: CompilerScreen::default(),
            mods: ModsScreen::default(),
            conflicts: ConflictsScreen::default(),
            blob_merges: BlobMergesScreen::default(),
            tools: ToolsScreen::default(),
            settings_screen: SettingsScreen::default(),
            shortcuts: ShortcutsScreen::default(),
            localization: LocalizationState::default(),
            settings,
            scan: ScanState::default(),
        };
        // `UiLanguage` selects the installed pack at startup, with the
        // built-in English as the fallback, and the shortcut editor loads the
        // stored bindings.
        app.localization.apply_setting(app.settings.as_ref());
        app.shortcuts.reload(app.settings.as_ref());
        app
    }
}

impl eframe::App for SmrApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        // `ColorTheme`: 0 system (kept dark until an OS probe is ported),
        // 1 light, 2 dark — like the C# ThemeManager switch.
        let theme = self
            .settings
            .as_ref()
            .map(|settings| settings.get_typed::<i32>("ColorTheme").unwrap_or(0))
            .unwrap_or(0);
        context.set_visuals(match theme {
            1 => egui::Visuals::light(),
            _ => egui::Visuals::dark(),
        });
        self.render_navigation(context);
        egui::TopBottomPanel::top("header")
            .exact_height(54.0)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(PRODUCT_NAME);
                });
            });

        egui::CentralPanel::default().show(context, |ui| match self.page {
            Page::Overview => self.show_overview(ui),
            Page::Mods => self.mods.show(ui, &mut self.scan, self.settings.as_ref()),
            Page::Conflicts => self.conflicts.show(ui, &self.scan),
            Page::BlobMerges => self
                .blob_merges
                .show(ui, &mut self.scan, self.settings.as_ref()),
            Page::Compiler => self.compiler.show(ui, context),
            Page::Tools => self.tools.show(ui, self.settings.as_ref()),
            Page::Settings => {
                self.localization.apply_setting(self.settings.as_ref());
                self.settings_screen.show(ui, &mut self.settings);
                ui.add_space(14.0);
                self.shortcuts.show(ui, &mut self.settings);
                ui.add_space(14.0);
                self.localization.show(ui, &mut self.settings);
            }
        });
    }
}

impl SmrApp {
    fn render_navigation(&mut self, context: &egui::Context) {
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(224.0)
            .show(context, |ui| {
                ui.add_space(12.0);
                ui.label(egui::RichText::new("WORKSPACE").small().weak().strong());
                ui.add_space(8.0);
                for (page, title) in Page::ALL {
                    let selected = self.page == page;
                    if ui.selectable_label(selected, title).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(20.0);
                ui.separator();
                ui.add_space(8.0);
            });
    }

    fn show_overview(&mut self, ui: &mut egui::Ui) {
        ui.heading("Project overview");
        ui.add_space(16.0);

        egui::Grid::new("overview_paths")
            .num_columns(2)
            .spacing([12.0, 10.0])
            .show(ui, |ui| {
                ui.label("Witcher 3 game folder");
                ui.add_sized(
                    [440.0, 28.0],
                    egui::TextEdit::singleline(&mut self.game_path)
                        .hint_text("Game installation folder"),
                );
                ui.end_row();
                ui.label("Mods folder");
                ui.add_sized(
                    [440.0, 28.0],
                    egui::TextEdit::singleline(&mut self.mods_path).hint_text("Mods directory"),
                );
                ui.end_row();
                ui.label("Merged output folder");
                ui.add_sized(
                    [440.0, 28.0],
                    egui::TextEdit::singleline(&mut self.output_path)
                        .hint_text("Merged mods output"),
                );
                ui.end_row();
            });

        ui.add_space(18.0);
    }
}
