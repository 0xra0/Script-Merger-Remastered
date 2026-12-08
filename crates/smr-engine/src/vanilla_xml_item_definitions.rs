//! Vanilla item XML catalog extraction from game bundles.
//!
//! This is the Rust counterpart of `FileIndex/VanillaXmlItemDefinitions.cs`.
//! Game XML can repeat attributes, so item tags are read with a token
//! scanner instead of a standard XML parser, replicating the original
//! regular-expression grammar exactly.

use std::collections::HashMap;
use std::path::Path;

use crate::bundle_file::{list_paths, read_resources, BundleFileError};
use crate::official_game_content::discover_bundle_groups;

/// The catalog of vanilla item identities and their categories.
///
/// Both collections use ordinal-ignore-case lookup, like the C# comparer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlItemCatalog {
    keys: HashMap<String, String>,
    categories: HashMap<String, String>,
}

impl XmlItemCatalog {
    pub fn contains_key(&self, comparison_key: &str) -> bool {
        self.keys
            .contains_key(&fold_ordinal_ignore_case(comparison_key))
    }

    pub fn category(&self, comparison_key: &str) -> Option<&str> {
        self.categories
            .get(&fold_ordinal_ignore_case(comparison_key))
            .map(String::as_str)
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    /// The folded comparison keys, for the index's vanilla-key lookup.
    pub fn folded_keys(&self) -> impl Iterator<Item = &String> {
        self.keys.keys()
    }
}

impl From<&XmlItemCatalog> for crate::xml_equipment_variant_analysis::XmlItemCategories {
    fn from(catalog: &XmlItemCatalog) -> Self {
        let mut categories = Self::new();
        for (key, value) in &catalog.categories {
            if !value.is_empty() {
                categories.insert(key.clone(), value.clone());
            }
        }
        categories
    }
}

/// Errors from the vanilla item catalog reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VanillaXmlError {
    /// C# throws `InvalidDataException`.
    InvalidData(String),
    /// Bundle reading failed.
    Bundle(String),
}

