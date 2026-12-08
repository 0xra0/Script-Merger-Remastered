//! `KeyboardShortcuts.cs` — the menu labels and keyboard handling use the
//! same shortcut definitions.
//!
//! The C# `Keys` flags are modeled as their WinForms numeric values; the
//! `KeysConverter` display text is approximated (documented difference).
//! `AppSettings` access goes through a trait instead of the static
//! `Program.Settings`.

use crate::ui_text;
use std::collections::HashMap;

/// A WinForms `Keys` value: the key code in the low 16 bits with the
/// Control/Shift/Alt modifier bits above them.
pub type Keys = u32;

pub const KEYS_NONE: Keys = 0;
pub const KEYS_SHIFT: Keys = 0x1_0000;
pub const KEYS_CONTROL: Keys = 0x2_0000;
pub const KEYS_ALT: Keys = 0x4_0000;
pub const KEYS_KEY_CODE_MASK: Keys = 0xFFFF;

// Key codes used by the operations table and the validation rules.
pub const KEY_TAB: Keys = 0x09;
pub const KEY_ESCAPE: Keys = 0x1B;
pub const KEY_A: Keys = 0x41;
pub const KEY_C: Keys = 0x43;
pub const KEY_D: Keys = 0x44;
pub const KEY_E: Keys = 0x45;
pub const KEY_F: Keys = 0x46;
pub const KEY_F5: Keys = 0x74;
pub const KEY_F6: Keys = 0x75;
pub const KEY_CONTROL_KEY: Keys = 0x11;
pub const KEY_SHIFT_KEY: Keys = 0x10;
pub const KEY_MENU: Keys = 0x12;
pub const KEY_LWIN: Keys = 0x5B;
pub const KEY_RWIN: Keys = 0x5C;
pub const KEY_F4: Keys = 0x73;

/// `ShortcutOperation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutOperation {
    pub id: &'static str,
    pub caption: &'static str,
    pub default: Keys,
    pub menu: Option<&'static str>,
}

const fn operation(id: &'static str, caption: &'static str, default: Keys) -> ShortcutOperation {
    ShortcutOperation {
        id,
        caption,
        default,
        menu: None,
    }
}

const fn menu_operation(
    id: &'static str,
    caption: &'static str,
    default: Keys,
    menu: &'static str,
) -> ShortcutOperation {
    ShortcutOperation {
        id,
        caption,
        default,
        menu: Some(menu),
    }
}

/// `KeyboardShortcuts.Operations`.
pub const OPERATIONS: [ShortcutOperation; 24] = [
    operation("SearchMods", "Search by mod name", KEYS_CONTROL | KEY_F),
    operation(
        "SearchFiles",
        "Search by filename",
        KEYS_CONTROL | KEYS_SHIFT | KEY_F,
    ),
    operation("RefreshConflicts", "Refresh conflicts", KEY_F5),
    operation("RefreshMerges", "Refresh merges", KEY_F6),
    operation("CreateSelected", "Create selected merges", KEY_C),
    operation("CreateScripts", "Create all loose-script merges", KEY_A),
    operation("DeleteSelected", "Delete selected merges", KEY_D),
    operation("DeleteAll", "Delete all merges", KEY_E),
    operation("Diagnostics", "Show diagnostics", KEYS_NONE),
    menu_operation("InspectAll", "Inspect All", KEYS_NONE, "mnInspectAll"),
    menu_operation("Options", "Options", KEYS_NONE, "mnOptions"),
    menu_operation(
        "Dependencies",
        "Dependency locations",
        KEYS_NONE,
        "mnDependencies",
    ),
    menu_operation("Export", "Export conflicts", KEYS_NONE, "mnExportConflicts"),
    menu_operation(
        "IgnoreRules",
        "Permanent ignore rules",
        KEYS_NONE,
        "mnPermanentIgnoreRules",
    ),
    menu_operation(
        "RestoreIgnored",
        "Restore temporarily ignored conflicts",
        KEYS_NONE,
        "mnRestoreIgnoredConflicts",
    ),
    menu_operation(
        "ClearCaches",
        "Clear memory caches",
        KEYS_NONE,
        "mnClearMemoryCaches",
    ),
    menu_operation(
        "OpenLoadOrder",
        "Open load order file",
        KEYS_NONE,
        "mnOpenLoadOrderFile",
    ),
    menu_operation(
        "OpenMerged",
        "Open merged mod folders",
        KEYS_NONE,
        "mnOpenMergedModDir",
    ),
    menu_operation(
        "OpenBundle",
        "Open merged bundle content",
        KEYS_NONE,
        "mnOpenBundleContentDir",
    ),
    menu_operation(
        "OpenCompiled",
        "Locate merged compiled scripts",
        KEYS_NONE,
        "mnOpenCompiledMerge",
    ),
    menu_operation(
        "CheckUpdates",
        "Check for app updates",
        KEYS_NONE,
        "mnCheckForUpdates",
    ),
    menu_operation(
        "Shortcuts",
        "Keyboard shortcuts",
        KEYS_NONE,
        "mnKeyboardShortcuts",
    ),
    menu_operation(
        "ExitLaunch",
        "Exit and launch Remastered",
        KEYS_NONE,
        "mnExitAndPlayDX12",
    ),
    menu_operation("Exit", "Exit", KEY_ESCAPE, "mnExit"),
];

