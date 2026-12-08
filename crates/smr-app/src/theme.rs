//! Witcher 3 – inspired visual theme for the application shell.
//!
//! Pure `egui` styling: a dark leather-and-parchment palette with gold
//! accents, the SIL-OFL "Cinzel" display font for headings (embedded from
//! `assets/fonts/`), and small painted ornaments (medallion emblem, hairline
//! dividers). The `ColorTheme` setting keeps its C#-parity meaning
//! (0 system, 1 light, 2 dark): both modes are themed, dark is the default.

use eframe::egui;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
};

/// Palette. Dark mode is the canonical look; light mode is a parchment
/// variation of the same accents.
pub mod colors {
    use egui::Color32;

    /// Deep near-black leather (central panel background).
    pub const BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x11, 0x0D);
    /// Slightly lifted panel surface (side panel, header).
    pub const PANEL: Color32 = Color32::from_rgb(0x1A, 0x16, 0x11);
    /// Card / framed group surface.
    pub const CARD: Color32 = Color32::from_rgb(0x20, 0x1B, 0x14);
    /// Recessed surface (text edits, scroll tracks).
    pub const RECESSED: Color32 = Color32::from_rgb(0x0C, 0x0A, 0x07);
    /// Barely-lighter striping color.
    pub const FAINT: Color32 = Color32::from_rgb(0x1F, 0x1B, 0x15);

    /// Primary gold accent (Gwent-style antique gold).
    pub const GOLD: Color32 = Color32::from_rgb(0xC8, 0xA4, 0x5C);
    /// Brighter gold for hovered / emphasized states.
    pub const GOLD_BRIGHT: Color32 = Color32::from_rgb(0xE9, 0xC8, 0x7E);
    /// Dim gold used for quiet strokes and separators.
    pub const GOLD_DIM: Color32 = Color32::from_rgb(0x4A, 0x3F, 0x28);
    /// Gold-tinted selection fill.
    pub const GOLD_DEEP: Color32 = Color32::from_rgb(0x50, 0x3F, 0x1E);

    /// Parchment body text.
    pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xDC, 0xC0);
    /// Muted secondary text.
    pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x9C, 0x90, 0x78);
    /// Warm warning.
    pub const WARN: Color32 = Color32::from_rgb(0xD8, 0xA2, 0x4A);
    /// Blood-red error / destructive accent.
    pub const ERROR: Color32 = Color32::from_rgb(0xC6, 0x5B, 0x4E);

    /// Parchment surfaces for the light theme.
    pub const LIGHT_BACKGROUND: Color32 = Color32::from_rgb(0xEF, 0xE8, 0xD8);
    pub const LIGHT_PANEL: Color32 = Color32::from_rgb(0xE7, 0xDE, 0xCA);
    pub const LIGHT_CARD: Color32 = Color32::from_rgb(0xF5, 0xEF, 0xE1);
    pub const LIGHT_RECESSED: Color32 = Color32::from_rgb(0xFF, 0xFC, 0xF4);
    /// Ink text on parchment.
    #[allow(dead_code)] // reserved for future light-mode surfaces
    pub const LIGHT_TEXT: Color32 = Color32::from_rgb(0x2E, 0x25, 0x18);
    #[allow(dead_code)] // reserved for future light-mode surfaces
    pub const LIGHT_TEXT_WEAK: Color32 = Color32::from_rgb(0x7A, 0x6C, 0x52);
    /// Darkened gold that reads on parchment.
    pub const LIGHT_GOLD: Color32 = Color32::from_rgb(0x8A, 0x6A, 0x2F);
    pub const LIGHT_GOLD_DIM: Color32 = Color32::from_rgb(0xC2, 0xB0, 0x86);
}

/// Display family (Cinzel, SIL Open Font License — embedded at compile time).
const DISPLAY_FAMILY: &str = "witcher-display";
const CINZEL: &[u8] = include_bytes!("../assets/fonts/Cinzel.ttf");