impl std::fmt::Display for VanillaXmlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidData(message) => write!(formatter, "{message}"),
            Self::Bundle(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for VanillaXmlError {}

const READ_LIMIT: usize = 64 * 1024 * 1024;

/// `VanillaXmlItemDefinitions.Read`.
pub fn read(game_directory: &str) -> Option<HashMap<String, String>> {
    read_catalog_from_directory(game_directory)
        .ok()
        .flatten()
        .map(|catalog| catalog.keys)
}

/// `VanillaXmlItemDefinitions.ReadCatalog(gameDirectory)`.
///
/// Returns `Ok(None)` when no item definitions were found, as in C#.
pub fn read_catalog_from_directory(
    game_directory: &str,
) -> Result<Option<XmlItemCatalog>, VanillaXmlError> {
    let mut keys: HashMap<String, String> = HashMap::new();
    let mut categories: HashMap<String, String> = HashMap::new();

    let bundles = discover_bundle_groups(game_directory)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

    for bundle in bundles {
        let paths = match list_paths(&bundle) {
            Ok(paths) => paths,
            Err(error) => return Err(VanillaXmlError::Bundle(error.to_string())),
        };

        let item_paths: Vec<&String> = paths.iter().filter(|path| is_item_xml(path)).collect();
        if item_paths.is_empty() {
            continue;
        }

        let item_strings: Vec<String> = item_paths.iter().map(|path| (*path).clone()).collect();
        let resources = read_resources(&bundle, item_strings.iter().map(String::as_str))
            .map_err(|error: BundleFileError| VanillaXmlError::Bundle(error.to_string()))?;

        for resource in resources {
            let catalog = read_catalog(&resource.content, &resource.path)?;

            for (folded, original) in &catalog.keys {
                keys.entry(folded.clone())
                    .or_insert_with(|| original.clone());
            }

            for (folded, value) in &catalog.categories {
                let merged = match categories.get(folded) {
                    Some(existing) if existing != value => String::new(),
                    _ => value.clone(),
                };
                categories.insert(folded.clone(), merged);
            }
        }
    }

    if keys.is_empty() {
        Ok(None)
    } else {
        Ok(Some(XmlItemCatalog { keys, categories }))
    }
}

/// `VanillaXmlItemDefinitions.ReadNames`.
pub fn read_names(bytes: &[u8], path: &str) -> Result<Vec<String>, VanillaXmlError> {
    Ok(read_catalog(bytes, path)?.keys.into_values().collect())
}

/// `VanillaXmlItemDefinitions.ReadCatalog(bytes, path)`.
///
/// Keep a category only when the item declares one consistently. The
/// equip_slot restriction allows the head slot for masks. DTDs and
/// unbalanced elements make the item catalog unusable.
pub fn read_catalog(bytes: &[u8], path: &str) -> Result<XmlItemCatalog, VanillaXmlError> {
    if bytes.len() > READ_LIMIT {
        return Err(VanillaXmlError::InvalidData(
            "Vanilla item XML exceeds the read limit.".to_owned(),
        ));
    }

    let text = decode_bytes(bytes)?;

    if contains_ignore_case(&text, "<!DOCTYPE") {
        return Err(VanillaXmlError::InvalidData(
            "Vanilla item XML contains a DTD.".to_owned(),
        ));
    }

    let context = if path
        .replace('/', "\\")
        .split('\\')
        .any(|segment| segment.to_ascii_lowercase().ends_with("_plus"))
    {
        "New Game+"
    } else {
        "Normal"
    };

    let mut keys: HashMap<String, String> = HashMap::new();
    let mut categories: HashMap<String, String> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();

    for token in scan_tokens(&text) {
        let Some(token) = token else { continue };
        let name = local_name(&token.name).to_lowercase();

        if token.closing {
            match stack.last() {
                Some(last) if *last == name => {
                    stack.pop();
                }
                _ => {
                    return Err(VanillaXmlError::InvalidData(format!(
                        "Vanilla item XML has mismatched elements: {path}"
                    )));
                }
            }

            continue;
        }

        if name == "item"
            && stack
                == vec![
                    "redxml".to_owned(),
                    "definitions".to_owned(),
                    "items".to_owned(),
                ]
        {
            let attributes = scan_attributes(&token.text);
            let name_attributes: Vec<&ScannedAttribute> = attributes
                .iter()
                .filter(|attribute| local_name(&attribute.name).eq_ignore_ascii_case("name"))
                .collect();

            if name_attributes.len() != 1 {
                return Err(VanillaXmlError::InvalidData(format!(
                    "Vanilla item identity is missing or duplicated: {path}"
                )));
            }

            let identity = decode_attribute_value(&name_attributes[0].quoted_value)?;
            let key = crate::xml_equipment_variant_analysis::XmlOverrideDefinitionKey {
                context: context.to_owned(),
                container: "items".to_owned(),
                definition_type: "item".to_owned(),
                identity,
            }
            .comparison_key();

            keys.entry(fold_ordinal_ignore_case(&key))
                .or_insert_with(|| key.clone());

            let category_attributes: Vec<&ScannedAttribute> = attributes
                .iter()
                .filter(|attribute| attribute.name == "category")
                .collect();
            let mut value = if category_attributes.len() == 1 {
                decode_attribute_value(&category_attributes[0].quoted_value)?
            } else {
                String::new()
            };

            let slot_attributes: Vec<&ScannedAttribute> = attributes
                .iter()
                .filter(|attribute| attribute.name == "equip_slot")
                .collect();
            let restricted = !slot_attributes.is_empty()
                && !(slot_attributes.len() == 1
                    && value == "mask"
                    && decode_attribute_value(&slot_attributes[0].quoted_value)? == "head");

            if restricted {
                value = String::new();
            }

            let folded_key = fold_ordinal_ignore_case(&key);
            let merged = match categories.get(&folded_key) {
                Some(existing) if *existing != value => String::new(),
                _ => value,
            };
            categories.insert(folded_key, merged);
        }

        if !token.self_closing {
            stack.push(name);
        }
    }

    if !stack.is_empty() {
        return Err(VanillaXmlError::InvalidData(format!(
            "Vanilla item XML has unclosed elements: {path}"
        )));
    }

    Ok(XmlItemCatalog { keys, categories })
}

/// `IsItemXml`.
pub fn is_item_xml(path: &str) -> bool {
    if !path.to_ascii_lowercase().ends_with(".xml") {
        return false;
    }

    let normalized = path.replace('/', "\\");
    let lower = normalized.to_ascii_lowercase();

    lower.starts_with("gameplay\\items\\")
        || lower.starts_with("gameplay\\items_plus\\")
        || lower.contains("\\gameplay\\items\\")
        || lower.contains("\\gameplay\\items_plus\\")
}

fn fold_ordinal_ignore_case(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut uppercase = character.to_uppercase();
            let first = uppercase.next().unwrap_or(character);
            if uppercase.next().is_none() {
                first
            } else {
                character
            }
        })
        .collect()
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    let lower = haystack.to_ascii_lowercase();
    lower.contains(&needle.to_ascii_lowercase())
}

