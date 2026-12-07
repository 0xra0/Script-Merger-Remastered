mod compiler_screen;
mod conflicts_screen;
mod mods_screen;
mod scan_state;
mod settings_screen;
mod tools_screen;

use compiler_screen::CompilerScreen;
use conflicts_screen::ConflictsScreen;
use eframe::egui;
use mods_screen::ModsScreen;
use scan_state::ScanState;
use settings_screen::SettingsScreen;
use smr_engine::app_settings::AppSettings;
use smr_engine::{PortingArea, PortingState, PORTING_PROGRESS, PRODUCT_NAME};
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
    show_port_details: bool,
    compiler: CompilerScreen,
    mods: ModsScreen,
    conflicts: ConflictsScreen,
    tools: ToolsScreen,
    settings_screen: SettingsScreen,
    settings: Option<AppSettings>,
    scan: ScanState,
}

impl Default for SmrApp {
    fn default() -> Self {
        Self {
            page: Page::Overview,
            game_path: String::new(),
            mods_path: String::new(),
            output_path: String::new(),
            show_port_details: true,
            compiler: CompilerScreen::default(),
            mods: ModsScreen::default(),
            conflicts: ConflictsScreen::default(),
            tools: ToolsScreen::default(),
            settings_screen: SettingsScreen::default(),
            settings: AppSettings::new(
                &std::env::current_exe()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )
            .ok(),
            scan: ScanState::default(),
        }
    }
}

impl eframe::App for SmrApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        context.set_visuals(egui::Visuals::dark());
        self.render_navigation(context);
        egui::TopBottomPanel::top("header")
            .exact_height(54.0)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(PRODUCT_NAME);
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("Rust / egui port").weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("PORT IN PROGRESS")
                                .color(egui::Color32::YELLOW)
                                .strong(),
                        );
                    });
                });
            });

        egui::CentralPanel::default().show(context, |ui| match self.page {
            Page::Overview => self.show_overview(ui),
            Page::Mods => self.mods.show(ui, &mut self.scan, self.settings.as_ref()),
            Page::Conflicts => self.conflicts.show(ui, &self.scan),
            Page::BlobMerges => self.show_not_yet_ported(ui, "Script blob merges", "Round-trip-safe method-body comparison is available in the Rust engine. Blob inventory/preflight, full conflict planning, selection, merge validation and transactional merge execution are still being ported."),
            Page::Compiler => self.compiler.show(ui, context),
            Page::Tools => self.tools.show(ui, self.settings.as_ref()),
            Page::Settings => self.settings_screen.show(ui, &mut self.settings),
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
                ui.label(egui::RichText::new("PORT STATUS").small().weak().strong());
                let ported = PORTING_PROGRESS
                    .iter()
                    .filter(|item| {
                        matches!(
                            item.state,
                            PortingState::PortedWithUnitTests
                                | PortingState::PortedNeedsDifferentialTests
                        )
                    })
                    .count();
                ui.label(format!(
                    "{ported} of {} foundations",
                    PORTING_PROGRESS.len()
                ));
                ui.add(
                    egui::ProgressBar::new(ported as f32 / PORTING_PROGRESS.len() as f32)
                        .show_percentage(),
                );
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.label(
                        egui::RichText::new("C# source retained as parity reference")
                            .small()
                            .weak(),
                    );
                });
            });
    }

    fn show_overview(&mut self, ui: &mut egui::Ui) {
        ui.heading("Project overview");
        ui.label("Native Rust application shell with egui. The original C# implementation remains the behavioral reference while the engine is ported.");
        ui.add_space(16.0);

        egui::Grid::new("overview_paths")
            .num_columns(2)
            .spacing([12.0, 10.0])
            .show(ui, |ui| {
                ui.label("Witcher 3 game folder");
                ui.add_sized(
                    [440.0, 28.0],
                    egui::TextEdit::singleline(&mut self.game_path).hint_text(
                        "Select the game installation folder after path dialogs are ported",
                    ),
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
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.heading("Current port milestone");
                ui.label(egui::RichText::new("Batch 019").color(egui::Color32::LIGHT_GREEN));
            });
            ui.label("Compiler backend: parsing, semantic validation, VM code generation, .rsblob assembly, CLI execution and the native egui compile/check workflow are connected. All compiler behavior still requires differential validation against the original C# implementation.");
            ui.label("Decompiler and conservative blob recovery are represented in Rust. The engine now has round-trip-verified method-body comparison service, persistent SHA-256/GZip artifacts, compiler-reference discovery and comparison-file contracts. Remaining major areas: mod scanning, load-order management, XML conflict analysis, complete merge planning and execution, transactional blob workflows, external tools and operational UI screens.");
        });

        ui.add_space(12.0);
        ui.checkbox(&mut self.show_port_details, "Show subsystem port status");
        if self.show_port_details {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for item in PORTING_PROGRESS {
                        ui.horizontal(|ui| {
                            ui.label(area_name(item.area));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(state_name(item.state));
                                },
                            );
                        });
                        ui.label(egui::RichText::new(item.summary).small().weak());
                        ui.add_space(5.0);
                    }
                });
        }
    }

    fn show_not_yet_ported(&self, ui: &mut egui::Ui, title: &str, description: &str) {
        ui.heading(title);
        ui.add_space(8.0);
        ui.label(description);
        ui.add_space(14.0);
        ui.group(|ui| {
            ui.label(egui::RichText::new("This screen is intentionally read-only until its Rust workflow has parity tests.").strong());
            ui.label("No placeholder action will modify game files or report a false success. The screen will be connected only after its Rust engine workflow has parity tests.");
        });
    }

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings");
        ui.label("Settings persistence and migration from the original portable XML settings file are scheduled for the application-integration batch.");
        ui.add_space(12.0);
        ui.label("The fields below are session-only until persistence is implemented.");
    }
}

fn area_name(area: PortingArea) -> &'static str {
    match area {
        PortingArea::SharedUtilities => "Shared utilities",
        PortingArea::BlobFormat => "rsblob format",
        PortingArea::Bytecode => "Bytecode",
        PortingArea::CompilerFrontend => "Compiler frontend",
        PortingArea::CompilerSemantics => "Compiler semantics",
        PortingArea::CompilerCodegen => "Compiler code generation",
        PortingArea::Decompiler => "Decompiler and recovery",
        PortingArea::FileIndex => "Mod file index",
        PortingArea::LoadOrder => "Load order",
        PortingArea::XmlAnalysis => "XML analysis",
        PortingArea::MergePlanning => "Merge planning",
        PortingArea::BlobMerging => "Blob merging",
        PortingArea::Workflows => "Workflows",
        PortingArea::ExternalTools => "External tools",
        PortingArea::EguiInterface => "egui interface",
    }
}

fn state_name(state: PortingState) -> &'static str {
    match state {
        PortingState::PortedWithUnitTests => "Unit-tested",
        PortingState::PortedNeedsDifferentialTests => "Needs C# parity run",
        PortingState::InProgress => "In progress",
        PortingState::NotStarted => "Not started",
    }
}