/// Install the fonts and the font-size table. Call once at startup.
pub fn install_fonts(context: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "cinzel".to_owned(),
        std::sync::Arc::new(FontData::from_static(CINZEL)),
    );
    // Cinzel covers only the Latin alphabet; the default proportional fonts
    // follow as fallbacks so translated headings (Cyrillic, Greek, ...)
    // render instead of turning into tofu boxes.
    let proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut display = vec!["cinzel".to_owned()];
    display.extend(proportional);
    fonts
        .families
        .insert(FontFamily::Name(DISPLAY_FAMILY.into()), display);
    context.set_fonts(fonts);

    context.all_styles_mut(|style| {
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(24.0, FontFamily::Name(DISPLAY_FAMILY.into())),
            ),
            (TextStyle::Body, FontId::new(15.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(15.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(12.5, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(13.5, FontFamily::Monospace),
            ),
        ]
        .into_iter()
        .collect();
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.menu_margin = egui::Margin::symmetric(8, 6);
        style.spacing.icon_width_inner = 20.0;
        style.spacing.icon_width = 22.0;
        style.spacing.indent = 22.0;
    });
}

/// Build the themed [`egui::Visuals`] for the given mode and install them.
/// `light` corresponds to `ColorTheme == 1`; everything else is dark.
pub fn apply_visuals(context: &egui::Context, light: bool) {
    let mut visuals = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };

    if light {
        visuals.panel_fill = colors::LIGHT_PANEL;
        visuals.window_fill = colors::LIGHT_CARD;
        visuals.extreme_bg_color = colors::LIGHT_RECESSED;
        visuals.faint_bg_color = Color32::from_rgb(0xE0, 0xD6, 0xC0);
        visuals.override_text_color = Some(colors::LIGHT_TEXT);
        visuals.hyperlink_color = colors::LIGHT_GOLD;
        visuals.warn_fg_color = colors::WARN;
        visuals.error_fg_color = colors::ERROR;
        visuals.window_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD_DIM);
        visuals.selection.bg_fill = colors::LIGHT_GOLD.gamma_multiply(0.30);
        visuals.selection.stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD);
        widgets_light(&mut visuals.widgets);
    } else {
        visuals.panel_fill = colors::PANEL;
        visuals.window_fill = colors::CARD;
        visuals.extreme_bg_color = colors::RECESSED;
        visuals.faint_bg_color = colors::FAINT;
        visuals.override_text_color = Some(colors::TEXT);
        visuals.hyperlink_color = colors::GOLD;
        visuals.warn_fg_color = colors::WARN;
        visuals.error_fg_color = colors::ERROR;
        visuals.window_stroke = Stroke::new(1.0_f32, colors::GOLD_DIM);
        visuals.window_corner_radius = CornerRadius::same(10);
        visuals.selection.bg_fill = colors::GOLD_DEEP;
        visuals.selection.stroke = Stroke::new(1.0_f32, colors::GOLD);
        visuals.popup_shadow = egui::Shadow::NONE;
        visuals.window_shadow = egui::Shadow::NONE;
        widgets_dark(&mut visuals.widgets);
    }

    context.set_visuals(visuals);
}

fn widgets_dark(widgets: &mut egui::style::Widgets) {
    widgets.noninteractive.bg_fill = colors::CARD;
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, colors::TEXT);
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, colors::GOLD_DIM);
    widgets.noninteractive.corner_radius = CornerRadius::same(4);

    widgets.inactive.bg_fill = Color32::from_rgb(0x24, 0x20, 0x18);
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, colors::TEXT);
    widgets.inactive.bg_stroke = Stroke::new(1.0_f32, colors::GOLD_DIM);
    widgets.inactive.corner_radius = CornerRadius::same(5);

    widgets.hovered.bg_fill = Color32::from_rgb(0x2E, 0x28, 0x1F);
    widgets.hovered.fg_stroke = Stroke::new(1.0_f32, colors::GOLD_BRIGHT);
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, colors::GOLD);
    widgets.hovered.corner_radius = CornerRadius::same(5);

    widgets.active.bg_fill = colors::GOLD_DEEP;
    widgets.active.fg_stroke = Stroke::new(1.0_f32, colors::GOLD_BRIGHT);
    widgets.active.bg_stroke = Stroke::new(1.0_f32, colors::GOLD_BRIGHT);
    widgets.active.corner_radius = CornerRadius::same(5);

    widgets.open.bg_fill = Color32::from_rgb(0x2A, 0x24, 0x1A);
    widgets.open.fg_stroke = Stroke::new(1.0_f32, colors::TEXT);
    widgets.open.bg_stroke = Stroke::new(1.0_f32, colors::GOLD_DIM);
    widgets.open.corner_radius = CornerRadius::same(5);
}

