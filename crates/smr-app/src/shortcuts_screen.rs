//! Keyboard shortcut editor over the ported `keyboard_shortcuts` module:
//! read the effective bindings, capture new keys and save all-or-none with
//! the C# validation and rollback behavior.

use crate::localization::tr;
use eframe::egui;
use smr_engine::app_settings::AppSettings;
use smr_engine::keyboard_shortcuts::{self, Keys, KEYS_NONE, OPERATIONS};

pub struct ShortcutsScreen {
    values: std::collections::HashMap<String, Keys>,
    pub capturing: Option<&'static str>,
    /// The capture consumed a key press this frame, so global shortcut
    /// handling must stand down (Escape would otherwise close the app).
    pub capture_consumed: bool,
    message: Option<String>,
    error: Option<String>,
}

impl Default for ShortcutsScreen {
    fn default() -> Self {
        Self {
            values: keyboard_shortcuts::defaults(),
            capturing: None,
            capture_consumed: false,
            message: None,
            error: None,
        }
    }
}

/// egui key press -> Win32 virtual-key code, restricted to the codes the
/// C# `KeysConverter` display covers.
fn virtual_key(key: egui::Key) -> Option<u32> {
    use egui::Key;
    const LETTERS: [Key; 26] = [
        Key::A,
        Key::B,
        Key::C,
        Key::D,
        Key::E,
        Key::F,
        Key::G,
        Key::H,
        Key::I,
        Key::J,
        Key::K,
        Key::L,
        Key::M,
        Key::N,
        Key::O,
        Key::P,
        Key::Q,
        Key::R,
        Key::S,
        Key::T,
        Key::U,
        Key::V,
        Key::W,
        Key::X,
        Key::Y,
        Key::Z,
    ];
    const DIGITS: [Key; 10] = [
        Key::Num0,
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ];
    const FUNCTION_KEYS: [Key; 12] = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
    ];

    if let Some(index) = LETTERS.iter().position(|item| *item == key) {
        return Some(0x41 + index as u32);
    }
    if let Some(index) = DIGITS.iter().position(|item| *item == key) {
        return Some(0x30 + index as u32);
    }
    if let Some(index) = FUNCTION_KEYS.iter().position(|item| *item == key) {
        return Some(0x70 + index as u32);
    }

    Some(match key {
        Key::Backspace => 0x08,
        Key::Tab => 0x09,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Minus => 0xBD,
        Key::Equals => 0xBB,
        Key::Semicolon => 0xBA,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        _ => return None,
    })
}

/// A key press seen this frame: a Win32 key combination, or the Escape
/// cancel signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPress {
    Cancel,
    Keys(smr_engine::keyboard_shortcuts::Keys),
}

/// The key press carried by this frame's input, if any. Wayland IMEs such
/// as fcitx5 can swallow letter presses and deliver them as IME commit
/// events instead of key events, so both are recognized.
pub fn pressed_key(input: &egui::InputState) -> Option<KeyPress> {
    use smr_engine::keyboard_shortcuts::{KEYS_ALT, KEYS_CONTROL, KEYS_KEY_CODE_MASK, KEYS_SHIFT};

    // Key events carry their own modifier state; IME commits do not, so
    // those fall back to the frame's modifier state.
    let with_modifiers = |keys: &mut smr_engine::keyboard_shortcuts::Keys,
                          modifiers: &egui::Modifiers| {
        if modifiers.ctrl {
            *keys |= KEYS_CONTROL;
        }
        if modifiers.shift {
            *keys |= KEYS_SHIFT;
        }
        if modifiers.alt {
            *keys |= KEYS_ALT;
        }
    };

    for event in &input.raw.events {
        match event {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if *key == egui::Key::Escape {
                    return Some(KeyPress::Cancel);
                }
                let Some(code) = virtual_key(*key) else {
                    continue;
                };
                let mut keys = code & KEYS_KEY_CODE_MASK;
                with_modifiers(&mut keys, modifiers);
                return Some(KeyPress::Keys(keys));
            }
            egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                let Some(code) = virtual_key_from_text(text) else {
                    continue;
                };
                let mut keys = code & KEYS_KEY_CODE_MASK;
                with_modifiers(&mut keys, &input.modifiers);
                return Some(KeyPress::Keys(keys));
            }
            _ => {}
        }
    }
    None
}

/// An IME-committed text that stands for a single key press: one ASCII
/// letter or digit (the C# `KeysConverter` display only covers those).
fn virtual_key_from_text(text: &str) -> Option<u32> {
    let mut characters = text.chars();
    let single = characters.next()?;
    if characters.next().is_some() {
        return None;
    }
    let upper = single.to_ascii_uppercase();
    if upper.is_ascii_alphabetic() {
        return Some(0x41 + (upper as u32 - 'A' as u32));
    }
    if single.is_ascii_digit() {
        return Some(0x30 + (single as u32 - '0' as u32));
    }
    None
}

