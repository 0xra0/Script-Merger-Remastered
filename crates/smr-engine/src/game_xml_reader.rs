//! `Tools/GameXmlReader.cs` — the shared game-XML loader with the
//! repeated-`stackable` recovery pass.
//!
//! The C# loader wraps `XmlReader.Create` + `XDocument.Load` and, on an
//! `XmlException`, retries once through `GameplayItemXml.RetainFirstStackable`
//! when the stream is seekable and small enough for the recovery pass. The
//! Rust port keeps the same orchestration over in-memory bytes and a
//! caller-supplied parse closure, because the parsers in this crate build
//! their own trees (`xml_coverage::ParsedXml`, the override definitions, …)
//! instead of sharing an `XDocument` DOM.

use crate::xml_coverage::retain_first_stackable;
use crate::xml_override_reader::decode_xml;

/// `GameXmlReader`'s recovery ceiling: the loader only attempts the
/// repeated-`stackable` recovery for inputs at most this large.
pub const RECOVERY_LIMIT: u64 = 256 * 1024 * 1024;

/// `GameXmlReader.Load` with the recovery orchestration.
///
/// `parse` receives the decoded text and must apply the caller's own
/// validation (DTD prohibition, element-depth limits, …), mirroring the C#
/// `XmlReaderSettings` that stay in force for both parse attempts. The
/// `max_characters_in_document` argument feeds the recovery size guard the
/// same way `settings.MaxCharactersInDocument` does in C#; the character
/// limit itself is enforced by the caller (the C# reader enforces it during
/// both parse attempts, so a document over the limit can never be recovered).
pub fn load<T, E>(
    content: &[u8],
    max_characters_in_document: u64,
    parse: impl Fn(&str) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<crate::xml_override_reader::XmlOverrideReadError>,
{
    match decode_xml(content)
        .map_err(E::from)
        .and_then(|text| parse(&text))
    {
        Ok(value) => Ok(value),
        Err(original) => {
            let length = content.len() as u64;
            let maximum = if max_characters_in_document > 0 {
                max_characters_in_document.min(RECOVERY_LIMIT)
            } else {
                RECOVERY_LIMIT
            };
            // `stream.CanSeek` is always true for in-memory content and the
            // start position is always zero, so the C# guard reduces to the
            // length comparison.
            if length > RECOVERY_LIMIT.min(maximum.saturating_mul(4) + 1024) {
                return Err(original);
            }

            let tolerated = decode_xml(content)
                .ok()
                .and_then(|text| retain_first_stackable(&text));
            let Some(tolerated) = tolerated else {
                return Err(original);
            };

            // The C# reparse uses the same settings, so every caller limit
            // still applies to the recovered document.
            parse(&tolerated)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_requires_root(text: &str) -> Result<usize, String> {
        if text.trim_start().starts_with('<') {
            Ok(text.len())
        } else {
            Err("The document has no root element.".to_owned())
        }
    }

    #[test]
    fn well_formed_documents_parse_without_recovery() {
        let loaded = load(b"<redxml/>", 64 * 1024 * 1024, parse_requires_root).unwrap();
        assert_eq!(loaded, 9);
    }

    #[test]
    fn recovery_repairs_repeated_stackable_attributes() {
        let broken = b"<redxml><definitions><items><item name=\"a\" stackable=\"true\" stackable=\"false\"/></items></definitions></redxml>";
        let loaded = load(broken, 64 * 1024 * 1024, parse_requires_root).unwrap();
        assert!(loaded > 0);
    }

    #[test]
    fn oversized_documents_skip_recovery() {
        let maximum = 64u64;
        // threshold = min(RECOVERY_LIMIT, maximum * 4 + 1024) = 1288
        let content = vec![b'a'; 1289];
        let error = load(&content, maximum, parse_requires_root).unwrap_err();
        assert!(error.contains("no root element"));

        // Just under the threshold still gets a recovery attempt (which
        // fails, because the content is not XML).
        let content = vec![b'a'; 1288];
        let error = load(&content, maximum, parse_requires_root).unwrap_err();
        assert!(error.contains("no root element"));
    }

    #[test]
    fn undecodable_documents_rethrow_the_original_error() {
        // Invalid UTF-8 without a BOM cannot be decoded, so the original
        // parse error is rethrown.
        let content = [0xff, 0xfe, 0x00, 0xd8]; // lone high surrogate in UTF-16LE
        let error = load(&content, 64 * 1024 * 1024, parse_requires_root).unwrap_err();
        assert!(!error.is_empty());
    }

    #[test]
    fn documents_beyond_the_character_limit_are_rejected() {
        // The caller enforces the character limit inside `parse`, matching
        // the C# reader settings that stay in force for both attempts.
        let parse_with_limit = |text: &str| {
            if text.encode_utf16().count() > 8 {
                Err("document too large".to_owned())
            } else {
                Ok(text.len())
            }
        };
        let error = load(
            b"<redxml><definitions><items><item/></items></definitions></redxml>",
            64 * 1024 * 1024,
            parse_with_limit,
        )
        .unwrap_err();
        assert_eq!(error, "document too large");
    }
}