fn widgets_light(widgets: &mut egui::style::Widgets) {
    widgets.noninteractive.bg_fill = colors::LIGHT_CARD;
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, colors::LIGHT_TEXT);
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD_DIM);

    widgets.inactive.bg_fill = Color32::from_rgb(0xF2, 0xEC, 0xDE);
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, colors::LIGHT_TEXT);
    widgets.inactive.bg_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD_DIM);

    widgets.hovered.bg_fill = Color32::from_rgb(0xF7, 0xF2, 0xE6);
    widgets.hovered.fg_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD);
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD);

    widgets.active.bg_fill = Color32::from_rgb(0xE3, 0xD5, 0xB4);
    widgets.active.fg_stroke = Stroke::new(1.0_f32, colors::LIGHT_TEXT);
    widgets.active.bg_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD);

    widgets.open.bg_fill = Color32::from_rgb(0xF2, 0xEC, 0xDE);
    widgets.open.fg_stroke = Stroke::new(1.0_f32, colors::LIGHT_TEXT);
    widgets.open.bg_stroke = Stroke::new(1.0_f32, colors::LIGHT_GOLD_DIM);
}

/// A nav row in the sidebar: glyph + label, highlighted with gold when selected.
pub fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> egui::Response {
    let text = egui::RichText::new(format!("{icon}  {label}")).size(14.0);
    let response = ui.selectable_label(selected, text);
    if selected {
        // Gold left rail marks the active chapter.
        let rect = response.rect;
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(-6.0, 2.0),
                egui::vec2(3.0, rect.height() - 4.0),
            ),
            2.0,
            colors::GOLD,
        );
    }
    response
}

/// Gold hairline with a small diamond at the centre, as a section divider.
pub fn ornament(ui: &mut egui::Ui) {
    let available = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(available, 10.0), egui::Sense::hover());
    let y = rect.center().y;
    let left = rect.left() + 4.0;
    let right = rect.right() - 4.0;
    let mid = rect.center().x;
    let stroke = Stroke::new(1.0_f32, colors::GOLD_DIM);
    ui.painter()
        .line_segment([egui::pos2(left, y), egui::pos2(mid - 10.0, y)], stroke);
    ui.painter()
        .line_segment([egui::pos2(mid + 10.0, y), egui::pos2(right, y)], stroke);
    // Diamond centrepiece.
    let d = 5.0;
    let points = [
        egui::pos2(mid, y - d),
        egui::pos2(mid + d, y),
        egui::pos2(mid, y + d),
        egui::pos2(mid - d, y),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        points.to_vec(),
        colors::GOLD,
        Stroke::NONE,
    ));
}

/// The medallion emblem painted next to the window title: an antique-gold
/// ring with three claw scratches.
pub fn medallion(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let center = rect.center();
    let r = size * 0.42;
    // Outer ring and recessed face.
    ui.painter().circle(
        center,
        r,
        colors::RECESSED,
        Stroke::new(2.0_f32, colors::GOLD),
    );
    ui.painter().circle(
        center,
        r * 0.78,
        Color32::TRANSPARENT,
        Stroke::new(1.0_f32, colors::GOLD_DIM),
    );
    // Three diagonal claw scratches across the face.
    let scratch = Stroke::new(1.6_f32, colors::GOLD);
    for i in -1..=1 {
        let offset = i as f32 * r * 0.34;
        ui.painter().line_segment(
            [
                egui::pos2(center.x - r * 0.42 + offset * 0.6, center.y + r * 0.5),
                egui::pos2(center.x + r * 0.30 + offset * 0.6, center.y - r * 0.5),
            ],
            scratch,
        );
    }
}

/// Gold card frame used to group content on the overview.
pub fn card(ui: &mut egui::Ui, light: bool, add: impl FnOnce(&mut egui::Ui)) {
    let fill = if light {
        colors::LIGHT_CARD
    } else {
        colors::CARD
    };
    let stroke = if light {
        colors::LIGHT_GOLD_DIM
    } else {
        colors::GOLD_DIM
    };
    egui::Frame::default()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
        .outer_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            add(ui);
        });
}