/// The trailing name after the last `:`, as `Split(':').Last()`.
fn local_name(name: &str) -> &str {
    name.split(':').next_back().unwrap_or(name)
}

struct ScannedToken {
    text: String,
    name: String,
    closing: bool,
    self_closing: bool,
}

/// Scan markup tokens with the original `Tokens` regular-expression grammar:
///
/// `<!--...-->` | `<![CDATA[...]]>` | `<?...?>` | `<(?<closing>/)?name...>`
///
/// Quoted spans may contain any characters, `<` always aborts the match, and
/// unmatched quotes or a missing `>` make the scanner advance one character,
/// exactly like non-overlapping regular-expression matching.
fn scan_tokens(text: &str) -> Vec<Option<ScannedToken>> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;

    while index < chars.len() {
        if chars[index] != '<' {
            index += 1;
            continue;
        }

        if starts_with(&chars, index, "<!--") {
            match find_sequence(&chars, index + 4, "-->") {
                Some(end) => {
                    tokens.push(None);
                    index = end + 3;
                }
                None => index += 1,
            }
            continue;
        }

        if starts_with(&chars, index, "<![CDATA[") {
            match find_sequence(&chars, index + 9, "]]>") {
                Some(end) => {
                    tokens.push(None);
                    index = end + 3;
                }
                None => index += 1,
            }
            continue;
        }

        if starts_with(&chars, index, "<?") {
            match find_sequence(&chars, index + 2, "?>") {
                Some(end) => {
                    tokens.push(None);
                    index = end + 2;
                }
                None => index += 1,
            }
            continue;
        }

        let mut cursor = index + 1;
        let closing = chars.get(cursor) == Some(&'/');
        if closing {
            cursor += 1;
        }

        let Some(name_start) = chars
            .get(cursor)
            .filter(|c| c.is_ascii_alphabetic() || **c == '_')
        else {
            index += 1;
            continue;
        };
        let _ = name_start;
        let name_start = cursor;
        cursor += 1;

        while cursor < chars.len()
            && (chars[cursor].is_ascii_alphanumeric()
                || matches!(chars[cursor], '_' | '.' | ':' | '-'))
        {
            cursor += 1;
        }

        let name: String = chars[name_start..cursor].iter().collect();
        let body_start = cursor;
        let mut body_end = None;
        let mut probe = cursor;

        while probe < chars.len() {
            match chars[probe] {
                '>' => {
                    body_end = Some(probe);
                    break;
                }
                '"' => match find_char(&chars, probe + 1, '"') {
                    Some(end) => probe = end + 1,
                    None => break,
                },
                '\'' => match find_char(&chars, probe + 1, '\'') {
                    Some(end) => probe = end + 1,
                    None => break,
                },
                '<' => break,
                _ => probe += 1,
            }
        }

        let Some(body_end) = body_end else {
            index += 1;
            continue;
        };

        let self_closing = body_end > body_start
            && chars[body_end - 1] == '/'
            && ends_with_slash_only(&chars, body_start, body_end);
        let text: String = chars[index..=body_end].iter().collect();
        tokens.push(Some(ScannedToken {
            text,
            name,
            closing,
            self_closing,
        }));
        index = body_end + 1;
    }

    tokens
}

/// Whether the character before `>` at `body_end` is a self-closing slash.
fn ends_with_slash_only(chars: &[char], body_start: usize, body_end: usize) -> bool {
    if body_end == body_start {
        return false;
    }

    let mut position = body_end - 1;
    while position > body_start && matches!(chars[position], ' ' | '\t' | '\r' | '\n') {
        position -= 1;
    }

    chars[position] == '/'
}

struct ScannedAttribute {
    name: String,
    quoted_value: String,
}

