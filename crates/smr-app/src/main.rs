mod blob_merges_screen;
mod compiler_screen;
mod conflicts_screen;
mod host;
mod localization;
mod merge_actions;
mod merges_screen;
mod mods_screen;
mod scan_state;
mod settings_screen;
mod shortcuts_screen;
mod theme;
mod tools_screen;

use blob_merges_screen::BlobMergesScreen;
use compiler_screen::CompilerScreen;
use conflicts_screen::ConflictsScreen;
use eframe::egui;
use localization::{tr, LocalizationState};
use mods_screen::ModsScreen;
use scan_state::ScanState;
use settings_screen::SettingsScreen;
use shortcuts_screen::ShortcutsScreen;
use smr_engine::app_settings::AppSettings;
use smr_engine::keyboard_shortcuts;
use smr_engine::PRODUCT_NAME;
use tools_screen::ToolsScreen;

fn main() -> eframe::Result<()> {
    // Make the shell strings translatable and the bundled packs available
    // before any UI renders.
    localization::register();
    localization::install_bundled_packs();

    // The default glow renderer needs OpenGL 2.0+, which virtual machines
    // without GPU passthrough often lack (QEMU's display adapter reports no
    // usable context). When glow fails at startup, retry once with wgpu,
    // which can fall back to DirectX over the Windows software adapter.
    let run = |renderer: eframe::Renderer| {
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 820.0])
                .with_min_inner_size([960.0, 640.0]),
            renderer,
            ..Default::default()
        };
        eframe::run_native(
            PRODUCT_NAME,
            options,
            Box::new(|creation_context| {
                theme::install_fonts(&creation_context.egui_ctx);
                Ok(Box::new(SmrApp::default()))
            }),
        )
    };

    match run(eframe::Renderer::Glow) {
        Err(eframe::Error::OpenGL(_)) => match run(eframe::Renderer::Wgpu) {
            Err(error) => {
                // Double-clicked GUI apps have no console: a failed startup
                // must explain itself, localized like the rest of the shell.
                let details = match &error {
                    eframe::Error::Wgpu(inner) => inner.to_string(),
                    other => other.to_string(),
                };
                localization::show_startup_error(&details);
                Err(error)
            }
            other => other,
        },
        other => other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Mods,
    Conflicts,
    Merges,
    BlobMerges,
    Compiler,
    Tools,
    Settings,
}

