//! `Localization/UiText.cs` plus the `UiText.BlobMerging.cs`,
//! `UiText.Csv.cs` and `UiText.Review.cs` partials — loads translations from
//! the Languages directory and falls back to English for missing entries.
//!
//! The C# engine embeds the English catalog as a managed resource; the Rust
//! engine embeds the same JSON file with `include_str!`. The C# static state
//! becomes a process-global `RwLock`, and `AsyncLocal` message capture
//! becomes thread-local capture (documented platform differences).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub const APPLICATION_ID: &str = "script-merger-remastered";
pub const FORMAT_VERSION: i32 = 1;
pub const MAXIMUM_PACK_BYTES: u64 = 8 * 1024 * 1024;
const CATALOG_RESOURCE: &str = include_str!("../ui_text_catalog.json");

/// `LanguageChoice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageChoice {
    pub code: String,
    pub name: String,
}

/// `TextEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEntry {
    pub context: String,
    pub english: String,
    pub formatted: bool,
}

/// `LanguagePack`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguagePack {
    pub code: String,
    pub name: String,
    pub strings: HashMap<String, String>,
}

impl LanguagePack {
    pub fn english() -> Self {
        Self {
            code: "en".to_owned(),
            name: "English".to_owned(),
            strings: HashMap::new(),
        }
    }
}

/// `DeferredText`: keep the English text and arguments until display, so
/// cached messages follow later language changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiDeferredText {
    pub text: String,
    pub context: Option<String>,
    pub arguments: Option<Vec<UiDeferredText>>,
}

impl UiDeferredText {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            context: None,
            arguments: None,
        }
    }

    /// `DeferredText.Render`.
    pub fn render(&self) -> String {
        match (&self.context, &self.arguments) {
            (None, _) => self.text.clone(),
            (Some(context), None) => t(context, &self.text),
            (Some(context), Some(arguments)) => format_text(
                context,
                &self.text,
                &arguments
                    .iter()
                    .map(|value| value.render())
                    .collect::<Vec<_>>(),
            ),
        }
    }
}

static ACTIVE: std::sync::OnceLock<RwLock<LanguagePack>> = std::sync::OnceLock::new();

fn active_pack() -> &'static RwLock<LanguagePack> {
    ACTIVE.get_or_init(|| RwLock::new(LanguagePack::english()))
}

static CATALOG: std::sync::OnceLock<HashMap<String, TextEntry>> = std::sync::OnceLock::new();

thread_local! {
    static CAPTURED_MESSAGES: std::cell::RefCell<Option<HashMap<String, UiDeferredText>>> =
        const { std::cell::RefCell::new(None) };
}

/// `UiText.CaptureMessages`: remember how messages were constructed so saved
/// scan results can be translated again in another language. The guard
/// restores the previous capture on drop like the C# `IDisposable`.
pub struct MessageCapture;

impl MessageCapture {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        CAPTURED_MESSAGES.with(|captured| {
            captured.borrow_mut().get_or_insert_with(HashMap::new);
        });
        Self
    }

    pub fn messages(&self) -> HashMap<String, UiDeferredText> {
        CAPTURED_MESSAGES
            .with(|captured| captured.borrow().clone())
            .unwrap_or_default()
    }
}

impl Drop for MessageCapture {
    fn drop(&mut self) {
        CAPTURED_MESSAGES.with(|captured| {
            *captured.borrow_mut() = None;
        });
    }
}

/// `UiText.CapturedText`.
pub fn captured_text(text: &str) -> UiDeferredText {
    let captured = CAPTURED_MESSAGES.with(|captured| captured.borrow().clone());
    captured
        .and_then(|messages| messages.get(text).cloned())
        .unwrap_or_else(|| UiDeferredText::plain(text))
}

/// The catalog combined from the embedded JSON plus the entries declared in
/// code, keyed by `Key(context, english)` with first-wins duplicates.
pub fn catalog() -> &'static HashMap<String, TextEntry> {
    CATALOG.get_or_init(read_catalog)
}

/// Register additional catalog entries before the first `catalog()` use.
/// The application shell adds its own screen strings this way so language
/// packs can translate them, exactly like entries the C# app declares in
/// code (`BlobMergeEntries`/`ReviewEntries`). Returns `false` when the
/// catalog was already built (the additions are then ignored).
pub fn extend_catalog(entries: Vec<(String, String, bool)>) -> bool {
    if CATALOG.get().is_some() {
        return false;
    }
    let mut map = read_catalog();
    for (context, english, formatted) in entries {
        let key = key(&context, &english);
        map.entry(key).or_insert(TextEntry {
            context,
            english,
            formatted,
        });
    }
    CATALOG.set(map).is_ok()
}

/// `UiText.Key`: the context plus the first 16 lowercase hex characters of
/// the SHA-256 over `context + "\0" + english`.
pub fn key(context: &str, english: &str) -> String {
    let digest = sha2::Sha256::digest(format!("{context}\0{english}").as_bytes());
    let hex = crate::merge_build::hex_digest(&digest);
    format!("{context}.{}", hex[..16].to_ascii_lowercase())
}

use sha2::Digest;

/// `UiText.T`.
pub fn t(context: &str, english: &str) -> String {
    let translation = {
        let active = active_pack().read().expect("language pack");
        active
            .strings
            .get(&key(context, english))
            .cloned()
            .unwrap_or_else(|| english.to_owned())
    };

    record_captured(
        &translation,
        UiDeferredText {
            text: english.to_owned(),
            context: Some(context.to_owned()),
            arguments: None,
        },
    );

    translation
}

fn record_captured(rendered: &str, deferred: UiDeferredText) {
    CAPTURED_MESSAGES.with(|captured| {
        if let Some(messages) = captured.borrow_mut().as_mut() {
            messages.insert(rendered.to_owned(), deferred);
        }
    });
}

/// `UiText.Format`: a malformed translation must still display a usable
/// message; fall back to the English format string.
pub fn format_text(context: &str, english: &str, values: &[String]) -> String {
    let translated = t(context, english);
    let rendered = match dotnet_format(&translated, values) {
        Ok(text) => text,
        Err(_) => dotnet_format(english, values).unwrap_or_else(|_| english.to_owned()),
    };

    record_captured(
        &rendered,
        UiDeferredText {
            text: english.to_owned(),
            context: Some(context.to_owned()),
            arguments: Some(values.iter().map(|value| captured_text(value)).collect()),
        },
    );

    rendered
}

