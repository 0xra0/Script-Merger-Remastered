//! Tests for `keyboard_shortcuts.rs`.

use super::*;
use std::cell::RefCell;

struct MemorySettings {
    values: RefCell<HashMap<String, String>>,
    fail_save: bool,
}

impl MemorySettings {
    fn new() -> Self {
        Self {
            values: RefCell::new(HashMap::new()),
            fail_save: false,
        }
    }
}

impl ShortcutSettings for MemorySettings {
    fn get(&self, key: &str) -> Option<String> {
        self.values.borrow().get(key).cloned()
    }

    fn set(&mut self, key: &str, value: &str) {
        self.values
            .borrow_mut()
            .insert(key.to_owned(), value.to_owned());
    }

    fn save_to_file(&mut self) -> Result<(), String> {
        if self.fail_save {
            Err("disk full".to_owned())
        } else {
            Ok(())
        }
    }
}

fn values(pairs: &[(&str, Keys)]) -> HashMap<String, Keys> {
    pairs
        .iter()
        .map(|(id, keys)| (id.to_string(), *keys))
        .collect()
}

#[test]
fn the_operations_table_matches_the_csharp_definitions() {
    assert_eq!(OPERATIONS.len(), 24);
    assert_eq!(OPERATIONS[0].id, "SearchMods");
    assert_eq!(OPERATIONS[0].default, KEYS_CONTROL | KEY_F);
    assert_eq!(OPERATIONS[1].default, KEYS_CONTROL | KEYS_SHIFT | KEY_F);
    assert_eq!(OPERATIONS[2].default, KEY_F5);
    assert_eq!(OPERATIONS[3].default, KEY_F6);
    assert_eq!(OPERATIONS[4].default, KEY_C);
    assert_eq!(OPERATIONS[7].default, KEY_E);
    assert_eq!(OPERATIONS[8].default, KEYS_NONE);
    assert_eq!(OPERATIONS[8].menu, None);
    assert_eq!(OPERATIONS[23].id, "Exit");
    assert_eq!(OPERATIONS[23].default, KEY_ESCAPE);
    assert_eq!(OPERATIONS[23].menu, Some("mnExit"));

    // Captions come from the UiText catalog.
    assert!(caption(&OPERATIONS[0]).contains("Search by mod name"));
}

#[test]
fn display_renders_modifiers_and_unassigned() {
    assert!(display(KEYS_NONE).contains("Unassigned"));
    assert_eq!(display(KEYS_CONTROL | KEY_F), "Ctrl+F");
    assert_eq!(display(KEYS_CONTROL | KEYS_SHIFT | KEY_F), "Ctrl+Shift+F");
    assert_eq!(display(KEY_ESCAPE), "Esc");
    assert_eq!(display(KEY_F5), "F5");
    assert_eq!(display(KEYS_ALT | KEY_F4), "Alt+F4");
}

#[test]
fn validation_rejects_reserved_and_ambiguous_combinations() {
    assert!(valid(KEYS_NONE));
    assert!(valid(KEYS_CONTROL | KEY_F));
    assert!(valid(KEY_F5));
    assert!(valid(KEYS_SHIFT | KEY_F6));
    assert!(valid(KEYS_CONTROL | KEYS_ALT | KEY_A));

    // Bare modifier keys are rejected.
    assert!(!valid(KEY_CONTROL_KEY));
    assert!(!valid(KEY_SHIFT_KEY));
    assert!(!valid(KEY_MENU));
    assert!(!valid(KEY_LWIN));
    assert!(!valid(KEY_RWIN));

    // Unknown bits are rejected.
    assert!(!valid(KEY_A | 0x10_0000));
    assert!(!valid(0x1234_5678));

    // Reserved combinations are rejected.
    assert!(!valid(KEY_TAB));
    assert!(!valid(KEYS_SHIFT | KEY_TAB));
    assert!(!valid(KEYS_ALT | KEY_F4));
    assert!(!valid(KEYS_SHIFT | 0x79));
}

#[test]
fn read_falls_back_to_the_default_for_invalid_storage() {
    let mut settings = MemorySettings::new();
    let operation = &OPERATIONS[0];

    assert_eq!(read(&settings, operation), operation.default);

    settings.set(
        &settings_key("SearchMods"),
        &((KEYS_CONTROL | KEY_F) as i32).to_string(),
    );
    assert_eq!(read(&settings, operation), KEYS_CONTROL | KEY_F);

    // An invalid stored value falls back.
    settings.set(&settings_key("SearchMods"), "999999");
    assert_eq!(read(&settings, operation), operation.default);

    // None is a valid stored value.
    settings.set(&settings_key("SearchMods"), "0");
    assert_eq!(read(&settings, operation), KEYS_NONE);
}