impl Page {
    const ALL: [(Self, &'static str); 8] = [
        (Self::Overview, "Overview"),
        (Self::Mods, "Mods and load order"),
        (Self::Conflicts, "Conflicts"),
        (Self::Merges, "Merges"),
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
    merges: merges_screen::MergesScreen,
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
            merges: merges_screen::MergesScreen::default(),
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
        self.ui(context);
    }
}

impl SmrApp {
    /// One frame of the whole interface, split from `eframe::App::update` so
    /// headless tests can render the pages without an `eframe::Frame`.
    fn ui(&mut self, context: &egui::Context) {
        // `ColorTheme`: 0 system (kept dark until an OS probe is ported),
        // 1 light, 2 dark — like the C# ThemeManager switch.
        let theme = self
            .settings
            .as_ref()
            .map(|settings| settings.get_typed::<i32>("ColorTheme").unwrap_or(0))
            .unwrap_or(0);
        theme::apply_visuals(context, theme == 1);
        self.render_navigation(context);
        let light = theme == 1;
        egui::TopBottomPanel::top("header")
            .exact_height(64.0)
            .frame(
                egui::Frame::default()
                    .fill(if light {
                        theme::colors::LIGHT_PANEL
                    } else {
                        theme::colors::PANEL
                    })
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(context, |ui| {
                ui.horizontal_centered(|ui| {
                    theme::medallion(ui, 34.0);
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(PRODUCT_NAME).heading().color(if light {
                        theme::colors::LIGHT_GOLD
                    } else {
                        theme::colors::GOLD
                    }));
                    // Only when the window is wide enough for the extra text.
                    if ui.available_width() > 460.0 {
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new(tr("Shell", "Witcher 3 · script merge toolkit"))
                                .small()
                                .color(theme::colors::TEXT_WEAK),
                        );
                    }
                });
                // Gold hairline closing the header band.
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.left(), rect.bottom() - 0.5),
                        egui::pos2(rect.right(), rect.bottom() - 0.5),
                    ],
                    egui::Stroke::new(1.0_f32, theme::colors::GOLD_DIM),
                );
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(if light {
                        theme::colors::LIGHT_BACKGROUND
                    } else {
                        theme::colors::BACKGROUND
                    })
                    .inner_margin(egui::Margin::same(18)),
            )
            .show(context, |ui| match self.page {
                Page::Overview => self.show_overview(ui),
                Page::Mods => self.mods.show(ui, &mut self.scan, self.settings.as_ref()),
                Page::Conflicts => self
                    .conflicts
                    .show(ui, &mut self.scan, self.settings.as_ref()),
                Page::Merges => self.merges.show(ui, &mut self.scan, self.settings.as_ref()),
                Page::BlobMerges => {
                    self.blob_merges
                        .show(ui, &mut self.scan, self.settings.as_ref())
                }
                Page::Compiler => self.compiler.show(ui, context),
                Page::Tools => self.tools.show(ui, self.settings.as_ref()),
                Page::Settings => {
                    // One page-level scroll so every section stays reachable;
                    // the language selector comes first, like the language
                    // section of the C# options.
                    egui::ScrollArea::vertical()
                        .id_salt("settings_page_scroll")
                        .show(ui, |ui| {
                            self.localization.show(ui, &mut self.settings);
                            ui.add_space(14.0);
                            self.settings_screen.show(ui, &mut self.settings);
                            ui.add_space(14.0);
                            self.shortcuts.show(ui, &mut self.settings);
                        });
                }
            });

        self.handle_shortcuts(context);
    }
}

/// Glyphs for the sidebar, verified against the fonts bundled with egui.
impl Page {
    fn icon(self) -> &'static str {
        match self {
            Self::Overview => "▤",
            Self::Mods => "☰",
            Self::Conflicts => "⚠",
            Self::Merges => "❑",
            Self::BlobMerges => "◈",
            Self::Compiler => "⚔",
            Self::Tools => "⚙",
            Self::Settings => "❖",
        }
    }
}

impl SmrApp {
    fn render_navigation(&mut self, context: &egui::Context) {
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(272.0)
            .frame(
                egui::Frame::default()
                    .fill(theme::colors::PANEL)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(context, |ui| {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(tr("Shell", "N A V I G A T I O N"))
                        .small()
                        .strong()
                        .color(theme::colors::GOLD),
                );
                ui.add_space(6.0);
                theme::ornament(ui);
                ui.add_space(6.0);
                for (page, title) in Page::ALL {
                    let selected = self.page == page;
                    if theme::nav_item(ui, page.icon(), &tr("Shell", title), selected).clicked() {
                        self.page = page;
                    }
                    ui.add_space(2.0);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    theme::ornament(ui);
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(tr("Shell", "Aurum est potentia"))
                            .small()
                            .color(theme::colors::TEXT_WEAK),
                    );
                });
            });
    }

    fn show_overview(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("Overview", "Project overview"));
        ui.add_space(4.0);
        theme::ornament(ui);
        ui.add_space(14.0);

        let light = !ui.visuals().dark_mode;
        theme::card(ui, light, |ui| {
            egui::Grid::new("overview_paths")
                .num_columns(2)
                .spacing([16.0, 12.0])
                .show(ui, |ui| {
                    ui.label(tr("Overview", "Witcher 3 game folder"));
                    ui.add_sized(
                        [440.0, 30.0],
                        egui::TextEdit::singleline(&mut self.game_path)
                            .hint_text(tr("Overview", "Game installation folder")),
                    );
                    ui.end_row();
                    ui.label(tr("Overview", "Mods folder"));
                    ui.add_sized(
                        [440.0, 30.0],
                        egui::TextEdit::singleline(&mut self.mods_path)
                            .hint_text(tr("Overview", "Mods directory")),
                    );
                    ui.end_row();
                    ui.label(tr("Overview", "Merged output folder"));
                    ui.add_sized(
                        [440.0, 30.0],
                        egui::TextEdit::singleline(&mut self.output_path)
                            .hint_text(tr("Overview", "Merged mods output")),
                    );
                    ui.end_row();
                });
        });

        ui.add_space(18.0);
    }
}