/// `KeyboardShortcuts.Caption`.
pub fn caption(operation: &ShortcutOperation) -> String {
    ui_text::t("KeyboardShortcuts", operation.caption)
}

/// A rough `KeysConverter.ConvertToString`: modifiers first, then the key
/// name. Unknown key codes render as their number (documented difference).
pub fn display(keys: Keys) -> String {
    if keys == KEYS_NONE {
        return ui_text::t("KeyboardShortcuts", "Unassigned");
    }

    let code = keys & KEYS_KEY_CODE_MASK;
    let mut text = String::new();

    if keys & KEYS_CONTROL != 0 {
        text.push_str("Ctrl+");
    }
    if keys & KEYS_SHIFT != 0 {
        text.push_str("Shift+");
    }
    if keys & KEYS_ALT != 0 {
        text.push_str("Alt+");
    }

    text.push_str(&key_name(code));

    text
}

fn key_name(code: Keys) -> String {
    match code {
        0x08 => "Back".to_owned(),
        KEY_TAB => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x13 => "Pause".to_owned(),
        0x14 => "CapsLock".to_owned(),
        0x1B => "Esc".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x23 => "End".to_owned(),
        0x24 => "Home".to_owned(),
        0x25..=0x28 => ["Left", "Up", "Right", "Down"][(code - 0x25) as usize].to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x30..=0x39 => (code as u8 as char).to_string(),
        0x41..=0x5A => (code as u8 as char).to_string(),
        0x60..=0x69 => format!("Num{}", code - 0x60),
        0x70..=0x87 => format!("F{}", code - 0x70 + 1),
        0x6A => "Multiply".to_owned(),
        0x6B => "Add".to_owned(),
        0x6C => "Subtract".to_owned(),
        0x6D => "Divide".to_owned(),
        0xBA => "OemSemicolon".to_owned(),
        0xBB => "Oemplus".to_owned(),
        0xBC => "Oemcomma".to_owned(),
        0xBD => "OemMinus".to_owned(),
        0xBE => "OemPeriod".to_owned(),
        other => format!("0x{other:X}"),
    }
}

/// Settings access for shortcut storage.
pub trait ShortcutSettings {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&mut self, key: &str, value: &str);
    fn save_to_file(&mut self) -> Result<(), String>;
}

fn settings_key(id: &str) -> String {
    format!("Shortcut.{id}")
}

/// `KeyboardShortcuts.Read`.
pub fn read(settings: &dyn ShortcutSettings, operation: &ShortcutOperation) -> Keys {
    let stored = settings
        .get(&settings_key(operation.id))
        .unwrap_or_default();

    match stored.trim().parse::<i64>() {
        Ok(number) if number >= 0 && valid(number as Keys) => number as Keys,
        _ => operation.default,
    }
}

/// `KeyboardShortcuts.Valid`.
pub fn valid(keys: Keys) -> bool {
    let code = keys & KEYS_KEY_CODE_MASK;
    let modifier_mask = KEYS_KEY_CODE_MASK | KEYS_CONTROL | KEYS_SHIFT | KEYS_ALT;
    let defined = key_name(code) != format!("0x{code:X}");

    keys == KEYS_NONE
        || (keys & !modifier_mask) == 0
            && defined
            && !matches!(
                code,
                KEYS_NONE | KEY_CONTROL_KEY | KEY_SHIFT_KEY | KEY_MENU | KEY_LWIN | KEY_RWIN
            )
            && keys != KEY_TAB
            && keys != (KEYS_SHIFT | KEY_TAB)
            && keys != (KEYS_ALT | KEY_F4)
            && keys != (KEYS_SHIFT | 0x79) // Shift+F10
}

