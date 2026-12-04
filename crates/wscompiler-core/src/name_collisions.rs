//! Engine 32-bit name-hash collision diagnostics ported from `NameCollisions.cs`.

use crate::bytecode::read_vlq;
use crate::compile_problem::Diagnostic;
use crate::script_blob::BlobError;
use crate::symbols::Symbols;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

pub struct NameCollisions;

impl NameCollisions {
    /// FNV-1a over UTF-8 bytes, matching the engine's name hash.
    pub fn hash(name: &str) -> u32 {
        name.as_bytes()
            .iter()
            .fold(2_166_136_261_u32, |hash, byte| {
                (hash ^ u32::from(*byte)).wrapping_mul(16_777_619)
            })
    }

    /// Report only collisions whose hash is present in the compiled blob's name table.
    /// Invalid/truncated name tables are returned as errors rather than silently ignored.
    pub fn find(blob: &[u8], symbols: &Symbols) -> Result<Vec<Diagnostic>, BlobError> {
        let mut names: BTreeMap<u32, Vec<String>> = BTreeMap::new();

        for name in symbols
            .classes
            .keys()
            .chain(symbols.enums.keys())
            .chain(symbols.enum_members.keys())
            .chain(symbols.functions.keys())
        {
            add_name(&mut names, name);
        }
        for class in symbols.classes.values() {
            for name in class.methods.keys().chain(class.fields.keys()) {
                add_name(&mut names, name);
            }
        }

        let emitted_names = read_name_table(blob)?;
        let mut emitted = HashSet::new();
        for name in emitted_names {
            let hash = Self::hash(&name);
            add_name(&mut names, &name);
            emitted.insert(hash);
        }

        let mut hashes: Vec<u32> = emitted.into_iter().collect();
        hashes.sort_unstable();
        let mut diagnostics = Vec::new();
        for hash in hashes {
            if let Some(bucket) = names.get(&hash).filter(|bucket| bucket.len() > 1) {
                let mut ordered = bucket.clone();
                ordered.sort_by(|left, right| ordinal_cmp(left, right));
                diagnostics.push(Diagnostic {
                    severity: "warning".to_owned(),
                    code: "N001".to_owned(),
                    file: None,
                    line: 0,
                    message: format!(
                        "Engine name hash collision 0x{hash:08X}: {}. Use distinct names to avoid the engine treating them as the same name.",
                        ordered.join(" / ")
                    ),
                });
            }
        }
        Ok(diagnostics)
    }
}

fn add_name(names: &mut BTreeMap<u32, Vec<String>>, name: &str) {
    let bucket = names.entry(NameCollisions::hash(name)).or_default();
    if !bucket.iter().any(|candidate| candidate == name) {
        bucket.push(name.to_owned());
    }
}

/// .NET StringComparer.Ordinal compares UTF-16 code units, not Unicode scalar values.
fn ordinal_cmp(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn read_name_table(blob: &[u8]) -> Result<Vec<String>, BlobError> {
    if blob.len() < 4 {
        return Err(BlobError("Truncated script blob.".to_owned()));
    }
    let offset_bytes: [u8; 4] = blob[blob.len() - 4..].try_into().unwrap();
    let offset = i32::from_le_bytes(offset_bytes);
    if offset < 0 {
        return Err(BlobError(
            "Invalid script blob name-table offset.".to_owned(),
        ));
    }
    let mut position = offset as usize;
    let count_bytes = blob
        .get(position..position.saturating_add(4))
        .ok_or_else(|| BlobError("Truncated script blob.".to_owned()))?;
    let count = i32::from_le_bytes(count_bytes.try_into().unwrap());
    position += 4;
    let mut names = Vec::new();
    for _ in 0..count.max(0) {
        let raw_length =
            read_vlq(blob, &mut position).map_err(|error| BlobError(error.to_string()))?;
        let length = raw_length
            .checked_abs()
            .ok_or_else(|| BlobError("Invalid string length.".to_owned()))?
            as usize;
        let end = position
            .checked_add(length)
            .ok_or_else(|| BlobError("Truncated string.".to_owned()))?;
        let bytes = blob
            .get(position..end)
            .ok_or_else(|| BlobError("Truncated string.".to_owned()))?;
        names.push(String::from_utf8_lossy(bytes).into_owned());
        position = end;
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::{ClassInfo, Symbols};

    fn blob_with_names(names: &[&str]) -> Vec<u8> {
        fn vlq(mut value: u32) -> Vec<u8> {
            let mut bytes = Vec::new();
            if value < 0x40 {
                bytes.push(value as u8);
                return bytes;
            }
            bytes.push(((value & 0x3f) as u8) | 0x40);
            value >>= 6;
            while value >= 0x80 {
                bytes.push(((value & 0x7f) as u8) | 0x80);
                value >>= 7;
            }
            bytes.push(value as u8);
            bytes
        }
        let mut bytes = vec![0, 0, 0, 0]; // preceding content
        let offset = bytes.len() as i32;
        bytes.extend_from_slice(&(names.len() as i32).to_le_bytes());
        for name in names {
            bytes.extend(vlq(name.len() as u32));
            bytes.extend_from_slice(name.as_bytes());
        }
        bytes.extend_from_slice(&offset.to_le_bytes());
        bytes
    }

    #[test]
    fn fnv1a_matches_known_vectors() {
        assert_eq!(NameCollisions::hash(""), 0x811C9DC5);
        assert_eq!(NameCollisions::hash("a"), 0xE40C292C);
    }

    #[test]
    fn only_emitted_name_hashes_produce_diagnostics() {
        // FNV-1a collision pair: "costarring" and "liquid".
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "costarring",
            ClassInfo::new("costarring".into(), "costarring".into(), None, false, 0),
        );
        let blob = blob_with_names(&["liquid"]);
        let diagnostics = NameCollisions::find(&blob, &symbols).unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert!(
            diagnostics[0].message.contains("costarring / liquid")
                || diagnostics[0].message.contains("liquid / costarring")
        );
    }

    #[test]
    fn ordinal_sort_uses_utf16_code_units_like_dotnet() {
        // U+10000 starts with a high surrogate, which sorts before U+E000 in .NET ordinal order.
        assert_eq!(ordinal_cmp("\u{10000}", "\u{E000}"), Ordering::Less);
    }

    #[test]
    fn rejects_truncated_name_table() {
        assert!(NameCollisions::find(&[0, 0, 0], &Symbols::default()).is_err());
    }
}