impl SmrApp {
    /// `KeyboardShortcuts.Match`: a key press outside of text fields selects
    /// the configured operation and triggers it, like the C# main form.
    fn handle_shortcuts(&mut self, context: &egui::Context) {
        // While the capture editor listens for keys, or a text field owns
        // the keyboard, the keys belong to the widget.
        if self.shortcuts.capturing.is_some() {
            return;
        }
        // Only a text edit owns the keyboard; a focused button or slider
        // must not swallow the global shortcuts.
        let text_focused = context
            .memory(|memory| memory.focused())
            .is_some_and(|id| egui::TextEdit::load_state(context, id).is_some());
        if text_focused {
            // The capture editor may have consumed a press this frame.
            self.shortcuts.capture_consumed = false;
            return;
        }

        let pressed = context.input(shortcuts_screen::pressed_key);
        if self.shortcuts.capture_consumed {
            self.shortcuts.capture_consumed = false;
            return;
        }
        let Some(shortcuts_screen::KeyPress::Keys(keys)) = pressed else {
            return;
        };

        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let values = keyboard_shortcuts::read_all(&settings.read_only_adapter());
        let Some((operation_id, _)) = values.iter().find(|(_, value)| **value == keys) else {
            return;
        };

        match operation_id.as_str() {
            "SearchMods" => {
                self.conflicts.mode = conflicts_screen::SearchMode::Mods;
                self.conflicts.focus_query = true;
                self.page = Page::Conflicts;
            }
            "SearchFiles" => {
                self.conflicts.mode = conflicts_screen::SearchMode::Files;
                self.conflicts.focus_query = true;
                self.page = Page::Conflicts;
            }
            "RefreshConflicts" => {
                self.mods.run_scan(&mut self.scan, self.settings.as_ref());
            }
            "RefreshMerges" => {
                if let Some(index) = self.scan.index.as_mut() {
                    if index.merge_preflight.is_some() {
                        index.prepare_merge_checks(&[]);
                    }
                }
            }
            "Options" | "Shortcuts" => self.page = Page::Settings,
            "Exit" => context.send_viewport_cmd(egui::ViewportCommand::Close),
            // Menu operations without a Rust counterpart (dependency
            // locations, exports, ignore rules, caches, merges) stay
            // editable but do not trigger anything yet.
            _ => {}
        }
    }
}

#[cfg(test)]
mod shortcut_action_tests {
    use super::*;

    /// A key press outside of text fields triggers the configured operation:
    /// Ctrl+F switches to the Conflicts screen with the query focused.
    #[test]
    fn global_shortcuts_fire_outside_text_fields() {
        let _guard = crate::localization::tests::LANGUAGE_STATE_LOCK
            .lock()
            .unwrap();
        crate::localization::register();

        let context = egui::Context::default();
        let mut app = SmrApp {
            page: Page::Overview,
            ..SmrApp::default()
        };

        // Ctrl+F anywhere without a focused text edit.
        let _output = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    modifiers: egui::Modifiers::CTRL,
                    repeat: false,
                }],
                ..Default::default()
            },
            |context| app.ui(context),
        );

        assert_eq!(app.page, Page::Conflicts);
        assert!(app.conflicts.focus_query);
        assert_eq!(app.conflicts.mode, conflicts_screen::SearchMode::Mods);

        // A focus left on a non-text widget (a clicked button) must not
        // block the shortcuts.
        context.memory_mut(|memory| {
            memory.request_focus(egui::Id::new("a-clicked-button"));
        });
        let _output = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::F5,
                    physical_key: None,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                    repeat: false,
                }],
                ..Default::default()
            },
            |context| app.ui(context),
        );

        // RefreshConflicts ran the scan; with no configured paths it reports
        // the scan error instead of doing nothing.
        assert!(app.scan.error.is_some());
    }
}

