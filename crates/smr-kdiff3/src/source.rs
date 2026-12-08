//! Source file loading and preprocessing, ported from
//! `SourceData::FileData::preprocess` (line splitting, line-end-style
//! detection, `firstNonWhiteChar`) and `SourceData::detectEncoding` (BOM
//! detection, including `UTF-8-BOM`).
//!
//! Encoding model: BOM detection selects UTF-8/UTF-16 exactly like
//! `QStringConverter::encodingForData`; without a BOM the bytes are decoded
//! losslessly (Latin-1 style) so unchanged lines round-trip byte-exactly.
//! kdiff3 instead uses the locale codec here (UTF-8 on Linux), which yields
//! the same characters for ASCII and UTF-8 input.

use crate::diff3::LineData;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEndStyle {
    Unix,
    Dos,
    OldMac,
    Undefined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8Bom,
    Utf8,
    Utf16Le,
    Utf16Be,
    /// Byte-passthrough fallback (lossless for arbitrary bytes).
    Latin1,
}

impl Encoding {
    /// The codec name kdiff3 would report (`detectEncoding` renames UTF-8
    /// with BOM to "UTF-8-BOM").
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8Bom => "UTF-8-BOM",
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Le => "UTF-16LE",
            Encoding::Utf16Be => "UTF-16BE",
            Encoding::Latin1 => "ISO-8859-1",
        }
    }

    /// Whether the merge output for this encoding starts with a BOM
    /// (`EncodedData::setEncoding`: BOM for UTF-8-BOM and UTF-16/32).
    pub fn generates_bom(self) -> bool {
        matches!(
            self,
            Encoding::Utf8Bom | Encoding::Utf16Le | Encoding::Utf16Be
        )
    }
}

#[derive(Debug)]
pub struct Source {
    /// The original bytes (for binary-equality and direct saves).
    pub raw: Vec<u8>,
    /// The unicode buffer: all lines joined with `'\n'`.
    pub data: Vec<char>,
    /// The lines, ending with the final sentinel entry.
    pub lines: Vec<LineData>,
    /// The line count, including the phantom line after a trailing EOL.
    pub line_count: i64,
    pub line_end_style: LineEndStyle,
    pub encoding: Encoding,
    pub is_text: bool,
}

fn detect_encoding(raw: &[u8]) -> Option<Encoding> {
    // QStringConverter::encodingForData: BOM-based detection.
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Some(Encoding::Utf8Bom);
    }
    if raw.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        return Some(Encoding::Utf16Le); // UTF-32 LE would be 32-bit; treated as UTF-16 family
    }
    if raw.starts_with(&[0xFF, 0xFE]) {
        return Some(Encoding::Utf16Le);
    }
    if raw.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        return Some(Encoding::Utf16Be);
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        return Some(Encoding::Utf16Be);
    }
    None
}

#[allow(clippy::manual_slice_size_calculation)]
#[allow(clippy::single_match_else)]
#[allow(clippy::const_is_empty)]
fn decode(raw: &[u8]) -> (Vec<char>, Encoding) {
    if let Some(encoding) = detect_encoding(raw) {
        match encoding {
            Encoding::Utf8Bom => {
                let text = String::from_utf8_lossy(&raw[3..]);
                return (text.chars().collect(), encoding);
            }
            Encoding::Utf16Le => {
                let units: Vec<u16> = raw[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                    .collect();
                return (char_vec_from_utf16(&units), encoding);
            }
            Encoding::Utf16Be => {
                let units: Vec<u16> = raw[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]))
                    .collect();
                return (char_vec_from_utf16(&units), encoding);
            }
            _ => {}
        }
    }
    // No BOM: lossless byte passthrough (Latin-1 style).
    (raw.iter().map(|b| *b as char).collect(), Encoding::Latin1)
}