/// Scan attributes with the original `Attributes` regular-expression grammar:
/// `name\s*=\s*"..."|'...'`.
fn scan_attributes(token_text: &str) -> Vec<ScannedAttribute> {
    let chars: Vec<char> = token_text.chars().collect();
    let mut attributes = Vec::new();
    let mut index = 0usize;

    while index < chars.len() {
        if !(chars[index].is_ascii_alphabetic() || chars[index] == '_') {
            index += 1;
            continue;
        }

        let name_start = index;
        index += 1;
        while index < chars.len()
            && (chars[index].is_ascii_alphanumeric()
                || matches!(chars[index], '_' | '.' | ':' | '-'))
        {
            index += 1;
        }

        let mut cursor = index;
        while cursor < chars.len() && matches!(chars[cursor], ' ' | '\t' | '\r' | '\n') {
            cursor += 1;
        }

        if chars.get(cursor) != Some(&'=') {
            index = name_start + 1;
            continue;
        }

        cursor += 1;
        while cursor < chars.len() && matches!(chars[cursor], ' ' | '\t' | '\r' | '\n') {
            cursor += 1;
        }

        let Some(&quote) = chars.get(cursor).filter(|c| **c == '"' || **c == '\'') else {
            index = name_start + 1;
            continue;
        };

        let Some(end) = find_char(&chars, cursor + 1, quote) else {
            index = name_start + 1;
            continue;
        };

        attributes.push(ScannedAttribute {
            name: chars[name_start..index].iter().collect(),
            quoted_value: chars[cursor..=end].iter().collect(),
        });
        index = end + 1;
    }

    attributes
}

fn starts_with(chars: &[char], index: usize, pattern: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    chars.len() >= index + pattern.len() && chars[index..index + pattern.len()] == pattern[..]
}

fn find_sequence(chars: &[char], from: usize, pattern: &str) -> Option<usize> {
    let pattern: Vec<char> = pattern.chars().collect();
    if pattern.is_empty() || chars.len() < from + pattern.len() {
        return None;
    }

    (from..=chars.len() - pattern.len())
        .find(|&index| chars[index..index + pattern.len()] == pattern[..])
}

fn find_char(chars: &[char], from: usize, needle: char) -> Option<usize> {
    (from..chars.len()).find(|&index| chars[index] == needle)
}

/// Decode an XML attribute value the way `XElement.Parse` does: attribute
/// normalization plus entity decoding, strictly.
fn decode_attribute_value(quoted: &str) -> Result<String, VanillaXmlError> {
    let inner = &quoted[1..quoted.len() - 1];

    // XML attribute-value normalization: whitespace characters become spaces.
    let mut normalized = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();

    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push(' ');
            }
            '\n' | '\t' => normalized.push(' '),
            other => normalized.push(other),
        }
    }

    if normalized.contains('<') {
        return Err(VanillaXmlError::InvalidData(
            "Vanilla item identity is invalid.".to_owned(),
        ));
    }

    let mut decoded = String::with_capacity(normalized.len());
    let chars: Vec<char> = normalized.chars().collect();
    let mut index = 0usize;

    while index < chars.len() {
        if chars[index] != '&' {
            decoded.push(chars[index]);
            index += 1;
            continue;
        }

        let Some(semicolon) = find_char(&chars, index + 1, ';') else {
            return Err(VanillaXmlError::InvalidData(
                "Vanilla item identity is invalid.".to_owned(),
            ));
        };

        let entity: String = chars[index + 1..semicolon].iter().collect();
        let replacement = match entity.as_str() {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            numeric
                if entity.len() >= 2
                    && (numeric.starts_with("#x") || numeric.starts_with("#X")) =>
            {
                let hex = &numeric[2..];
                let value = u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(|value| char::try_from(value).ok());
                value.ok_or_else(invalid_entity)?
            }
            numeric if numeric.starts_with('#') => {
                let value = numeric[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(|value| char::try_from(value).ok());
                value.ok_or_else(invalid_entity)?
            }
            _ => return Err(invalid_entity()),
        };

        decoded.push(replacement);
        index = semicolon + 1;
    }

    Ok(decoded)
}

fn invalid_entity() -> VanillaXmlError {
    VanillaXmlError::InvalidData("Vanilla item identity is invalid.".to_owned())
}