#[cfg(test)]
mod id_clash_tests {
    use super::*;

    /// Render every page for a few frames in a headless egui context and
    /// assert egui never paints its "First use of / Double use of ID"
    /// duplicate-widget warnings (they appear as painted tooltips).
    #[test]
    fn no_page_paints_duplicate_widget_id_warnings() {
        let _guard = crate::localization::tests::LANGUAGE_STATE_LOCK
            .lock()
            .unwrap();
        // The catalog must include the shell strings before any pack is
        // inspected: `SmrApp::default` already lists installed languages.
        crate::localization::register();
        for page in Page::ALL.map(|(page, _)| page) {
            let context = egui::Context::default();
            theme::install_fonts(&context);

            let mut app = SmrApp {
                page,
                ..SmrApp::default()
            };

            let mut warnings = Vec::<String>::new();
            for _ in 0..3 {
                let output = context.run(egui::RawInput::default(), |context| {
                    app.ui(context);
                });
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape {
                        let text = text.galley.text();
                        if text.contains("First use of")
                            || text.contains("Double use of")
                            || text.contains("Second use of")
                            || text.contains("ID clashes happens")
                        {
                            warnings.push(text.to_owned());
                        }
                    }
                }
            }

            assert!(
                warnings.is_empty(),
                "page {page:?} painted duplicate-ID warnings: {warnings:#?}"
            );
        }
    }
}

#[cfg(test)]
mod translation_dump {
    use super::*;

    /// Diagnostic: activate the Polish pack, render every page and dump the
    /// painted text so untranslated strings can be spotted:
    /// `cargo test -p smr-app dump_polish_ui -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn dump_polish_ui() {
        let _guard = crate::localization::tests::LANGUAGE_STATE_LOCK
            .lock()
            .unwrap();
        crate::localization::register();

        let directory = std::env::temp_dir().join(format!("smr-dump-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temp languages dir");
        let pack_source =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/packs/pl.json");
        std::fs::copy(&pack_source, directory.join("pl.json")).expect("copy pack");

        smr_engine::ui_text::override_language_directory(Some(directory.clone()));
        let pack = smr_engine::ui_text::prepare_language("pl").expect("polish pack");
        smr_engine::ui_text::set_language(pack);

        let context = egui::Context::default();
        theme::install_fonts(&context);
        let mut app = SmrApp::default();
        // SmrApp::default re-applied the (empty) UiLanguage setting; set the
        // pack after construction so the dump renders in Polish.
        let pack = smr_engine::ui_text::prepare_language("pl").expect("polish pack");
        smr_engine::ui_text::set_language(pack);
        for page in Page::ALL.map(|(page, _)| page) {
            app.page = page;
            for _ in 0..2 {
                let output = context.run(egui::RawInput::default(), |context| {
                    app.ui(context);
                });
                if page == Page::Settings {
                    for shape in &output.shapes {
                        if let egui::Shape::Text(text) = &shape.shape {
                            println!("S: {}", text.galley.text().replace('\n', " | "));
                        }
                    }
                }
            }
        }

        smr_engine::ui_text::set_language(smr_engine::ui_text::LanguagePack::english());
        smr_engine::ui_text::override_language_directory(None);
        let _ = std::fs::remove_dir_all(directory);
    }
}