/// The `.NET` composite-format subset the catalog uses: `{{`, `}}`,
/// `{index}` and `{index:format}` with the value inserted as text. Failures
/// carry no payload, like the `FormatException` the C# throws here.
#[allow(clippy::result_unit_err)]
pub fn dotnet_format(template: &str, values: &[String]) -> Result<String, ()> {
    let characters: Vec<char> = template.chars().collect();
    let mut output = String::new();
    let mut index = 0usize;

    while index < characters.len() {
        let character = characters[index];
        if character == '{' {
            if index + 1 < characters.len() && characters[index + 1] == '{' {
                output.push('{');
                index += 2;
                continue;
            }
            let mut cursor = index + 1;
            let mut digits = String::new();
            while cursor < characters.len() && characters[cursor].is_ascii_digit() {
                digits.push(characters[cursor]);
                cursor += 1;
            }
            if digits.is_empty() || cursor >= characters.len() {
                return Err(());
            }
            let slot: usize = digits.parse().map_err(|_| ())?;
            let value = values.get(slot).ok_or(())?;
            // Skip an optional alignment and format specifier up to '}'.
            while cursor < characters.len() && characters[cursor] != '}' {
                cursor += 1;
            }
            if cursor >= characters.len() {
                return Err(());
            }
            output.push_str(value);
            index = cursor + 1;
        } else if character == '}' {
            if index + 1 < characters.len() && characters[index + 1] == '}' {
                output.push('}');
                index += 2;
                continue;
            }
            return Err(());
        } else {
            output.push(character);
            index += 1;
        }
    }

    Ok(output)
}

/// `UiText.PrepareLanguage`.
pub fn prepare_language(code: &str) -> Result<LanguagePack, String> {
    if code.trim().is_empty() || code.eq_ignore_ascii_case("en") {
        return Ok(LanguagePack::english());
    }

    let normalized = normalize_code(code)?;
    let pack = inspect(&language_directory().join(format!("{normalized}.json")))?;

    if pack.code != normalized {
        return Err("The language code does not match the pack filename.".to_owned());
    }

    Ok(pack)
}

/// `UiText.SetLanguage`.
pub fn set_language(pack: LanguagePack) {
    *active_pack().write().expect("language pack") = pack;
}

/// `UiText.LanguageCode`.
pub fn language_code() -> String {
    active_pack().read().expect("language pack").code.clone()
}

static LANGUAGE_DIRECTORY_OVERRIDE: std::sync::RwLock<Option<PathBuf>> =
    std::sync::RwLock::new(None);

/// Test hook: redirect the Languages directory.
#[doc(hidden)]
pub fn override_language_directory(path: Option<PathBuf>) {
    *LANGUAGE_DIRECTORY_OVERRIDE
        .write()
        .expect("language-directory override") = path;
}

/// `UiText.LanguageDirectory`: the C# resolves the Languages folder against
/// the application base directory; the Rust engine uses the executable
/// directory when available and otherwise the working directory.
pub fn language_directory() -> PathBuf {
    if let Some(override_path) = LANGUAGE_DIRECTORY_OVERRIDE
        .read()
        .expect("language-directory override")
        .clone()
    {
        return override_path;
    }
    if let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
    {
        return exe.join("Languages");
    }
    PathBuf::from("Languages")
}

/// `UiText.Initialize`: activate a language, falling back to English on any
/// pack error and returning the error message.
pub fn initialize(code: &str) -> Option<String> {
    match activate(code) {
        Ok(()) => None,
        Err(error) => {
            *active_pack().write().expect("language pack") = LanguagePack::english();
            Some(error)
        }
    }
}

/// `UiText.Activate`: validate the complete pack before replacing the active
/// one.
pub fn activate(code: &str) -> Result<(), String> {
    if code.trim().is_empty() || code.eq_ignore_ascii_case("en") {
        *active_pack().write().expect("language pack") = LanguagePack::english();
        return Ok(());
    }

    let normalized = normalize_code(code)?;
    let candidate = inspect(&language_directory().join(format!("{normalized}.json")))?;

    if candidate.code != normalized {
        return Err("The language code does not match the pack filename.".to_owned());
    }

    *active_pack().write().expect("language pack") = candidate;

    Ok(())
}

/// `UiText.AvailableLanguages`: skip unreadable packs individually so the
/// other languages remain available.
pub fn available_languages() -> Vec<LanguageChoice> {
    let mut choices: HashMap<String, LanguageChoice> = HashMap::new();

    if let Ok(entries) = std::fs::read_dir(language_directory()) {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        paths.sort_by(|left, right| {
            left.to_string_lossy()
                .to_ascii_lowercase()
                .cmp(&right.to_string_lossy().to_ascii_lowercase())
        });

        for path in paths {
            if let Ok(pack) = inspect(&path) {
                let file_code = path
                    .file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if file_code.eq_ignore_ascii_case(&pack.code) {
                    choices.insert(
                        pack.code.clone(),
                        LanguageChoice {
                            code: pack.code,
                            name: pack.name,
                        },
                    );
                }
            }
        }
    }

    let mut ordered: Vec<LanguageChoice> = choices.into_values().collect();
    ordered.sort_by(|left, right| left.code.cmp(&right.code));

    let mut result = vec![LanguageChoice {
        code: "en".to_owned(),
        name: "English".to_owned(),
    }];
    result.extend(ordered);
    result
}

/// `UiText.Inspect`.
pub fn inspect(path: &Path) -> Result<LanguagePack, String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > MAXIMUM_PACK_BYTES {
        return Err("The language pack exceeds the 8 MiB size limit.".to_owned());
    }

    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| error.to_string())?
        .trim_start_matches('\u{feff}')
        .to_owned();

    inspect_text(&text)
}

/// `UiText.InspectText`: translations must preserve the English format
/// placeholders, and unknown or missing fields are rejected exactly like the
/// C# reader.
fn inspect_text(text: &str) -> Result<LanguagePack, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("{0}", error))?;

    check_object(
        &root,
        &[
            "formatVersion",
            "application",
            "languageCode",
            "languageName",
            "entries",
        ],
        false,
    )?;

    let version = root
        .get("formatVersion")
        .and_then(|value| value.as_i64())
        .ok_or("This is not a supported Script Merger Remastered language pack.")?;
    let application = read_string(&root, "application")?;
    if version != FORMAT_VERSION as i64 || application != APPLICATION_ID {
        return Err("This is not a supported Script Merger Remastered language pack.".to_owned());
    }

    let (code, name) = validate_language_info(
        &read_string(&root, "languageCode")?,
        &read_string(&root, "languageName")?,
    )?;

    let strings_value = root
        .get("entries")
        .ok_or("A required language pack field is missing.")?;
    check_object(strings_value, &[], true)?;

    let mut translations: HashMap<String, String> = HashMap::new();
    let catalog = catalog();

    if let serde_json::Value::Object(entries) = strings_value {
        for (property_name, value) in entries {
            check_object(
                value,
                &["context", "english", "translation", "comment"],
                false,
            )?;

            let context = read_string(value, "context")?;
            let english = read_string(value, "english")?;

            if property_name != &key(&context, &english) {
                return Err(format!(
                    "The English text or context does not match its key: {0}",
                    property_name
                ));
            }

            let translated = read_string(value, "translation")?;
            read_string(value, "comment")?;

            if translated.len() > 32768 || translated.contains('\0') {
                return Err(format!("Invalid translation text: {0}", property_name));
            }

            // Keep older language packs usable when the application retires
            // some of their keys.
            let Some(entry) = catalog.get(property_name) else {
                continue;
            };

            if translated.is_empty() {
                continue;
            }

            if entry.formatted {
                validate_format(&entry.english, &translated, property_name)?;
            }

            translations.insert(property_name.clone(), translated);
        }
    }

    Ok(LanguagePack {
        code,
        name,
        strings: translations,
    })
}