/// `KeyboardShortcuts.Validate`: `None` when every value is valid.
pub fn validate(values: &HashMap<String, Keys>) -> Option<String> {
    for operation in &OPERATIONS {
        match values.get(operation.id) {
            Some(keys) if valid(*keys) => {}
            _ => {
                return Some(ui_text::format_text(
                    "KeyboardShortcuts",
                    "Choose a valid shortcut for {0}.",
                    &[caption(operation)],
                ));
            }
        }
    }

    // Duplicate detection in the operations order.
    for index in 0..OPERATIONS.len() {
        let left = &OPERATIONS[index];
        let left_keys = values[left.id];
        if left_keys == KEYS_NONE {
            continue;
        }

        let mut duplicates = vec![caption(left)];
        for right in &OPERATIONS[index + 1..] {
            if values[right.id] == left_keys {
                duplicates.push(caption(right));
            }
        }

        if duplicates.len() > 1 {
            return Some(ui_text::format_text(
                "KeyboardShortcuts",
                "{0} is assigned to more than one operation: {1}.",
                &[display(left_keys), duplicates.join(", ")],
            ));
        }
    }

    None
}

/// `KeyboardShortcuts.Save`: saves all the shortcuts or none. Invalid values
/// fail, and a failed write puts the previous values back.
pub fn save(
    settings: &mut dyn ShortcutSettings,
    values: &HashMap<String, Keys>,
) -> Result<(), String> {
    if let Some(error) = validate(values) {
        return Err(error);
    }

    let previous: HashMap<String, Option<String>> = OPERATIONS
        .iter()
        .map(|operation| {
            let key = settings_key(operation.id);
            (key.clone(), settings.get(&key))
        })
        .collect();

    for operation in &OPERATIONS {
        settings.set(
            &settings_key(operation.id),
            &values[operation.id].to_string(),
        );
    }

    match settings.save_to_file() {
        Ok(()) => Ok(()),
        Err(error) => {
            for (key, value) in &previous {
                if let Some(value) = value {
                    settings.set(key, value);
                }
            }

            Err(error)
        }
    }
}

/// `KeyboardShortcuts.Match`.
pub fn match_key(settings: &dyn ShortcutSettings, keys: Keys) -> Option<String> {
    if keys == KEYS_NONE {
        return None;
    }

    OPERATIONS
        .iter()
        .find(|operation| read(settings, operation) == keys)
        .map(|operation| operation.id.to_owned())
}

#[cfg(test)]
#[path = "keyboard_shortcuts_tests.rs"]
mod keyboard_shortcuts_tests;

impl crate::app_settings::AppSettings {
    /// The app settings store shortcuts under their operation settings keys.
    pub fn as_shortcut_settings(&mut self) -> ShortcutSettingsAdapter<'_> {
        ShortcutSettingsAdapter { settings: self }
    }
}

/// `ShortcutSettings` over the portable `AppSettings`.
pub struct ShortcutSettingsAdapter<'a> {
    settings: &'a mut crate::app_settings::AppSettings,
}

/// Read-only view used by callers that only load the current bindings.
pub struct ShortcutSettingsReader<'a> {
    settings: &'a crate::app_settings::AppSettings,
}

impl crate::app_settings::AppSettings {
    /// A read-only `ShortcutSettings` view for `read_all`.
    pub fn read_only_adapter(&self) -> ShortcutSettingsReader<'_> {
        ShortcutSettingsReader { settings: self }
    }
}

impl ShortcutSettings for ShortcutSettingsReader<'_> {
    fn get(&self, key: &str) -> Option<String> {
        if self.settings.contains_key(key) {
            Some(self.settings.get(key))
        } else {
            None
        }
    }

    fn set(&mut self, _key: &str, _value: &str) {
        // Reads never mutate; saving goes through the mutable adapter.
    }

    fn save_to_file(&mut self) -> Result<(), String> {
        Err("The shortcut reader cannot save.".to_owned())
    }
}

impl ShortcutSettings for ShortcutSettingsAdapter<'_> {
    fn get(&self, key: &str) -> Option<String> {
        if self.settings.contains_key(key) {
            Some(self.settings.get(key))
        } else {
            None
        }
    }

    fn set(&mut self, key: &str, value: &str) {
        self.settings.set(key, value);
    }

    fn save_to_file(&mut self) -> Result<(), String> {
        self.settings
            .save_to_file()
            .map_err(|error| error.to_string())
    }
}

/// Read every operation's effective keys (`Read` over the whole table).
pub fn read_all(settings: &dyn ShortcutSettings) -> HashMap<String, Keys> {
    OPERATIONS
        .iter()
        .map(|operation| (operation.id.to_owned(), read(settings, operation)))
        .collect()
}

/// The C# defaults dictionary: every operation at its table default.
pub fn defaults() -> HashMap<String, Keys> {
    OPERATIONS
        .iter()
        .map(|operation| (operation.id.to_owned(), operation.default))
        .collect()
}
