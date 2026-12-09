//! `AppSettings.cs` — portable settings stored beside the application.
//! Embedded defaults fill missing keys; legacy settings are imported when no
//! portable file exists.
//!
//! The C# embeds `app.config` as the defaults resource; the Rust port embeds
//! the same file with `include_str!`. Typed `Get<T>` reads through
//! `FromStr`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ui_text;

/// `AppSettings.PortableFileName`.
pub const PORTABLE_FILE_NAME: &str = "ScriptMergerRemastered.settings.xml";
/// `AppSettings.DefaultsResourceName`.
pub const DEFAULTS_RESOURCE_NAME: &str = "ScriptMergerRemastered.DefaultSettings";
/// `AppSettings.PriorityToolTipsKey`.
pub const PRIORITY_TOOL_TIPS_KEY: &str = "PrioToolTips";
const LEGACY_PRIORITY_TOOL_TIPS_KEY: &str = "PrioTooltips";

/// The embedded defaults, matching the C# `ScriptMergerRemastered.DefaultSettings`
/// embedded resource.
pub const DEFAULT_SETTINGS: &str = include_str!("../app.config");

/// Errors matching the C# exceptions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppSettingsError {
    /// `InvalidOperationException`: the defaults are missing (impossible
    /// with the embedded resource, kept for completeness).
    MissingDefaults,
    /// `InvalidDataException` messages.
    Invalid(String),
    /// Save failures.
    Save(String),
}

impl std::fmt::Display for AppSettingsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingDefaults => write!(
                formatter,
                "{}",
                ui_text::t(
                    "AppSettings",
                    "The application's default settings are missing."
                )
            ),
            Self::Invalid(message) => write!(formatter, "{message}"),
            Self::Save(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for AppSettingsError {}

/// `AppSettings`.
#[derive(Debug, Clone, Default)]
pub struct AppSettings {
    values: BTreeMap<String, String>,
    file_path: PathBuf,
}

impl AppSettings {
    /// `AppSettings(assemblyPath)`.
    pub fn new(assembly_path: &str) -> Result<Self, AppSettingsError> {
        Self::with_defaults(assembly_path, DEFAULT_SETTINGS)
    }

    /// The constructor with the defaults injected (the embedded resource in
    /// C#).
    pub fn with_defaults(assembly_path: &str, defaults: &str) -> Result<Self, AppSettingsError> {
        if defaults.is_empty() {
            return Err(AppSettingsError::MissingDefaults);
        }

        let directory = Path::new(assembly_path)
            .parent()
            .map(absolute)
            .unwrap_or_else(|| PathBuf::from("."));
        let file_path = directory.join(PORTABLE_FILE_NAME);

        let mut settings = Self {
            values: BTreeMap::new(),
            file_path,
        };
        read_settings(defaults, &mut settings.values)?;

        let saved_path = if settings.file_path.is_file() {
            Some(settings.file_path.clone())
        } else {
            find_legacy_configuration(assembly_path)
        };

        if let Some(saved_path) = saved_path {
            let mut saved = BTreeMap::new();
            let text = std::fs::read_to_string(&saved_path)
                .map_err(|error| AppSettingsError::Invalid(error.to_string()))?;
            read_settings(&text, &mut saved)?;

            // Older settings used a different name for this option.
            let legacy_tool_tips = saved.remove(LEGACY_PRIORITY_TOOL_TIPS_KEY);
            if let Some(choice) = legacy_tool_tips.and_then(|value| value.parse::<i32>().ok()) {
                if (0..=3).contains(&choice) {
                    saved.insert(PRIORITY_TOOL_TIPS_KEY.to_owned(), choice.to_string());
                }
            }

            if saved.contains_key("ConflictListSize") && !saved.contains_key("ConflictListFontSize")
            {
                settings.values.remove("ConflictListFontSize");
            }

            for (key, value) in saved {
                settings.values.insert(key, value);
            }

            if !paths_equal(&saved_path, &settings.file_path) {
                settings.save_to_file()?;
            }
        }

        Ok(settings)
    }

    /// `AppSettings.FilePath`.
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    /// `AppSettings.Set`.
    pub fn set(&mut self, key: &str, value: impl std::fmt::Display) {
        self.values.insert(canonical_key(key), value.to_string());
    }

    /// `AppSettings.Get`.
    pub fn get(&self, key: &str) -> String {
        self.values
            .get(&canonical_key(key))
            .cloned()
            .unwrap_or_default()
    }

    /// `AppSettings.Get<T>` through `FromStr`.
    pub fn get_typed<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.get(key).parse::<T>().ok()
    }

    /// The C# typed `Get<bool>` accepts `True`/`False` in any case; the Rust
    /// `bool::from_str` only accepts lowercase, so the comparison is
    /// case-insensitive here.
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get(key).to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    /// `AppSettings.Save`: the failure surface is returned to the caller;
    /// the C# shows it in the main window once that exists.
    pub fn save(&self) -> Result<(), AppSettingsError> {
        self.save_to_file()
    }

    /// `AppSettings.SaveToFile`: write the complete settings file before
    /// replacing the saved copy.
    pub fn save_to_file(&self) -> Result<(), AppSettingsError> {
        let mut text = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<settings>\n");

        for (key, value) in &self.values {
            text.push_str(&format!(
                "  <add key=\"{}\" value=\"{}\" />\n",
                escape_attribute(key),
                escape_attribute(value)
            ));
        }

        text.push_str("</settings>\n");

        let temporary_path = self.file_path.with_extension(format!(
            "xml.{}.tmp",
            crate::wcc_lite::test_guid().replace('-', "")
        ));

        let result = (|| -> Result<(), String> {
            if let Some(directory) = self.file_path.parent() {
                std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
            }
            std::fs::write(&temporary_path, text.as_bytes()).map_err(|error| error.to_string())?;
            std::fs::copy(&temporary_path, &self.file_path).map_err(|error| error.to_string())?;

            Ok(())
        })();

        let _ = std::fs::remove_file(&temporary_path);

        result.map_err(|error| {
            AppSettingsError::Save(ui_text::format_text(
                "AppSettings",
                "Failed to save settings:\n\n{0}\n\n{1}",
                &[self.file_path.to_string_lossy().into_owned(), error],
            ))
        })
    }

    /// Direct access for tests and diagnostics.
    pub fn contains_key(&self, key: &str) -> bool {
        self.values.contains_key(&canonical_key(key))
    }
}