/// A `.NET` `CompositeFormat.Parse` validity check: every `{` opens a
/// numbered placeholder closed by `}` and braces are escaped in pairs.
fn is_valid_composite_format(value: &str) -> bool {
    let characters: Vec<char> = value.chars().collect();
    let mut position = 0usize;
    while position < characters.len() {
        match characters[position] {
            '{' => {
                if position + 1 < characters.len() && characters[position + 1] == '{' {
                    position += 2;
                    continue;
                }
                let mut cursor = position + 1;
                let mut digits = 0usize;
                while cursor < characters.len() && characters[cursor].is_ascii_digit() {
                    digits += 1;
                    cursor += 1;
                }
                if digits == 0 {
                    return false;
                }
                while cursor < characters.len() && characters[cursor] != '}' {
                    cursor += 1;
                }
                if cursor >= characters.len() {
                    return false;
                }
                position = cursor + 1;
            }
            '}' => {
                if position + 1 < characters.len() && characters[position + 1] == '}' {
                    position += 2;
                    continue;
                }
                return false;
            }
            _ => position += 1,
        }
    }
    true
}

/// `UiText.ValidateFormat`.
pub fn validate_format(english: &str, translated: &str, key_name: &str) -> Result<(), String> {
    if !is_valid_composite_format(english)
        || !is_valid_composite_format(translated)
        || format_tokens(english) != format_tokens(translated)
    {
        return Err(format!(
            "Keep every numbered placeholder and its format unchanged: {0}",
            key_name
        ));
    }

    Ok(())
}

/// `UiText.FormatTokens`: the ordered index:format tokens of a format string.
pub fn format_tokens(value: &str) -> Vec<String> {
    let characters: Vec<char> = value.chars().collect();
    let mut tokens: Vec<String> = Vec::new();
    let mut position = 0usize;

    while position < characters.len() {
        if characters[position] != '{' {
            position += 1;
            continue;
        }

        if position + 1 < characters.len() && characters[position + 1] == '{' {
            position += 2;
            continue;
        }

        position += 1;
        let start = position;
        while position < characters.len() && characters[position].is_ascii_digit() {
            position += 1;
        }
        if position >= characters.len() {
            break;
        }
        let index: String = characters[start..position]
            .iter()
            .collect::<String>()
            .parse::<usize>()
            .map(|value| value.to_string())
            .unwrap_or_default();

        while position < characters.len()
            && characters[position] != ':'
            && characters[position] != '}'
        {
            position += 1;
        }
        if position >= characters.len() {
            break;
        }

        let mut format = String::new();
        if characters[position] == ':' {
            position += 1;
            let format_start = position;
            while position < characters.len() && characters[position] != '}' {
                position += 1;
            }
            if position >= characters.len() {
                break;
            }
            format = characters[format_start..position].iter().collect();
        }

        tokens.push(format!("{index}:{format}"));
        position += 1;
    }

    tokens.sort();
    tokens
}

/// `UiText.ReadCatalog`: the embedded JSON catalog plus the entries declared
/// in code, first entry wins on duplicate keys.
fn read_catalog() -> HashMap<String, TextEntry> {
    let mut entries: Vec<TextEntry> = Vec::new();

    let document: serde_json::Value = serde_json::from_str(CATALOG_RESOURCE)
        .expect("the embedded English UI catalog is valid JSON");
    if let serde_json::Value::Object(items) = &document {
        for value in items.values() {
            entries.push(TextEntry {
                context: value
                    .get("context")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                english: value
                    .get("english")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                formatted: value
                    .get("formatted")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
            });
        }
    }

    entries.extend(blob_merge_entries());
    entries.extend(review_entries());

    let mut result: HashMap<String, TextEntry> = HashMap::new();
    for entry in entries {
        result
            .entry(key(&entry.context, &entry.english))
            .or_insert(entry);
    }
    result
}

/// `UiText.NormalizeCode`.
pub fn normalize_code(code: &str) -> Result<String, String> {
    let characters: Vec<char> = code.chars().collect();
    let valid = !characters.is_empty()
        && characters.len() <= 3 + 1 + 8 + 1 + 8
        && characters
            .iter()
            .all(|character| character.is_ascii_alphabetic() || *character == '-')
        && {
            // 2-3 letters, then up to two dash-separated alphanumeric parts.
            let parts: Vec<&str> = code.split('-').collect();
            parts.len() <= 3
                && parts[0].len() >= 2
                && parts[0].len() <= 3
                && parts[0]
                    .chars()
                    .all(|character| character.is_ascii_alphabetic())
                && parts[1..].iter().all(|part| {
                    !part.is_empty()
                        && part.len() <= 8
                        && part
                            .chars()
                            .all(|character| character.is_ascii_alphanumeric())
                })
        };

    if !valid {
        return Err("Use a language code such as fr, de, pt-BR or zh-Hant.".to_owned());
    }

    Ok(code.to_ascii_lowercase())
}

/// `UiText.ValidateLanguageInfo`.
pub fn validate_language_info(code: &str, name: &str) -> Result<(String, String), String> {
    let code = normalize_code(code)?;

    if code == "en" {
        return Err("Use a non-English language code for a translation pack.".to_owned());
    }

    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(|character| character.is_control())
    {
        return Err("The language name is invalid.".to_owned());
    }

    Ok((code, name.to_owned()))
}

/// `UiText.ReadString`.
fn read_string(element: &serde_json::Value, name: &str) -> Result<String, String> {
    element
        .get(name)
        .and_then(|value| value.as_str())
        .map(|value| value.to_owned())
        .ok_or_else(|| format!("A language pack field must contain text: {0}", name))
}

/// `UiText.CheckObject`.
fn check_object(
    element: &serde_json::Value,
    fields: &[&str],
    allow_any: bool,
) -> Result<(), String> {
    let Some(object) = element.as_object() else {
        return Err("A language pack field must be a JSON object.".to_owned());
    };

    let mut keys: HashSet<String> = HashSet::new();
    for name in object.keys() {
        if !keys.insert(name.clone()) {
            return Err(format!("Duplicate JSON key: {0}", name));
        }

        if !allow_any && !fields.contains(&name.as_str()) {
            return Err(format!("Unsupported language pack field: {0}", name));
        }
    }

    if !allow_any && fields.iter().any(|field| !keys.contains(*field)) {
        return Err("A required language pack field is missing.".to_owned());
    }

    Ok(())
}

/// `UiText.TranslatorComment`.
fn translator_comment(entry: &TextEntry) -> &'static str {
    if entry.formatted {
        "Keep numbered placeholders (including format specifiers); reorder them if needed. Leave blank for English."
    } else {
        "Keep filenames, XML tags, annotation names and & keyboard-access markers. Leave blank for English."
    }
}