impl ShortcutsScreen {
    pub fn reload(&mut self, settings: Option<&AppSettings>) {
        self.values = settings
            .map(|settings| keyboard_shortcuts::read_all(&settings.read_only_adapter()))
            .unwrap_or_else(keyboard_shortcuts::defaults);
        self.capturing = None;
        self.message = None;
        self.error = None;
    }

    fn capture_from_input(&mut self, ui: &egui::Ui) {
        // The flag is re-armed every frame the screen is shown.
        self.capture_consumed = false;
        let Some(operation_id) = self.capturing else {
            return;
        };

        let captured = ui.input(pressed_key);

        match captured {
            Some(KeyPress::Cancel) => {
                // Escape cancels the capture like the C# dialog.
                self.capturing = None;
                self.capture_consumed = true;
            }
            Some(KeyPress::Keys(keys)) => {
                self.values.insert(operation_id.to_owned(), keys);
                self.capturing = None;
                self.capture_consumed = true;
            }
            None => {}
        }
    }

    fn save(&mut self, settings: &mut Option<AppSettings>) {
        self.error = None;
        self.message = None;
        let Some(settings) = settings else {
            self.error = Some(tr("Tools", "The settings file is unavailable."));
            return;
        };

        match keyboard_shortcuts::save(&mut settings.as_shortcut_settings(), &self.values) {
            Ok(()) => self.message = Some(tr("Shortcuts", "Shortcuts saved.")),
            Err(error) => self.error = Some(error),
        }
    }

    fn reset_defaults(&mut self) {
        self.values = keyboard_shortcuts::defaults();
        self.message = Some(tr("Shortcuts", "Defaults restored (not saved yet)."));
    }

    pub fn show(&mut self, ui: &mut egui::Ui, settings: &mut Option<AppSettings>) {
        ui.heading(tr("Shortcuts", "Keyboard shortcuts"));
        self.capture_from_input(ui);

        if ui.button(tr("Shortcuts", "Reset to defaults")).clicked() {
            self.reset_defaults();
        }
        ui.add_space(4.0);

        egui::Grid::new("shortcut_rows")
            .num_columns(3)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for operation in OPERATIONS {
                    let keys = self.values[operation.id];
                    ui.label(tr("KeyboardShortcuts", operation.caption));
                    let capturing = self.capturing == Some(operation.id);
                    let button = if capturing {
                        egui::Button::new(tr("Shortcuts", "Press a key… (Esc cancels)"))
                    } else {
                        egui::Button::new(keyboard_shortcuts::display(keys))
                    };
                    if ui.add(button).clicked() {
                        self.capturing = Some(operation.id);
                    }
                    ui.label(if keyboard_shortcuts::valid(keys) && keys != KEYS_NONE {
                        egui::RichText::new(tr("Shortcuts", "valid")).weak()
                    } else if keys == KEYS_NONE {
                        egui::RichText::new(tr("Shortcuts", "unassigned")).weak()
                    } else {
                        egui::RichText::new(tr("Shortcuts", "invalid"))
                            .color(egui::Color32::LIGHT_RED)
                    });
                    ui.end_row();
                }
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Shortcuts", "Save shortcuts")).clicked() {
                self.save(settings);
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

#[cfg(test)]
mod key_capture_tests {
    use super::*;

    /// A plain key event captures its virtual-key code with modifiers.
    #[test]
    fn capture_accepts_key_events() {
        let context = egui::Context::default();
        let mut screen = ShortcutsScreen {
            capturing: Some("CreateSelected"),
            ..ShortcutsScreen::default()
        };

        let _output = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::C,
                    physical_key: None,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                    repeat: false,
                }],
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    screen.capture_from_input(ui);
                });
            },
        );

        assert_eq!(screen.values["CreateSelected"], 0x43);
        assert_eq!(screen.capturing, None);
    }

    /// An IME commit stands in for a letter press: Wayland IMEs such as
    /// fcitx5 can swallow key events and deliver commits instead.
    #[test]
    fn pressed_key_accepts_ime_commits() {
        let context = egui::Context::default();
        let _output = context.run(
            egui::RawInput {
                events: vec![egui::Event::Ime(egui::ImeEvent::Commit("c".to_owned()))],
                ..Default::default()
            },
            |_context| {},
        );
        let pressed = context.input(pressed_key);
        assert_eq!(pressed, Some(KeyPress::Keys(0x43)));
    }

    /// Escape reports the cancel signal, not a key code.
    #[test]
    fn pressed_key_reports_escape_as_cancel() {
        let context = egui::Context::default();
        let _output = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                    repeat: false,
                }],
                ..Default::default()
            },
            |_context| {},
        );
        let pressed = context.input(pressed_key);
        assert_eq!(pressed, Some(KeyPress::Cancel));
    }
}
