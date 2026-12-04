//! WitcherScript tokenizer ported from `Standalone/Lexer.cs`.
//!
//! The scanner walks UTF-16 code units rather than UTF-8 bytes so token
//! positions, line handling and ASCII punctuation matching follow .NET string
//! indexing. Rust strings cannot represent isolated UTF-16 surrogates; those
//! malformed inputs are replaced with U+FFFD when token text is materialized.

use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokKind {
    Ident,
    Int,
    Float,
    Str,
    Name,
    Punct,
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokKind,
    pub text: String,
    pub line: i32,
    pub int: i64,
    pub float: f32,
}

impl Token {
    fn new(kind: TokKind, text: String, line: i32) -> Self {
        Self {
            kind,
            text,
            line,
            int: 0,
            float: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptSyntaxException {
    pub message: String,
    pub line: i32,
}

impl ScriptSyntaxException {
    fn new(message: impl Into<String>, line: i32) -> Self {
        Self {
            message: message.into(),
            line,
        }
    }
}

impl fmt::Display for ScriptSyntaxException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for ScriptSyntaxException {}

const PUNCTS: &[&str] = &[
    "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "==", "!=", "<=", ">=", "&&", "||", "{",
    "}", "(", ")", "[", "]", ";", ":", ",", ".", "=", "<", ">", "+", "-", "*", "/", "%", "!", "&",
    "|", "^", "~", "?", "@",
];

/// Tokenize a source string. Lenient mode skips unsupported characters and is
/// intended only for declaration scans.
pub fn tokenize(source: &str, lenient: bool) -> Result<Vec<Token>, ScriptSyntaxException> {
    let units: Vec<u16> = source.encode_utf16().collect();
    let mut tokens = Vec::new();
    let mut position = 0_usize;
    let mut line = 1_i32;
    let length = units.len();

    while position < length {
        let current = units[position];
        if current == b'\n' as u16 {
            line += 1;
            position += 1;
            continue;
        }
        if is_whitespace(current) || current > 127 && !is_letter(current) {
            position += 1;
            continue;
        }
        if current == b'/' as u16 && position + 1 < length && units[position + 1] == b'/' as u16 {
            while position < length && units[position] != b'\n' as u16 {
                position += 1;
            }
            continue;
        }
        if current == b'/' as u16 && position + 1 < length && units[position + 1] == b'*' as u16 {
            position += 2;
            while position < length
                && !(units[position] == b'*' as u16
                    && position + 1 < length
                    && units[position + 1] == b'/' as u16)
            {
                if units[position] == b'\n' as u16 {
                    line += 1;
                }
                position += 1;
            }
            // The C# lexer advances two units even for an unterminated block comment.
            position = position.saturating_add(2);
            continue;
        }

        let start = position;
        let token_line = line;
        if is_ident_start(current) {
            while position < length && is_ident_part(units[position]) {
                position += 1;
            }
            tokens.push(Token::new(
                TokKind::Ident,
                utf16_to_string(&units[start..position]),
                token_line,
            ));
        } else if is_ascii_digit(current)
            || current == b'.' as u16
                && position + 1 < length
                && is_ascii_digit(units[position + 1])
        {
            tokens.push(lex_number(&units, &mut position, token_line)?);
        } else if current == b'"' as u16 || current == b'\'' as u16 {
            let text = lex_quoted(&units, &mut position, current, &mut line)?;
            if current == b'\'' as u16
                && !lenient
                && text.encode_utf16().any(|value| {
                    !is_ident_part(value) && value != b' ' as u16 && value != b'.' as u16
                })
            {
                return Err(ScriptSyntaxException::new(
                    "Name literal may contain only ASCII letters, digits, underscores, spaces and dots.",
                    token_line,
                ));
            }
            tokens.push(Token::new(
                if current == b'"' as u16 {
                    TokKind::Str
                } else {
                    TokKind::Name
                },
                text,
                token_line,
            ));
        } else {
            let punct = PUNCTS.iter().find(|punct| {
                let punct_units: Vec<u16> = punct.encode_utf16().collect();
                units
                    .get(position..position + punct_units.len())
                    .is_some_and(|candidate| candidate == punct_units.as_slice())
            });
            if let Some(punct) = punct {
                position += punct.encode_utf16().count();
                tokens.push(Token::new(TokKind::Punct, (*punct).to_owned(), token_line));
            } else if lenient {
                position += 1;
            } else {
                let character = utf16_to_string(&[current]);
                return Err(ScriptSyntaxException::new(
                    format!("unexpected character '{character}'"),
                    line,
                ));
            }
        }
    }

    tokens.push(Token::new(TokKind::Eof, String::new(), line));
    Ok(tokens)
}

fn is_ascii_digit(value: u16) -> bool {
    (b'0' as u16..=b'9' as u16).contains(&value)
}

fn is_ascii_hex_digit(value: u16) -> bool {
    is_ascii_digit(value)
        || (b'a' as u16..=b'f' as u16).contains(&value)
        || (b'A' as u16..=b'F' as u16).contains(&value)
}

fn is_ident_start(value: u16) -> bool {
    (b'a' as u16..=b'z' as u16).contains(&value)
        || (b'A' as u16..=b'Z' as u16).contains(&value)
        || value == b'_' as u16
}

fn is_ident_part(value: u16) -> bool {
    is_ident_start(value) || is_ascii_digit(value)
}

fn is_whitespace(value: u16) -> bool {
    char::from_u32(u32::from(value)).is_some_and(|character| character.is_whitespace())
}

fn is_letter(value: u16) -> bool {
    // Rust's Alphabetic property is the closest std-only equivalent to
    // Char.IsLetter for valid BMP scalar values.
    char::from_u32(u32::from(value)).is_some_and(|character| character.is_alphabetic())
}

fn utf16_to_string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn lex_number(
    source: &[u16],
    position: &mut usize,
    line: i32,
) -> Result<Token, ScriptSyntaxException> {
    let start = *position;
    let length = source.len();
    if source[*position] == b'0' as u16
        && *position + 1 < length
        && matches!(source[*position + 1], 0x78 | 0x58)
    {
        *position += 2;
        while *position < length && is_ascii_hex_digit(source[*position]) {
            *position += 1;
        }
        let digits = utf16_to_string(&source[start + 2..*position]);
        let value = u64::from_str_radix(&digits, 16)
            .map_err(|error| ScriptSyntaxException::new(error.to_string(), line))?
            as i64;
        return Ok(Token {
            kind: TokKind::Int,
            text: utf16_to_string(&source[start..*position]),
            line,
            int: value,
            float: 0.0,
        });
    }

    let mut is_float = false;
    while *position < length
        && (is_ascii_digit(source[*position]) || source[*position] == b'.' as u16)
    {
        is_float |= source[*position] == b'.' as u16;
        *position += 1;
    }

    if *position < length
        && matches!(source[*position], 0x65 | 0x45)
        && *position + 1 < length
        && (is_ascii_digit(source[*position + 1])
            || matches!(source[*position + 1], 0x2B | 0x2D)
                && *position + 2 < length
                && is_ascii_digit(source[*position + 2]))
    {
        is_float = true;
        *position += 2;
        while *position < length && is_ascii_digit(source[*position]) {
            *position += 1;
        }
    }

    let digits = utf16_to_string(&source[start..*position]);
    if *position < length && matches!(source[*position], 0x66 | 0x46) {
        *position += 1;
        is_float = true;
    }
    let text = utf16_to_string(&source[start..*position]);

    if is_float {
        let value = digits
            .parse::<f32>()
            .map_err(|_| ScriptSyntaxException::new(format!("bad float '{digits}'"), line))?;
        Ok(Token {
            kind: TokKind::Float,
            text,
            line,
            int: 0,
            float: value,
        })
    } else {
        let value = digits
            .parse::<i64>()
            .map_err(|_| ScriptSyntaxException::new(format!("bad int '{digits}'"), line))?;
        Ok(Token {
            kind: TokKind::Int,
            text,
            line,
            int: value,
            float: 0.0,
        })
    }
}

fn lex_quoted(
    source: &[u16],
    position: &mut usize,
    quote: u16,
    line: &mut i32,
) -> Result<String, ScriptSyntaxException> {
    let mut text = Vec::new();
    *position += 1;
    while *position < source.len() && source[*position] != quote {
        let current = source[*position];
        if current == b'\\' as u16 && *position + 1 < source.len() {
            let next = source[*position + 1];
            if next == b'\n' as u16 {
                *line += 1;
            }
            if next == quote {
                text.push(quote);
            } else {
                text.push(current);
                text.push(next);
            }
            *position += 2;
            continue;
        }
        if current == b'\n' as u16 {
            *line += 1;
        }
        text.push(current);
        *position += 1;
    }
    if *position >= source.len() {
        return Err(ScriptSyntaxException::new("unterminated literal", *line));
    }
    *position += 1;
    Ok(utf16_to_string(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_identifiers_numbers_and_longest_punctuation() {
        let tokens = tokenize("player+=12; speed=1.25e+2f;", false).unwrap();
        assert_eq!(tokens[0].kind, TokKind::Ident);
        assert_eq!(tokens[1].text, "+=");
        assert_eq!(tokens[2].int, 12);
        assert_eq!(tokens[6].float, 125.0);
        assert_eq!(tokens.last().unwrap().kind, TokKind::Eof);
    }

    #[test]
    fn tokenizes_hex_as_signed_twos_complement() {
        let tokens = tokenize("0xFFFFFFFFFFFFFFFF", false).unwrap();
        assert_eq!(tokens[0].int, -1);
    }

    #[test]
    fn handles_comments_and_tracks_lines() {
        let tokens = tokenize("// one\n/* two\n three */\nname", false).unwrap();
        assert_eq!(tokens[0].text, "name");
        assert_eq!(tokens[0].line, 4);
    }

    #[test]
    fn decodes_escaped_quotes_but_preserves_other_escapes() {
        let tokens = tokenize("\"a\\\"b\\n\"", false).unwrap();
        assert_eq!(tokens[0].text, "a\"b\\n");
    }

    #[test]
    fn validates_name_literal_characters_unless_lenient() {
        assert!(tokenize("'a/b'", false).is_err());
        assert_eq!(tokenize("'a/b'", true).unwrap()[0].text, "a/b");
    }

    #[test]
    fn lenient_mode_skips_unknown_characters() {
        assert!(tokenize("$resource", false).is_err());
        assert_eq!(tokenize("$resource", true).unwrap()[0].text, "resource");
    }
}