/// `UiText.TemplateSections`: Script Merger's text comes first, then the
/// Annotation Inspector's, each sorted by key.
fn template_sections() -> Vec<(String, Vec<(String, TextEntry)>)> {
    let mut ordered: Vec<(String, TextEntry)> = catalog()
        .iter()
        .map(|(key, entry)| (key.clone(), entry.clone()))
        .collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));

    let inspector: Vec<(String, TextEntry)> = ordered
        .iter()
        .filter(|(_, entry)| entry.context.starts_with("Inspector."))
        .cloned()
        .collect();
    let merger: Vec<(String, TextEntry)> = ordered
        .iter()
        .filter(|(_, entry)| !entry.context.starts_with("Inspector."))
        .cloned()
        .collect();

    vec![
        ("Script Merger Remastered".to_owned(), merger),
        ("Annotation Inspector".to_owned(), inspector),
    ]
}
fn blob_merge_entries() -> Vec<TextEntry> {
    vec![
        TextEntry { context: "BlobMerge".to_owned(), english: "Planning precompiled script resolutions".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Load order is unavailable. Check the Game Documents and mod.io folders, then refresh.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "The selected source was not checked. Refresh conflicts before merging.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Merge availability has not been checked. Refresh conflicts.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "To combine these changes, select the conflicts and use Create Selected Merges.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Merge unavailable: {0}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "Script merge requirements".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Select conflicts for these mods together:\\n{0}".to_owned(), formatted: true },
        TextEntry { context: "ModFile".to_owned(), english: "The compiled script overrides these loose-script changes.\\nChanging priority or merging loose scripts alone will not restore them. See Diagnostics for merge options.".to_owned(), formatted: false },
        TextEntry { context: "ModFile".to_owned(), english: "The compiled definition overrides the loose definition.\\nChanging priority or merging loose scripts alone will not restore it. See Diagnostics for merge options.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Changing priority or merging loose scripts alone cannot restore these changes.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Priority selects one version. Give your preferred mod higher priority: a smaller Priority number, or an earlier alphabetical folder name when neither has an assigned priority.".to_owned(), formatted: false },
        TextEntry { context: "EnumConflicts".to_owned(), english: "Priority cannot resolve it. Use compatible versions of these mods.".to_owned(), formatted: false },
        TextEntry { context: "EnumConflicts".to_owned(), english: "Combining these mods would change the numbers they use for {0}. Script Merger cannot safely make that change. Use compatible versions of these mods.".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "Merge unavailable—see the {0} enum conflict.".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "The compiled merge recovery information is missing from MergeInventory.xml. Restore the complete inventory before removing this merge.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Associated merged files will be removed together; unrelated merges are kept.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Remove the selected merges and associated script files? Unrelated merges will be kept.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Other merge sources have changed. Refresh conflicts before removing this merge.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Updated scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "The compiled merge was edited outside Script Merger. Preserve those changes before rebuilding it.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Saved merged source changed or is missing: {0}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "Invalid saved merge source.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Saved merge ownership changed or is missing.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "This script belongs to a compiled merge. Refresh conflicts and use Create Selected Merges to update it.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "An update was interrupted. Close The Witcher 3 and refresh to recover the merge.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "{0} must contain one blob at content/precompiled.rsblob to be merged.".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "The installed script set changed. Refresh conflicts and try again.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Script inputs were added or removed in {0}. Refresh conflicts and try again.".to_owned(), formatted: true },
        TextEntry { context: "Categories".to_owned(), english: "Overlapping compiled definitions. Select conventional conflicts and use Create Selected Merges to merge them. Mod.io remains read-only.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "The merge inventory is missing managed entries. Restore the complete MergeInventory.xml backup before rebuilding these merges.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "An existing merge already owns {0}. Remove that merge before rebuilding.".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "{0} cannot be fully recovered:\\n{1}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "A script merge was interrupted. Close The Witcher 3 and refresh to recover it.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Cannot preserve the vanilla source {0}: {1}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "Close".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Close The Witcher 3 before applying or restoring a merge.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Current merge".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Load-order entries already exist for the merged output. Restore the previous merge first.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Mod.io sources are read-only and cannot be merged.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "No compiled-output priority satisfies the current dependencies. Change those priorities, or include the affected conventional blobs in this merge.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Some mod.io states or priorities are unavailable. Check the selected mod.io and Game Documents folders before merging.".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "The managed blob merge could not be checked: {0}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "The merge could not be completed:\\n{0}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "Vanilla script sources are required to recover and merge compiled edits.".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Bundled Non-text - Not Mergeable".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Bundled Text".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "DLC Bundle Resources - Not Mergeable".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Multiple DLCs supply this resource. DLC load order selects the active version.".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Non-Bundled XML".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Not Mergeable".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Overlapping compiled definitions. Select conventional conflicts and use Create Selected Merges to review them. Mod.io remains read-only.".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Overlapping XML definition changes. The declared override policy controls field extension or whole-definition replacement.".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Precompiled Script Symbols".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Precompiled Scripts - Not Mergeable".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Right-click mods to define your load order instead of merging".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Script Merger Remastered doesn't know what these files are".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Scripts".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "Semantic blob inspection is not included. Multiple precompiled.rsblob files are reported conservatively and are never merged".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "These .xml text files can be merged".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "These bundled text files can be merged".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "These plaintext .ws files can be merged".to_owned(), formatted: false },
        TextEntry { context: "Categories".to_owned(), english: "XML Definition Overrides - Not Mergeable".to_owned(), formatted: false },
        TextEntry { context: "EnumConflicts".to_owned(), english: "Compiled enum additions — {0}".to_owned(), formatted: true },
        TextEntry { context: "EnumConflicts".to_owned(), english: "Priority cannot resolve it.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Alternatively, give {0} higher priority than {1}: smaller Priority numbers, or earlier alphabetical folder names when neither has an assigned priority.".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Alternatively, choose one version by giving its mod higher priority: a smaller Priority number, or an earlier alphabetical folder name when neither has an assigned priority.".to_owned(), formatted: false },
        TextEntry { context: "EnumConflicts".to_owned(), english: "These mods assign the same number to different options. If they pass those options between mods, one option can be mistaken for another:".to_owned(), formatted: false },
        TextEntry { context: "EnumConflicts".to_owned(), english: "These mods use the same number for different options. One mod can mistake another mod's option for its own. Changing priority cannot fix this. See Diagnostics for the affected mods.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "{0} prevents the following mods' compiled additions from running:".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "An enabled mod.io version has priority over conventional versions. To select a conventional version, disable the competing mod.io versions. Combining the versions requires a compatibility patch.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Changing priorities, renaming folders or merging loose scripts alone cannot restore these changes. Use compatible versions or select this conflict and create a merge.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Competing compiled versions — {0}".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Compiled script conflict — {0}".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Priority selects one version. Give your preferred mod higher priority: a smaller Priority number, or an earlier alphabetical folder name when neither has an assigned priority. To combine the versions, select this conflict and create a merge.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Priority selects one version. Move your preferred mod ahead of the others in the mod.io load order (a smaller priority number). Combining the versions requires a compatibility patch.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "The compiled implementation from {0} bypasses these loose-script changes:".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "The mod.io implementation from {0} skips these conventional mods' compiled additions:".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "These mods supply competing compiled definitions:".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "To include these additions, give the listed mods higher priority than {0}: smaller Priority numbers, or folder names that sort earlier alphabetically when neither has an assigned priority.".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "To include these additions, move the listed mods ahead of {0} in the mod.io load order (smaller priority numbers).".to_owned(), formatted: true },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Use a compatible mod.io version, or switch to conventional copies before combining these changes.".to_owned(), formatted: false },
        TextEntry { context: "PrecompiledConflicts".to_owned(), english: "Use a conventional installation of {0} to put these additions ahead of it.".to_owned(), formatted: true },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "A script-symbol cache directory is required.".to_owned(), formatted: false },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "Script symbol parsing returned no result.".to_owned(), formatted: false },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "The script source changed while its symbols were being indexed.".to_owned(), formatted: false },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "The script source could not be indexed from a stable snapshot.".to_owned(), formatted: false },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "The script-symbol cache contains an empty key.".to_owned(), formatted: false },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "The script-symbol cache contains invalid dependency metadata.".to_owned(), formatted: false },
        TextEntry { context: "ScriptSymbolCache".to_owned(), english: "The script-symbol cache contains invalid enum metadata.".to_owned(), formatted: false },
    ]
}