/// `AppSettings.FindLegacyConfiguration`.
fn find_legacy_configuration(assembly_path: &str) -> Option<PathBuf> {
    let path = Path::new(assembly_path);
    let candidates = [
        PathBuf::from(format!("{assembly_path}.config")),
        path.with_extension("exe").with_added_extension("config"),
    ];

    candidates.into_iter().find(|candidate| candidate.is_file())
}

/// Accepts the portable root or legacy appSettings section. Duplicate keys
/// are rejected; legacy entries without a value are treated as empty.
fn read_settings(
    xml: &str,
    destination: &mut BTreeMap<String, String>,
) -> Result<(), AppSettingsError> {
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    // Root detection and the settings element.
    let mut root_name: Option<String> = None;
    let mut settings_element: Option<String> = None;
    let mut inside_settings = false;
    let mut depth = 0usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                depth += 1;

                if depth == 1 {
                    root_name = Some(name.clone());
                    if name == "configuration" || name == "settings" {
                        // A `settings` root is itself the settings element.
                        inside_settings = name == "settings";
                        settings_element = Some(name);
                    } else {
                        return Err(invalid_settings_file());
                    }
                } else if depth == 2 && name == settings_element_name(root_name.as_deref()) {
                    inside_settings = true;
                }
            }
            Ok(Event::Empty(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                if !inside_settings || name != "add" {
                    continue;
                }

                let mut key: Option<String> = None;
                let mut value: Option<String> = None;
                let root_is_configuration = root_name.as_deref() == Some("configuration");

                for attribute in start.attributes() {
                    let attribute = attribute.map_err(|_| invalid_entry())?;
                    match attribute.key.as_ref() {
                        b"key" => {
                            key = Some(
                                attribute
                                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .map_err(|_| invalid_entry())?
                                    .into_owned(),
                            );
                        }
                        b"value" => {
                            value = Some(
                                attribute
                                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .map_err(|_| invalid_entry())?
                                    .into_owned(),
                            );
                        }
                        _ => {}
                    }
                }

                let key = match key {
                    Some(key) if !key.is_empty() => key,
                    _ => return Err(invalid_entry()),
                };
                let value = match value {
                    Some(value) => value,
                    None if root_is_configuration => String::new(),
                    None => return Err(invalid_entry()),
                };

                if destination.contains_key(&key) {
                    return Err(invalid_entry());
                }
                destination.insert(key, value);
            }
            Ok(Event::End(end)) => {
                depth = depth.saturating_sub(1);
                // Leave the settings section when it closes: a .NET
                // configuration file contains more `<add>` elements in other
                // sections (membership providers), which the C#
                // ConfigurationManager never treats as settings.
                if inside_settings && depth <= 1 {
                    inside_settings = false;
                }
                let _ = end;
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err(invalid_settings_file()),
        }
    }

    if settings_element.is_none() && root_name.is_some() {
        return Err(invalid_settings_file());
    }
    if root_name.is_none() {
        return Err(invalid_settings_file());
    }

    Ok(())
}

