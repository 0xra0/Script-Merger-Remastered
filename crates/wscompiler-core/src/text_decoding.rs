//! Text decoding with the BOM precedence used by the original .NET code.

/// Decode UTF-16LE, UTF-16BE, or UTF-8 input, accepting and removing a BOM.
/// Invalid sequences are replaced with U+FFFD, matching .NET's default
/// replacement fallback for `Encoding.GetString`.
pub fn decode(data: &[u8]) -> String {
    if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xFE {
        return decode_utf16(&data[2..], true);
    }
    if data.len() >= 2 && data[0] == 0xFE && data[1] == 0xFF {
        return decode_utf16(&data[2..], false);
    }
    let skip = usize::from(data.starts_with(&[0xEF, 0xBB, 0xBF])) * 3;
    String::from_utf8_lossy(&data[skip..]).into_owned()
}

fn decode_utf16(data: &[u8], little_endian: bool) -> String {
    let mut units = Vec::with_capacity(data.len().div_ceil(2));
    for pair in data.as_chunks::<2>().0 {
        units.push(if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        });
    }
    let mut decoded = String::from_utf16_lossy(&units);
    if !data.len().is_multiple_of(2) {
        decoded.push('\u{FFFD}');
    }
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_utf8_bom() {
        assert_eq!(decode(&[0xEF, 0xBB, 0xBF, b'h', b'i']), "hi");
    }

    #[test]
    fn decodes_utf16_both_endiannesses() {
        assert_eq!(decode(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode(&[0xFE, 0xFF, 0, b'h', 0, b'i']), "hi");
    }

    #[test]
    fn replaces_odd_utf16_tail() {
        assert_eq!(decode(&[0xFF, 0xFE, b'A', 0, 0x42]), "A\u{FFFD}");
    }
}