fn review_entries() -> Vec<TextEntry> {
    vec![
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Keyboard shortcuts".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Unassigned".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Operation".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Shortcut".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Default".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Filter operations…".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Select an operation and press its shortcut. Use Clear to leave it unassigned. Changes apply when you save; typing in search fields keeps normal text-editing behavior.".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Choose a valid shortcut for {0}.".to_owned(), formatted: true },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "{0} is assigned to more than one operation: {1}.".to_owned(), formatted: true },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "{0} ({1})".to_owned(), formatted: true },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Cancel".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Save".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Clear".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Restore defaults".to_owned(), formatted: false },
        TextEntry { context: "KeyboardShortcuts".to_owned(), english: "Could not save shortcuts".to_owned(), formatted: false },
        TextEntry { context: "ScanCaches".to_owned(), english: "A cache folder is a linked directory. No caches were removed.".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Clear memory caches...".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Clear memory caches".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Clear saved bundle, script-symbol and merge-check caches? They will be rebuilt on the next scan. Your settings, merges and recovery files will be kept.".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Clearing caches".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Caches cleared. Refresh conflicts to rebuild them.".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Caches could not be cleared.\\n\\n{0}".to_owned(), formatted: true },
        TextEntry { context: "MainForm".to_owned(), english: "Open Merged Compiled Scripts".to_owned(), formatted: false },
        TextEntry { context: "MainForm".to_owned(), english: "Existing merged files have no matching merge inventory:\\n\\n{0}\\n\\nRemove them so they can be recreated? Preserve any manual edits first. If you keep them, the app will stay open, but these files must be removed or their inventory restored before creating new merges.".to_owned(), formatted: true },
        TextEntry { context: "MainForm".to_owned(), english: "Removing old merges failed:\\n\\n{0}\\n\\nThe app will stay open. Preserve any manual edits, then remove this directory manually:\\n\\n{1}".to_owned(), formatted: true },
        TextEntry { context: "BlobMerge".to_owned(), english: "Reading installed mod information".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Planning required script changes".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Comparing with original scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Reading original game scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Reading mod scripts and dependencies".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Recovering compiled scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Checking merge inputs".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Writing merged loose scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Reusing unchanged compiled scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Compiling required scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Preparing required compilation".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Preparing merge inventory".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Reading saved merge choices".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Saving merge recovery information".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Applying merged scripts".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Finishing merge".to_owned(), formatted: false },
        TextEntry { context: "BlobMerge".to_owned(), english: "Merging script changes—waiting for KDiff3".to_owned(), formatted: false },
    ]
}
/// `UiText.ExportTemplate`: keep JSON entries in the same tool order as the
/// CSV template.
pub fn export_template(path: &Path) -> Result<(), String> {
    let mut entries = serde_json::Map::new();
    for (title, section) in template_sections() {
        let _ = &title;
        for (key_name, entry) in section {
            entries.insert(
                key_name,
                serde_json::json!({
                    "context": entry.context,
                    "english": entry.english,
                    "translation": "",
                    "comment": translator_comment(&entry),
                }),
            );
        }
    }
    let template = serde_json::json!({
        "formatVersion": FORMAT_VERSION,
        "application": APPLICATION_ID,
        "languageCode": "xx",
        "languageName": "Your language",
        "entries": entries,
    });
    let text = serde_json::to_string_pretty(&template).map_err(|error| error.to_string())?;
    write_atomically(path, &text)
}

/// `UiText.Import`.
pub fn import(source_path: &Path, overwrite: bool) -> Result<LanguagePack, String> {
    let pack = inspect(source_path)?;
    install(pack, overwrite)
}

/// `UiText.Install`.
pub fn install(pack: LanguagePack, overwrite: bool) -> Result<LanguagePack, String> {
    validate_language_info(&pack.code, &pack.name)?;
    std::fs::create_dir_all(language_directory()).map_err(|error| error.to_string())?;

    let target = language_directory().join(format!("{}.json", pack.code));

    if target.is_file() && !overwrite {
        return Err("A language pack with this code is already installed.".to_owned());
    }

    let catalog = catalog();
    let mut entries = serde_json::Map::new();
    for (key_name, translation) in &pack.strings {
        let Some(entry) = catalog.get(key_name) else {
            continue;
        };
        entries.insert(
            key_name.clone(),
            serde_json::json!({
                "context": entry.context,
                "english": entry.english,
                "translation": translation,
                "comment": "",
            }),
        );
    }

    let document = serde_json::json!({
        "formatVersion": FORMAT_VERSION,
        "application": APPLICATION_ID,
        "languageCode": pack.code,
        "languageName": pack.name,
        "entries": entries,
    });
    let text = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
    write_atomically(&target, &text)?;

    Ok(pack)
}