/// Detect the byte-order mark and decode strictly, returning the text the
/// C# `GetString` call would produce.
fn decode_bytes(bytes: &[u8]) -> Result<String, VanillaXmlError> {
    let invalid = |message: &'static str| {
        VanillaXmlError::InvalidData(format!("Vanilla item XML is not decodable: {message}"))
    };

    let starts = |pattern: &[u8]| bytes.starts_with(pattern);

    if starts(&[0xef, 0xbb, 0xbf]) {
        return std::str::from_utf8(&bytes[3..])
            .map(str::to_owned)
            .map_err(|_| invalid("invalid UTF-8"));
    }

    if starts(&[0xff, 0xfe, 0, 0]) {
        decode_utf32(&bytes[4..], false).ok_or_else(|| invalid("invalid UTF-32"))
    } else if starts(&[0, 0, 0xfe, 0xff]) {
        decode_utf32(&bytes[4..], true).ok_or_else(|| invalid("invalid UTF-32"))
    } else if starts(&[0xff, 0xfe]) {
        decode_utf16(&bytes[2..], false).ok_or_else(|| invalid("invalid UTF-16"))
    } else if starts(&[0xfe, 0xff]) {
        decode_utf16(&bytes[2..], true).ok_or_else(|| invalid("invalid UTF-16"))
    } else if starts(&[0x3c, 0, 0, 0]) {
        decode_utf32(bytes, false).ok_or_else(|| invalid("invalid UTF-32"))
    } else if starts(&[0, 0, 0, 0x3c]) {
        decode_utf32(bytes, true).ok_or_else(|| invalid("invalid UTF-32"))
    } else if bytes.len() >= 2 && bytes[0] == 0x3c && bytes[1] == 0 {
        decode_utf16(bytes, false).ok_or_else(|| invalid("invalid UTF-16"))
    } else if bytes.len() >= 2 && bytes[0] == 0 && bytes[1] == 0x3c {
        decode_utf16(bytes, true).ok_or_else(|| invalid("invalid UTF-16"))
    } else {
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| invalid("invalid UTF-8"))
    }
}

fn decode_utf16(bytes: &[u8], big_endian: bool) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }

    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        units.push(if big_endian {
            u16::from_be_bytes([pair[0], pair[1]])
        } else {
            u16::from_le_bytes([pair[0], pair[1]])
        });
    }

    let mut text = String::with_capacity(units.len());
    let mut index = 0usize;

    while index < units.len() {
        let unit = units[index];
        let character = if (0xD800..0xDC00).contains(&unit) {
            let low = *units.get(index + 1)?;
            if !(0xDC00..0xE000).contains(&low) {
                return None;
            }
            index += 1;
            let combined = 0x10000 + (((unit as u32) - 0xD800) << 10) + ((low as u32) - 0xDC00);
            char::try_from(combined).ok()?
        } else if (0xDC00..0xE000).contains(&unit) {
            return None;
        } else {
            char::from_u32(unit as u32)?
        };

        text.push(character);
        index += 1;
    }

    Some(text)
}

fn decode_utf32(bytes: &[u8], big_endian: bool) -> Option<String> {
    if !bytes.len().is_multiple_of(4) {
        return None;
    }

    let mut text = String::with_capacity(bytes.len() / 4);
    for unit in bytes.as_chunks::<4>().0 {
        let value = if big_endian {
            u32::from_be_bytes([unit[0], unit[1], unit[2], unit[3]])
        } else {
            u32::from_le_bytes([unit[0], unit[1], unit[2], unit[3]])
        };

        text.push(char::try_from(value).ok()?);
    }

    Some(text)
}