fn settings_element_name(root: Option<&str>) -> &'static str {
    match root {
        Some("configuration") => "appSettings",
        _ => "settings",
    }
}

fn invalid_settings_file() -> AppSettingsError {
    AppSettingsError::Invalid(ui_text::t(
        "AppSettings",
        "The settings file does not contain application settings.",
    ))
}

fn invalid_entry() -> AppSettingsError {
    AppSettingsError::Invalid(ui_text::t(
        "AppSettings",
        "The settings file contains an invalid or duplicate setting.",
    ))
}

fn canonical_key(key: &str) -> String {
    if key == LEGACY_PRIORITY_TOOL_TIPS_KEY {
        PRIORITY_TOOL_TIPS_KEY.to_owned()
    } else {
        key.to_owned()
    }
}

fn escape_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|base| base.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

impl crate::workflow_contracts::EngineSettings for AppSettings {
    fn get(&self, key: &str) -> Option<String> {
        if self.contains_key(key) {
            Some(self.get(key))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-settings-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    const DEFAULTS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<configuration>
  <appSettings>
    <add key="GameDirectory" value="" />
    <add key="ReviewEachMerge" value="False" />
    <add key="MergedModName" value="mod0000_MergedFiles" />
    <add key="PrioToolTips" value="3" />
    <add key="ConflictListFontSize" value="12" />
  </appSettings>
</configuration>"#;

    #[test]
    fn defaults_fill_every_key_and_get_reads_them() {
        let root = unique_root("defaults");
        let assembly = root.join("app.exe");
        std::fs::write(&assembly, b"MZ").unwrap();

        let settings = AppSettings::with_defaults(&assembly.to_string_lossy(), DEFAULTS).unwrap();
        assert_eq!(settings.file_path(), &root.join(PORTABLE_FILE_NAME));
        assert_eq!(settings.get("MergedModName"), "mod0000_MergedFiles");
        assert_eq!(settings.get("GameDirectory"), "");
        assert_eq!(settings.get("MissingKey"), "");
        assert_eq!(settings.get_bool("ReviewEachMerge"), Some(false));
        assert_eq!(settings.get_typed::<i32>("ConflictListFontSize"), Some(12));
        assert_eq!(settings.get_typed::<i32>("MergedModName"), None);

        // The legacy key reads the canonical one.
        assert_eq!(settings.get("PrioTooltips"), "3");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn saved_settings_override_defaults_and_round_trip() {
        let root = unique_root("roundtrip");
        let assembly = root.join("app.exe");
        std::fs::write(&assembly, b"MZ").unwrap();

        {
            let mut settings =
                AppSettings::with_defaults(&assembly.to_string_lossy(), DEFAULTS).unwrap();
            settings.set("GameDirectory", "D:\\Games\\TW3");
            settings.set("ReviewEachMerge", true);
            settings.save().unwrap();
        }

        let settings = AppSettings::with_defaults(&assembly.to_string_lossy(), DEFAULTS).unwrap();
        assert_eq!(settings.get("GameDirectory"), "D:\\Games\\TW3");
        assert_eq!(settings.get_bool("ReviewEachMerge"), Some(true));
        assert_eq!(settings.get("MergedModName"), "mod0000_MergedFiles");

        // The file is the portable XML format with sorted keys.
        let text = std::fs::read_to_string(root.join(PORTABLE_FILE_NAME)).unwrap();
        assert!(text.starts_with("<?xml"));
        assert!(text.contains("<settings>"));
        assert!(text.contains("<add key=\"GameDirectory\" value=\"D:\\Games\\TW3\" />"));
        let game_index = text.find("GameDirectory").unwrap();
        let merged_index = text.find("MergedModName").unwrap();
        assert!(game_index < merged_index, "keys are ordered ordinally");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn legacy_configuration_is_imported_and_renamed() {
        let root = unique_root("legacy");
        let assembly = root.join("app.exe");
        std::fs::write(&assembly, b"MZ").unwrap();

        // The legacy .NET app.config next to the executable.
        std::fs::write(
            root.join("app.exe.config"),
            r#"<?xml version="1.0"?>
<configuration>
  <appSettings>
    <add key="GameDirectory" value="E:\Games" />
    <add key="PrioTooltips" value="2" />
    <add key="ConflictListSize" value="14" />
    <add key="IgnoreModNames" />
  </appSettings>
</configuration>"#,
        )
        .unwrap();

        let settings = AppSettings::with_defaults(&assembly.to_string_lossy(), DEFAULTS).unwrap();
        assert_eq!(settings.get("GameDirectory"), "E:\\Games");
        // The legacy tooltip key migrates.
        assert_eq!(settings.get("PrioToolTips"), "2");
        // The ConflictListSize preset without a font size removes the
        // default font size.
        assert!(!settings.contains_key("ConflictListFontSize"));
        // Legacy entries without a value are empty.
        assert_eq!(settings.get("IgnoreModNames"), "");

        // The imported settings are persisted to the portable file.
        assert!(root.join(PORTABLE_FILE_NAME).is_file());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn invalid_settings_files_are_rejected() {
        // A wrong root element.
        let error = read_settings("<wrong/>", &mut BTreeMap::new()).unwrap_err();
        assert!(error
            .to_string()
            .contains("does not contain application settings"));

        // Duplicate keys are rejected.
        let error = read_settings(
            "<settings><add key=\"A\" value=\"1\"/><add key=\"A\" value=\"2\"/></settings>",
            &mut BTreeMap::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("invalid or duplicate setting"));

        // A settings-root entry without a value is rejected (only the
        // legacy configuration root treats it as empty).
        let error = read_settings(
            "<settings><add key=\"A\"/></settings>",
            &mut BTreeMap::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("invalid or duplicate setting"));

        // The configuration root accepts valueless entries.
        let mut values = BTreeMap::new();
        read_settings(
            "<configuration><appSettings><add key=\"A\"/></appSettings></configuration>",
            &mut values,
        )
        .unwrap();
        assert_eq!(values.get("A").map(String::as_str), Some(""));

        // Malformed XML is rejected.
        assert!(read_settings("<settings", &mut BTreeMap::new()).is_err());
    }

    #[test]
    fn special_characters_escape_and_unescape() {
        let root = unique_root("escape");
        let assembly = root.join("app.exe");
        std::fs::write(&assembly, b"MZ").unwrap();

        let mut settings =
            AppSettings::with_defaults(&assembly.to_string_lossy(), DEFAULTS).unwrap();
        settings.set("OddValue", "a&b<c>\"d\"'e'\nf");
        settings.save().unwrap();

        let settings = AppSettings::with_defaults(&assembly.to_string_lossy(), DEFAULTS).unwrap();
        assert_eq!(settings.get("OddValue"), "a&b<c>\"d\"'e'\nf");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
#[test]
fn bom_settings_test() {
    let dir = std::env::temp_dir().join("smr-bom-test");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("ScriptMergerRemastered.settings.xml");
    let xml = "\u{feff}<configuration>\n  <appSettings>\n    <add key=\"GameDirectory\" value=\"C:\\smr-e2e\\game\" />\n    <add key=\"KDiff3Path\" value=\"\" />\n  </appSettings>\n</configuration>\n";
    std::fs::write(&file, xml).unwrap();
    let settings = AppSettings::new(&file.to_string_lossy()).unwrap();
    assert_eq!(
        settings.get("GameDirectory"),
        r"C:\smr-e2e\game",
        "GameDirectory"
    );
    assert_eq!(settings.get("KDiff3Path"), "", "KDiff3Path must stay empty");
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn kdiff3_default_is_empty() {
    let settings = AppSettings::new("/nonexistent/path.settings").unwrap();
    assert_eq!(
        settings.get("KDiff3Path"),
        "",
        "bundled engine replaces kdiff3 default"
    );
}