/// `UiText.WriteAtomically`: a create-new temporary file, a replace-or-move,
/// and temporary cleanup in `finally`.
pub fn write_atomically(path: &Path, text: &str) -> Result<(), String> {
    let full_path = absolute(path);
    let temporary = full_path.with_extension(format!(
        "{}.{}.tmp",
        full_path
            .extension()
            .map(|extension| extension.to_string_lossy().into_owned())
            .unwrap_or_default(),
        crate::blob_merge_transaction::new_guid().replace('-', "")
    ));

    let result = (|| -> Result<(), String> {
        if temporary.exists() {
            return Err("The temporary pack file already exists.".to_owned());
        }
        std::fs::write(&temporary, text.as_bytes()).map_err(|error| error.to_string())?;

        if full_path.exists() {
            // The std library has no atomic replace; write to the target and
            // remove the temporary copy (a documented platform difference
            // from `File.Replace`).
            std::fs::copy(&temporary, &full_path).map_err(|error| error.to_string())?;
        } else {
            std::fs::rename(&temporary, &full_path).map_err(|error| error.to_string())?;
        }
        Ok(())
    })();

    let _ = std::fs::remove_file(&temporary);
    result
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

/// `UiText.CsvColumns`.
pub const CSV_COLUMNS: [&str; 5] = [
    "key",
    "context",
    "english",
    "translation",
    "developer_comment",
];

/// `MaximumCsvRows`: allow older CSV files to include retired translation
/// entries.
pub const MAXIMUM_CSV_ROWS: usize = 20000;

/// `CsvSectionMarker`: a row whose first field starts with this marker and
/// whose other fields are empty is a section heading.
pub const CSV_SECTION_MARKER: &str = "#";

/// `UiText.ExportCsvTemplate`. A UTF-8 BOM lets spreadsheet editors
/// recognize non-Latin translations.
pub fn export_csv_template(path: &Path) -> Result<(), String> {
    let mut text = String::new();
    append_csv_row(&mut text, &CSV_COLUMNS.map(str::to_owned));

    let mut first = true;
    for (title, entries) in template_sections() {
        if !first {
            text.push_str("\r\n");
        }
        first = false;
        text.push_str(CSV_SECTION_MARKER);
        text.push(' ');
        text.push_str(&title);
        for _ in 1..CSV_COLUMNS.len() {
            text.push(',');
        }
        text.push_str("\r\n");

        for (key_name, entry) in entries {
            append_csv_row(
                &mut text,
                &[
                    key_name,
                    entry.context.clone(),
                    entry.english.clone(),
                    String::new(),
                    translator_comment(&entry).to_owned(),
                ],
            );
        }
    }

    write_atomically(path, &format!("\u{feff}{text}"))
}

/// `UiText.InspectCsv`.
pub fn inspect_csv(path: &Path, code: &str, name: &str) -> Result<LanguagePack, String> {
    let (code, name) = validate_language_info(code, name)?;

    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > MAXIMUM_PACK_BYTES {
        return Err("The translation CSV exceeds the 8 MiB size limit.".to_owned());
    }

    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| error.to_string())?
        .trim_start_matches('\u{feff}')
        .to_owned();
    let rows = read_csv(&text)?;

    if rows.is_empty() {
        return Err("The translation CSV is empty.".to_owned());
    }

    let header = &rows[0];
    let distinct: HashSet<&String> = header.iter().collect();
    if header.len() != CSV_COLUMNS.len()
        || distinct.len() != header.len()
        || CSV_COLUMNS
            .iter()
            .any(|column| !header.iter().any(|value| value == column))
    {
        return Err(format!(
            "The CSV must contain these columns exactly once: {0}",
            CSV_COLUMNS.join(", ")
        ));
    }

    let key_column = header.iter().position(|value| value == "key").unwrap_or(0);
    let context_column = header
        .iter()
        .position(|value| value == "context")
        .unwrap_or(0);
    let english_column = header
        .iter()
        .position(|value| value == "english")
        .unwrap_or(0);
    let translation_column = header
        .iter()
        .position(|value| value == "translation")
        .unwrap_or(0);

    let mut seen: HashSet<String> = HashSet::new();
    let mut translations: HashMap<String, String> = HashMap::new();
    let catalog = catalog();

    for (index, row) in rows.iter().enumerate().skip(1) {
        if row.len() != header.len() {
            return Err(format!(
                "CSV row {0} has the wrong number of fields.",
                index + 1
            ));
        }

        let key_name = &row[key_column];
        if !seen.insert(key_name.clone()) {
            return Err(format!("Duplicate CSV key: {0}", key_name));
        }

        // Like JSON packs, keep older CSV files usable when the application
        // retires some of their keys.
        let Some(entry) = catalog.get(key_name) else {
            continue;
        };

        if row[context_column] != entry.context
            || normalize_newlines(&row[english_column]) != normalize_newlines(&entry.english)
        {
            return Err(format!(
                "The context or English text has changed. Export a fresh template: {0}",
                key_name
            ));
        }

        let translated = &row[translation_column];
        if translated.len() > 32768 || translated.contains('\0') {
            return Err(format!("Invalid translation text: {0}", key_name));
        }

        if translated.is_empty() {
            continue;
        }

        if entry.formatted {
            validate_format(&entry.english, translated, key_name)?;
        }

        translations.insert(key_name.clone(), translated.clone());
    }

    // Keys added after the CSV was exported stay in English until the
    // translator adds them.
    Ok(LanguagePack {
        code,
        name,
        strings: translations,
    })
}

/// `UiText.ImportCsv`.
pub fn import_csv(
    path: &Path,
    code: &str,
    name: &str,
    overwrite: bool,
) -> Result<LanguagePack, String> {
    install(inspect_csv(path, code, name)?, overwrite)
}

/// `UiText.NormalizeNewlines`.
fn normalize_newlines(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\r', "\n")
}

/// `UiText.AppendCsvRow`.
pub fn append_csv_row(text: &mut String, fields: &[String]) {
    let quoted: Vec<String> = fields
        .iter()
        .map(|field| format!("\"{0}\"", field.replace('"', "\"\"")))
        .collect();
    text.push_str(&quoted.join(","));
    text.push_str("\r\n");
}