/// Convenience wrapper used by the index: list item XML paths in one bundle.
pub fn list_item_xml_paths(bundle_path: impl AsRef<Path>) -> Result<Vec<String>, BundleFileError> {
    Ok(list_paths(bundle_path)?
        .into_iter()
        .filter(|path| is_item_xml(path))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE: &str = "<redxml><definitions><items>\
<item name=\"sword\" category=\"steel\" equip_slot=\"torso\"/><item name='mask1' category=\"mask\" equip_slot=\"head\"/>\
</items></definitions></redxml>";

    #[test]
    fn reads_item_identities_and_categories() {
        let catalog = read_catalog(SIMPLE.as_bytes(), r"gameplay\items\swords.xml").unwrap();

        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}sword"));
        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}mask1"));
        assert_eq!(
            catalog.category("Normal\u{1f}items\u{1f}item\u{1f}sword"),
            Some("") // equip_slot restriction clears non-mask categories
        );
        assert_eq!(
            catalog.category("Normal\u{1f}items\u{1f}item\u{1f}mask1"),
            Some("mask")
        );
    }

    #[test]
    fn new_game_plus_context_comes_from_the_path() {
        let catalog = read_catalog(SIMPLE.as_bytes(), r"gameplay\items_plus\swords.xml").unwrap();
        assert!(catalog.contains_key("New Game+\u{1f}items\u{1f}item\u{1f}sword"));
    }

    #[test]
    fn comments_and_cdata_are_ignored() {
        let text = "<!-- <item name=\"nope\"/> --><redxml><definitions><items>\
<![CDATA[<junk>]]><item name=\"real\"/></items></definitions></redxml>";
        let catalog = read_catalog(text.as_bytes(), r"gameplay\items\a.xml").unwrap();
        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}real"));
        assert_eq!(catalog.key_count(), 1);
    }

    #[test]
    fn entities_and_whitespace_normalize_like_xelement_parse() {
        let text = "<redxml><definitions><items>\
<item name=\"a&amp;b&#65;x\"/></items></definitions></redxml>";
        let catalog = read_catalog(text.as_bytes(), r"gameplay\items\a.xml").unwrap();
        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}a&bAx"));
    }

    #[test]
    fn mismatched_or_unclosed_elements_are_rejected() {
        let bad = "<redxml><definitions><items><item name=\"a\"></items></definitions></redxml>";
        assert!(matches!(
            read_catalog(bad.as_bytes(), r"gameplay\items\a.xml"),
            Err(VanillaXmlError::InvalidData(message))
                if message.contains("mismatched elements")
        ));

        let unclosed = "<redxml><definitions><items><item name=\"a\"/>";
        assert!(matches!(
            read_catalog(unclosed.as_bytes(), r"gameplay\items\a.xml"),
            Err(VanillaXmlError::InvalidData(message))
                if message.contains("unclosed elements")
        ));

        let duplicated = "<redxml><definitions><items><item name=\"a\" name=\"b\"/></items></definitions></redxml>";
        assert!(matches!(
            read_catalog(duplicated.as_bytes(), r"gameplay\items\a.xml"),
            Err(VanillaXmlError::InvalidData(message))
                if message.contains("missing or duplicated")
        ));
    }

    #[test]
    fn dtds_and_read_limits_are_rejected() {
        let dtd = "<!DOCTYPE x><redxml/>";
        assert!(matches!(
            read_catalog(dtd.as_bytes(), r"gameplay\items\a.xml"),
            Err(VanillaXmlError::InvalidData(message))
                if message.contains("DTD")
        ));

        let big = vec![b'a'; READ_LIMIT + 1];
        assert!(matches!(
            read_catalog(&big, r"gameplay\items\a.xml"),
            Err(VanillaXmlError::InvalidData(message))
                if message.contains("read limit")
        ));
    }

    #[test]
    fn encodings_are_detected_from_boms_and_zero_patterns() {
        let utf8_bom = b"\xef\xbb\xbf<redxml><definitions><items><item name=\"x\"/></items></definitions></redxml>";
        let catalog = read_catalog(utf8_bom, r"gameplay\items\a.xml").unwrap();
        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}x"));

        let utf16le: Vec<u8> =
            "<redxml><definitions><items><item name=\"y\"/></items></definitions></redxml>"
                .encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .collect();
        let catalog = read_catalog(&utf16le, r"gameplay\items\a.xml").unwrap();
        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}y"));

        let utf16be: Vec<u8> =
            "<redxml><definitions><items><item name=\"z\"/></items></definitions></redxml>"
                .encode_utf16()
                .flat_map(|unit| unit.to_be_bytes())
                .collect();
        let catalog = read_catalog(&utf16be, r"gameplay\items\a.xml").unwrap();
        assert!(catalog.contains_key("Normal\u{1f}items\u{1f}item\u{1f}z"));
    }

    #[test]
    fn item_xml_paths_match_the_original_rules() {
        assert!(is_item_xml(r"gameplay\items\items_swords.xml"));
        assert!(is_item_xml(r"content\gameplay\items_plus\sets.xml"));
        assert!(is_item_xml("gameplay/items/other.xml"));
        assert!(!is_item_xml(r"gameplay\other.xml"));
        assert!(!is_item_xml(r"gui\thing.xml"));
    }
}