fn char_vec_from_utf16(units: &[u16]) -> Vec<char> {
    char::decode_utf16(units.iter().copied())
        .map(|result| result.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// `QChar::isSpace()` for the `firstNonWhiteChar` computation: Unicode
/// whitespace.
fn is_qt_space(c: char) -> bool {
    c.is_whitespace()
}

impl Source {
    /// Read and preprocess a file. Returns `None` for binary content.
    ///
    /// Port of `SourceData::FileData::preprocess` from KDiff3 1.10.7 (the
    /// release line the application targets; master regressed the CRLF
    /// consumption into the style-detection guard). The line-end style is
    /// the style of the FIRST line, like `vOrigDataLineEndStyle[0]`.
    pub fn from_bytes(raw: Vec<u8>) -> Option<Source> {
        let (decoded, encoding) = decode(&raw);

        let mut buffer: Vec<char> = Vec::new();
        let mut lines: Vec<LineData> = Vec::new();
        let mut line_count: i64 = 0;
        let mut first_line_end_style: Option<LineEndStyle> = None;
        let mut pos = 0usize;
        let mut prev: Option<char> = None;
        let mut cur: Option<char> = None;
        let mut skip_next_read = false;

        while pos < decoded.len() || skip_next_read {
            let mut line: Vec<char> = Vec::new();
            let mut first_non_white: usize = 0;
            let mut found_non_white = false;

            if skip_next_read {
                skip_next_read = false;
            } else {
                prev = cur;
                cur = Some(decoded[pos]);
                pos += 1;
            }
            let mut character = cur.unwrap_or('\0');

            while character != '\n' && character != '\r' {
                if character == '\0' || (character as u32) == 0xFFFE || (character as u32) == 0xFFFF
                {
                    // Binary content.
                    return None;
                }
                line.push(character);
                if !is_qt_space(character) && !found_non_white {
                    first_non_white = line.len();
                    found_non_white = true;
                }
                if pos >= decoded.len() {
                    break;
                }
                prev = cur;
                cur = Some(decoded[pos]);
                pos += 1;
                character = cur.unwrap_or('\0');
            }

            // The line-end switch always runs in 1.10.7 (not guarded by the
            // style being undefined) and always consumes the character after
            // a '\r'.
            match character {
                '\n' => {
                    if first_line_end_style.is_none() {
                        first_line_end_style = Some(LineEndStyle::Unix);
                    }
                }
                '\r' => {
                    // `(FileOffset)lastOffset < mDataSize`: the character
                    // count so far compared against the byte count, kept as
                    // written.
                    if (buffer.len() as i64) < raw.len() as i64 {
                        prev = cur;
                        if pos < decoded.len() {
                            cur = Some(decoded[pos]);
                            pos += 1;
                        } else {
                            cur = None;
                        }
                        if cur == Some('\n') {
                            if first_line_end_style.is_none() {
                                first_line_end_style = Some(LineEndStyle::Dos);
                            }
                        } else {
                            // Not a LF: the character read belongs to the
                            // next line (`skipNextRead`).
                            if first_line_end_style.is_none() {
                                first_line_end_style = None; // Undefined
                            }
                            skip_next_read = cur.is_some();
                        }
                    } else if first_line_end_style.is_none() {
                        first_line_end_style = None; // Undefined (old mac)
                    }
                }
                _ => {}
            }
            let character = cur.unwrap_or('\0');

            line_count += 1;
            lines.push(LineData {
                offset: buffer.len(),
                size: line.len(),
                first_non_white,
            });
            buffer.extend_from_slice(&line);
            if character == '\n' || character == '\r' || prev == Some('\r') {
                // kdiff3 internally uses only unix style endings.
                buffer.push('\n');
            }
        }

        // Process a trailing newline as if there were a blank non-terminated
        // line after it, but do nothing to the data buffer.
        if cur.is_some_and(|c| c == '\n' || c == '\r') {
            line_count += 1;
            lines.push(LineData {
                offset: buffer.len(),
                size: 0,
                first_non_white: 0,
            });
        }

        // The final sentinel entry.
        lines.push(LineData {
            offset: buffer.len(),
            size: 0,
            first_non_white: 0,
        });

        Some(Source {
            raw,
            data: buffer,
            lines,
            line_count,
            line_end_style: first_line_end_style.unwrap_or(LineEndStyle::Undefined),
            encoding,
            is_text: true,
        })
    }

    pub fn from_file(path: &std::path::Path) -> Result<Source, String> {
        let raw = std::fs::read(path).map_err(|error| error.to_string())?;
        Source::from_bytes(raw).ok_or_else(|| "Binary file".to_owned())
    }

    /// `SourceData::isBinaryEqualWith`.
    pub fn is_binary_equal_with(&self, other: &Source) -> bool {
        self.raw == other.raw
    }
}