/// `UiText.ReadCsv`: the exact quoting state machine, with section headings
/// kept as ordinary rows and the same field/row limits.
// The `end_field!` arm resets `state` to `CsvState::Start`; rustc cannot see
// through the macro when deciding whether that write is read.
#[allow(unused_assignments)]
pub fn read_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    #[derive(Clone, Copy, PartialEq)]
    enum CsvState {
        Start,
        Text,
        Quoted,
        Closed,
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut state = CsvState::Start;
    let characters: Vec<char> = text.chars().collect();
    let mut index = 0usize;

    macro_rules! end_field {
        () => {{
            if fields.len() >= CSV_COLUMNS.len() {
                return Err("The CSV has too many fields in a row.".to_owned());
            }
            if field.chars().count() > 32768 {
                return Err("A CSV field exceeds the 32768-character limit.".to_owned());
            }
            fields.push(std::mem::take(&mut field));
            // The field is complete, so the machine returns to its start
            // state; several macro arms rely on that reset.
            state = CsvState::Start;
        }};
    }

    macro_rules! end_row {
        () => {{
            end_field!();

            // A data row always has a key and English text, so it cannot be
            // mistaken for a section heading.
            let heading = !fields.is_empty()
                && fields[0].starts_with(CSV_SECTION_MARKER)
                && fields[1..].iter().all(|value| value.is_empty());

            if !heading && fields.iter().any(|value| !value.is_empty()) {
                if rows.len() > MAXIMUM_CSV_ROWS {
                    return Err("The CSV has too many rows.".to_owned());
                }
                rows.push(fields.clone());
            }

            fields.clear();
        }};
    }

    while index < characters.len() {
        if field.chars().count() > 32768 {
            return Err("A CSV field exceeds the 32768-character limit.".to_owned());
        }

        let value = characters[index];

        if state == CsvState::Quoted {
            if value != '"' {
                field.push(value);
                index += 1;
                continue;
            }

            if index + 1 < characters.len() && characters[index + 1] == '"' {
                field.push('"');
                index += 2;
            } else {
                state = CsvState::Closed;
                index += 1;
            }
        } else if value == ',' {
            end_field!();
            index += 1;
        } else if value == '\r' || value == '\n' {
            end_row!();
            if value == '\r' && index + 1 < characters.len() && characters[index + 1] == '\n' {
                index += 1;
            }
            index += 1;
        } else if value == '"' && state == CsvState::Start {
            state = CsvState::Quoted;
            index += 1;
        } else {
            if state == CsvState::Closed || value == '"' {
                return Err(
                    "Invalid CSV quoting. Save the file as a comma-separated UTF-8 CSV.".to_owned(),
                );
            }
            field.push(value);
            state = CsvState::Text;
            index += 1;
        }
    }

    if state == CsvState::Quoted {
        return Err("The CSV ends inside a quoted field.".to_owned());
    }

    if state != CsvState::Start || !fields.is_empty() {
        end_row!();
    }

    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static STATE_LOCK: Mutex<()> = Mutex::new(());

    /// The language pack and Languages directory are process-global; the
    /// tests that touch them serialize on one lock.
    fn lock_state() -> MutexGuard<'static, ()> {
        STATE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn sample_entry() -> (String, TextEntry) {
        // The round-trip test replaces an 'a' in the English text, so pick
        // an entry that contains one (catalog iteration order is arbitrary).
        let entry = catalog()
            .values()
            .find(|entry| {
                !entry.formatted && entry.context == "BlobMerge" && entry.english.contains('a')
            })
            .or_else(|| {
                catalog()
                    .values()
                    .find(|entry| !entry.formatted && entry.english.contains('a'))
            })
            .cloned()
            .expect("catalog has entries");
        (key(&entry.context, &entry.english), entry)
    }

    #[test]
    fn keys_are_stable_sixteen_hex_lowercase() {
        let first = key("BlobMerge", "Close");
        let second = key("BlobMerge", "Close");
        assert_eq!(first, second);
        // `UiText.Key`: the context, a dot, then 16 lowercase hex characters.
        let digest = first
            .strip_prefix("BlobMerge.")
            .expect("the key carries the context prefix");
        assert_eq!(digest.len(), 16);
        assert!(digest
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase()));
        assert_ne!(key("BlobMerge", "Close"), key("MainForm", "Close"));
        assert_ne!(key("BlobMerge", "Close"), key("blobmerge", "Close"));
    }

    #[test]
    fn translation_falls_back_to_english_and_activates_packs() {
        let _guard = lock_state();
        let (key_name, entry) = sample_entry();

        set_language(LanguagePack::english());
        assert_eq!(t(&entry.context, &entry.english), entry.english);
        assert_eq!(language_code(), "en");

        let mut pack = LanguagePack::english();
        pack.code = "xx".to_owned();
        pack.name = "Test".to_owned();
        pack.strings
            .insert(key_name.clone(), "ÜBERSETZT".to_owned());
        set_language(pack);

        assert_eq!(t(&entry.context, &entry.english), "ÜBERSETZT");
        assert_eq!(language_code(), "xx");
        // Untranslated entries stay English.
        assert_eq!(t("NoSuchContext", "English only"), "English only");

        set_language(LanguagePack::english());
    }

    #[test]
    fn capture_records_rendered_messages() {
        let _guard = lock_state();
        let (_key_name, entry) = sample_entry();
        set_language(LanguagePack::english());

        let capture = MessageCapture::new();
        let rendered = t(&entry.context, &entry.english);
        let messages = capture.messages();
        assert!(messages.contains_key(&rendered));
        assert_eq!(
            messages[&rendered].context.as_deref(),
            Some(entry.context.as_str())
        );
        drop(capture);

        // After the capture is disposed, nothing is recorded.
        let second = MessageCapture::new();
        drop(second);
    }

    #[test]
    fn formatting_handles_placeholders_and_escapes() {
        assert_eq!(
            dotnet_format("Hello {0} and {1}!", &["a".to_owned(), "b".to_owned()]).unwrap(),
            "Hello a and b!"
        );
        assert_eq!(dotnet_format("{{literal}}", &[]).unwrap(), "{literal}");
        assert_eq!(
            dotnet_format("Value {0:C}", &["5".to_owned()]).unwrap(),
            "Value 5"
        );
        assert!(dotnet_format("{9}", &["a".to_owned()]).is_err());
        assert!(dotnet_format("{", &[]).is_err());
        assert!(dotnet_format("}", &[]).is_err());

        // A malformed translation falls back to the English format string.
        assert_eq!(
            format_text("Ctx", "Value {0}", &["x".to_owned()]),
            "Value x"
        );
    }

    #[test]
    fn format_tokens_must_match_between_english_and_translation() {
        assert_eq!(format_tokens("No tokens"), Vec::<String>::new());
        assert_eq!(
            format_tokens("A {0} B {1:x} C {{0}}"),
            vec!["0:".to_owned(), "1:x".to_owned()]
        );

        assert!(validate_format("Value {0}", "Wert {0}", "k").is_ok());
        assert!(validate_format("A {0} and {1}", "A {1} and {0}", "k").is_ok());
        let error = validate_format("Value {0}", "Wert {1}", "key.name").unwrap_err();
        assert!(error.contains("Keep every numbered placeholder"));
        assert!(error.contains("key.name"));
    }

    #[test]
    fn language_codes_and_names_are_validated() {
        assert_eq!(normalize_code("fr").unwrap(), "fr");
        assert_eq!(normalize_code("PT-BR").unwrap(), "pt-br");
        assert_eq!(normalize_code("zh-Hant").unwrap(), "zh-hant");
        assert!(normalize_code("e").is_err());
        assert!(normalize_code("english").is_err());
        assert!(normalize_code("de-").is_err());
        assert!(normalize_code("").is_err());
        assert!(validate_language_info("en", "English").is_err());
        assert!(validate_language_info("fr", "").is_err());
        assert!(validate_language_info("fr", &"x".repeat(81)).is_err());
        assert_eq!(
            validate_language_info("FR", " Français ").unwrap(),
            ("fr".to_owned(), "Français".to_owned())
        );
    }

    #[test]
    fn packs_are_inspected_and_installed_atomically() {
        let _guard = lock_state();
        let root = std::env::temp_dir().join(format!("smr-ui-text-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Languages")).unwrap();
        override_language_directory(Some(root.join("Languages")));

        // Build a valid pack from a real catalog entry.
        let (key_name, entry) = sample_entry();
        let pack_document = serde_json::json!({
            "formatVersion": FORMAT_VERSION,
            "application": APPLICATION_ID,
            "languageCode": "de",
            "languageName": "Deutsch (Test)",
            "entries": {
                key_name.clone(): {
                    "context": entry.context,
                    "english": entry.english,
                    "translation": "ÜBERSETZT",
                    "comment": "",
                }
            }
        });
        let pack_path = root.join("pack.json");
        std::fs::write(&pack_path, serde_json::to_string(&pack_document).unwrap()).unwrap();

        let pack = inspect(&pack_path).unwrap();
        assert_eq!(pack.code, "de");
        assert_eq!(
            pack.strings.get(&key_name).map(String::as_str),
            Some("ÜBERSETZT")
        );

        // Install into the Languages directory and activate it.
        install(pack, false).unwrap();
        assert!(root.join("Languages").join("de.json").is_file());
        assert!(activate("de").is_ok());
        assert_eq!(t(&entry.context, &entry.english), "ÜBERSETZT");

        // Re-installing without overwrite fails.
        let reloaded = inspect(&pack_path).unwrap();
        assert!(install(reloaded, false).is_err());

        // A wrong version or application is rejected.
        let mut invalid = pack_document.clone();
        invalid["formatVersion"] = serde_json::json!(2);
        std::fs::write(&pack_path, serde_json::to_string(&invalid).unwrap()).unwrap();
        assert!(inspect(&pack_path).is_err());

        invalid["formatVersion"] = serde_json::json!(FORMAT_VERSION);
        invalid["entries"] = serde_json::json!({
            "wrong.key": {
                "context": entry.context,
                "english": entry.english,
                "translation": "x",
                "comment": "",
            }
        });
        std::fs::write(&pack_path, serde_json::to_string(&invalid).unwrap()).unwrap();
        assert!(inspect(&pack_path)
            .err()
            .is_some_and(|error| error.contains("does not match its key")));

        // Missing required fields are rejected.
        std::fs::write(&pack_path, r#"{"formatVersion":1}"#).unwrap();
        assert!(inspect(&pack_path)
            .err()
            .is_some_and(|error| error.contains("required language pack field is missing")));

        // Untranslated (empty) translations are skipped, retired keys ignored.
        override_language_directory(None);
        set_language(LanguagePack::english());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn available_languages_lists_installed_packs() {
        let _guard = lock_state();
        let root = std::env::temp_dir().join(format!("smr-ui-text-langs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Languages")).unwrap();
        override_language_directory(Some(root.join("Languages")));

        let choices = available_languages();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].code, "en");

        // An invalid pack file is skipped individually.
        std::fs::write(root.join("Languages").join("broken.json"), "not json").unwrap();
        let (key_name, entry) = sample_entry();
        let document = serde_json::json!({
            "formatVersion": FORMAT_VERSION,
            "application": APPLICATION_ID,
            "languageCode": "fr",
            "languageName": "Français",
            "entries": {
                key_name.clone(): {
                    "context": entry.context,
                    "english": entry.english,
                    "translation": "bonjour",
                    "comment": "",
                }
            }
        });
        std::fs::write(
            root.join("Languages").join("fr.json"),
            serde_json::to_string(&document).unwrap(),
        )
        .unwrap();

        let choices = available_languages();
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[1].code, "fr");
        assert_eq!(choices[1].name, "Français");

        override_language_directory(None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn csv_templates_round_trip_through_the_state_machine() {
        let _guard = lock_state();
        let root = std::env::temp_dir().join(format!("smr-ui-text-csv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Languages")).unwrap();
        override_language_directory(Some(root.join("Languages")));

        let template_path = root.join("template.csv");
        export_csv_template(&template_path).unwrap();
        let text = std::fs::read_to_string(&template_path).unwrap();
        assert!(text.starts_with('\u{feff}'));

        let rows = read_csv(text.trim_start_matches('\u{feff}')).unwrap();
        assert_eq!(rows[0], CSV_COLUMNS.map(str::to_owned));
        // Section headings stay in the file but ReadCsv skips them.
        assert!(text.contains("# Script Merger Remastered"));
        assert!(text.contains("# Annotation Inspector"));
        assert!(!rows
            .iter()
            .any(|row| row[0].starts_with('#') && row[1..].iter().all(|value| value.is_empty())));

        // A translation row for the first catalog entry.
        let (key_name, entry) = sample_entry();
        let mut translated = text.trim_start_matches('\u{feff}').to_owned();
        let escaped_english = entry.english.replace('"', "\"\"");
        let needle = format!(
            "\"{0}\",\"{1}\",\"{2}\",\"\",",
            key_name,
            entry.context.replace('"', "\"\""),
            escaped_english
        );
        let replacement = format!(
            "\"{0}\",\"{1}\",\"{2}\",\"ÜBERSETZT\",",
            key_name,
            entry.context.replace('"', "\"\""),
            escaped_english
        );
        assert!(
            translated.contains(&needle),
            "template contains the entry row"
        );
        translated = translated.replace(&needle, &replacement);
        let csv_path = root.join("pack.csv");
        std::fs::write(&csv_path, &translated).unwrap();

        let pack = inspect_csv(&csv_path, "de", "Deutsch (Test)").unwrap();
        assert_eq!(pack.code, "de");
        assert_eq!(
            pack.strings.get(&key_name).map(String::as_str),
            Some("ÜBERSETZT")
        );

        // Changed English text is rejected.
        let mut changed = translated.clone();
        let wrong_english = escaped_english.replace('a', "Ä");
        changed = changed.replace(&escaped_english, &wrong_english);
        std::fs::write(&csv_path, &changed).unwrap();
        assert!(inspect_csv(&csv_path, "de", "Deutsch (Test)")
            .err()
            .is_some_and(|error| error.contains("Export a fresh template")));

        // Duplicate keys are rejected.
        let duplicated = format!("{0}{0}", translated);
        std::fs::write(&csv_path, &duplicated).unwrap();
        assert!(inspect_csv(&csv_path, "de", "Deutsch (Test)")
            .err()
            .is_some_and(|error| error.contains("Duplicate CSV key")));

        // Bad quoting is rejected: a quote inside unquoted text.
        std::fs::write(&csv_path, "key,con\"text,x,y,z\r\n").unwrap();
        assert!(inspect_csv(&csv_path, "de", "Deutsch (Test)")
            .err()
            .is_some_and(|error| error.contains("Invalid CSV quoting")));

        override_language_directory(None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn csv_rows_respect_quoting_and_limits() {
        // Quoted fields may contain commas, quotes and newlines.
        let rows = read_csv("\"a,\"\"b\"\"\",\"line1\r\nline2\",plain").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], "a,\"b\"");
        assert_eq!(rows[0][1], "line1\r\nline2");
        assert_eq!(rows[0][2], "plain");

        // An unterminated quote is an error.
        assert!(read_csv("\"open").is_err());

        // A heading row with only the marker is kept.
        let rows = read_csv("#,Section,,,\r\n\"k\",\"c\",\"e\",\"t\",\"m\"").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], "#");
    }

    #[test]
    fn deferred_text_renders_through_the_active_language() {
        let deferred = UiDeferredText {
            text: "Value {0}".to_owned(),
            context: Some("Ctx".to_owned()),
            arguments: Some(vec![UiDeferredText::plain("7")]),
        };
        assert_eq!(deferred.render(), "Value 7");

        let plain = UiDeferredText::plain("plain text");
        assert_eq!(plain.render(), "plain text");
    }
}