#[test]
fn validate_reports_missing_entries_and_duplicates() {
    // A complete set is valid.
    let complete = values(&[
        ("SearchMods", KEYS_CONTROL | KEY_F),
        ("SearchFiles", KEYS_CONTROL | KEYS_SHIFT | KEY_F),
        ("RefreshConflicts", KEY_F5),
        ("RefreshMerges", KEY_F6),
        ("CreateSelected", KEY_C),
        ("CreateScripts", KEY_A),
        ("DeleteSelected", KEY_D),
        ("DeleteAll", KEY_E),
        ("Diagnostics", KEYS_NONE),
        ("InspectAll", KEYS_NONE),
        ("Options", KEYS_NONE),
        ("Dependencies", KEYS_NONE),
        ("Export", KEYS_NONE),
        ("IgnoreRules", KEYS_NONE),
        ("RestoreIgnored", KEYS_NONE),
        ("ClearCaches", KEYS_NONE),
        ("OpenLoadOrder", KEYS_NONE),
        ("OpenMerged", KEYS_NONE),
        ("OpenBundle", KEYS_NONE),
        ("OpenCompiled", KEYS_NONE),
        ("CheckUpdates", KEYS_NONE),
        ("Shortcuts", KEYS_NONE),
        ("ExitLaunch", KEYS_NONE),
        ("Exit", KEY_ESCAPE),
    ]);
    assert_eq!(validate(&complete), None);

    // A missing entry fails with the C# message.
    let mut incomplete = complete.clone();
    incomplete.remove("SearchMods");
    let error = validate(&incomplete).unwrap();
    assert!(error.contains("Choose a valid shortcut for"));

    // An invalid value fails.
    let mut invalid = complete.clone();
    invalid.insert("RefreshConflicts".to_owned(), KEY_TAB);
    assert!(validate(&invalid).is_some());

    // Duplicates name both operations.
    let mut duplicated = complete.clone();
    duplicated.insert("CreateSelected".to_owned(), KEY_F5);
    let error = validate(&duplicated).unwrap();
    assert!(error.contains("assigned to more than one operation"));
    assert!(error.contains("Refresh conflicts"));
    assert!(error.contains("Create selected merges"));
}

#[test]
fn save_rolls_back_when_the_file_write_fails() {
    let mut settings = MemorySettings::new();
    settings.set(&settings_key("RefreshConflicts"), "0");

    let complete = values(&[
        ("SearchMods", KEYS_CONTROL | KEY_F),
        ("SearchFiles", KEYS_CONTROL | KEYS_SHIFT | KEY_F),
        ("RefreshConflicts", KEY_F5),
        ("RefreshMerges", KEY_F6),
        ("CreateSelected", KEY_C),
        ("CreateScripts", KEY_A),
        ("DeleteSelected", KEY_D),
        ("DeleteAll", KEY_E),
        ("Diagnostics", KEYS_NONE),
        ("InspectAll", KEYS_NONE),
        ("Options", KEYS_NONE),
        ("Dependencies", KEYS_NONE),
        ("Export", KEYS_NONE),
        ("IgnoreRules", KEYS_NONE),
        ("RestoreIgnored", KEYS_NONE),
        ("ClearCaches", KEYS_NONE),
        ("OpenLoadOrder", KEYS_NONE),
        ("OpenMerged", KEYS_NONE),
        ("OpenBundle", KEYS_NONE),
        ("OpenCompiled", KEYS_NONE),
        ("CheckUpdates", KEYS_NONE),
        ("Shortcuts", KEYS_NONE),
        ("ExitLaunch", KEYS_NONE),
        ("Exit", KEY_ESCAPE),
    ]);

    // A successful save persists every value.
    save(&mut settings, &complete).unwrap();
    assert_eq!(
        settings.get(&settings_key("RefreshConflicts")),
        Some(KEY_F5.to_string())
    );

    // A failed write restores the previous values.
    settings.fail_save = true;
    let mut changed = complete.clone();
    changed.insert("RefreshConflicts".to_owned(), KEY_F6);
    changed.insert("RefreshMerges".to_owned(), 0x76); // F7
    let error = save(&mut settings, &changed).unwrap_err();
    assert_eq!(error, "disk full");
    assert_eq!(
        settings.get(&settings_key("RefreshConflicts")),
        Some(KEY_F5.to_string()),
        "the previous value was put back"
    );

    // Invalid values fail before anything is written.
    settings.fail_save = false;
    let mut invalid = complete.clone();
    invalid.insert("SearchMods".to_owned(), KEY_TAB);
    assert!(save(&mut settings, &invalid).is_err());
}

#[test]
fn match_key_finds_the_operation_for_a_press() {
    let mut settings = MemorySettings::new();
    assert_eq!(match_key(&settings, KEYS_NONE), None);

    // Defaults match without stored values.
    assert_eq!(
        match_key(&settings, KEY_F5),
        Some("RefreshConflicts".to_owned())
    );
    assert_eq!(match_key(&settings, KEY_ESCAPE), Some("Exit".to_owned()));
    assert_eq!(
        match_key(&settings, KEY_A),
        Some("CreateScripts".to_owned())
    );
    assert_eq!(match_key(&settings, 0x58), None);

    // Stored overrides change the match.
    settings.set(&settings_key("RefreshConflicts"), &KEY_F6.to_string());
    assert_eq!(
        match_key(&settings, KEY_F6),
        Some("RefreshConflicts".to_owned())
    );
    assert_eq!(match_key(&settings, KEY_F5), None);
}
