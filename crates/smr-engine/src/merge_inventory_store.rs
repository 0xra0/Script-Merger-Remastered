//! Rust implementation of the C# merge-inventory persistence contract.
//!
//! This module ports `MergeInventoryStore.Read`, `Save` and
//! `LoadAndBackfillHashes`. The XML writer preserves the XmlSerializer element
//! order and IncludedMod attribute contract, and carries the opaque
//! BlobMergeState element through unchanged. Transaction-specific vanilla
//! baseline compaction is intentionally not performed here.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::merge_inventory::{
    local_name, InventoryFileHash, InventoryMerge, InventoryXmlError, MergeInventorySnapshot,
};
use quick_xml::events::Event;
use quick_xml::Reader;

static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

const XSI_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema-instance";
const XSD_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema";

#[derive(Debug)]
pub enum MergeInventoryStoreError {
    ExistingInventoryUnreadable(String),
    Xml(InventoryXmlError),
    Io(io::Error),
}

impl std::fmt::Display for MergeInventoryStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExistingInventoryUnreadable(message) => {
                write!(
                    f,
                    "Refusing to overwrite unreadable merge inventory: {message}"
                )
            }
            Self::Xml(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for MergeInventoryStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Xml(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::ExistingInventoryUnreadable(_) => None,
        }
    }
}

impl From<InventoryXmlError> for MergeInventoryStoreError {
    fn from(value: InventoryXmlError) -> Self {
        Self::Xml(value)
    }
}

impl From<io::Error> for MergeInventoryStoreError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Inventory store bound to the caller's current inventory path.
///
/// Unlike the WinForms `ForApplication` factory, the Rust engine receives an
/// explicit path from its platform layer. This avoids hidden current-directory
/// state and makes the store straightforward to test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeInventoryStore {
    file_path: PathBuf,
}

impl MergeInventoryStore {
    pub fn new(file_path: impl Into<PathBuf>) -> Self {
        Self {
            file_path: file_path.into(),
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    /// Read without modifying the inventory contents. If a previous Windows
    /// replacement was interrupted after moving the old file to `.bak`, restore
    /// that backup before interpreting a missing primary as an empty inventory.
    /// Malformed or unreadable existing files retain `load_error`.
    pub fn read(&self) -> MergeInventorySnapshot {
        match self.recover_backup_if_missing() {
            Ok(()) => MergeInventorySnapshot::read(&self.file_path),
            Err(error) => MergeInventorySnapshot {
                load_error: Some(error.to_string()),
                ..MergeInventorySnapshot::default()
            },
        }
    }

    fn recover_backup_if_missing(&self) -> io::Result<()> {
        match fs::symlink_metadata(&self.file_path) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let backup = append_suffix(&self.file_path, ".bak");
        match fs::symlink_metadata(&backup) {
            Ok(metadata) if metadata.file_type().is_file() => {
                fs::rename(&backup, &self.file_path)?;
                Ok(())
            }
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Merge inventory backup is not a regular file.",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Save the inventory using a flushed temporary file and a recoverable
    /// backup. An inventory that was read with an error is never overwritten.
    pub fn save(&self, inventory: &MergeInventorySnapshot) -> Result<(), MergeInventoryStoreError> {
        let mut snapshot = inventory.clone();
        self.save_with_vanilla(&mut snapshot, None)
    }

    /// `MergeInventoryStore.Save` with the selected vanilla scripts
    /// directory: when the inventory carries a merge state, the vanilla
    /// baseline is compacted into `Data` before writing, and the caller's
    /// snapshot picks up the compacted state like the C# in-memory update.
    pub fn save_with_vanilla(
        &self,
        inventory: &mut MergeInventorySnapshot,
        vanilla: Option<&str>,
    ) -> Result<(), MergeInventoryStoreError> {
        if let Some(error) = inventory.load_error.as_ref() {
            return Err(MergeInventoryStoreError::ExistingInventoryUnreadable(
                error.clone(),
            ));
        }

        let mut bytes = inventory.to_xml()?;

        if inventory.blob_merge_state_present {
            if let Some(vanilla) = vanilla.filter(|vanilla| !vanilla.trim().is_empty()) {
                bytes = crate::blob_merge_transaction::compact_vanilla_baseline(
                    &bytes,
                    vanilla,
                    &self.file_path.to_string_lossy(),
                )
                .map_err(|error| {
                    MergeInventoryStoreError::ExistingInventoryUnreadable(
                        error.message().to_owned(),
                    )
                })?;

                // Use the saved, compacted state in memory too.
                let compacted = MergeInventorySnapshot::from_xml(&bytes).map_err(|error| {
                    MergeInventoryStoreError::ExistingInventoryUnreadable(error.to_string())
                })?;
                inventory.blob_merge_state_present = compacted.blob_merge_state_present;
                inventory.blob_merge_state_xml = compacted.blob_merge_state_xml;
            }
        }

        atomic_replace(&self.file_path, &bytes)?;
        Ok(())
    }

    /// Backfill missing source hashes using the same precedence as C#:
    /// `SourceFilePath` first, then the caller-provided normal mod-path
    /// resolver. A failed read stops the backfill and leaves the loaded
    /// records available in memory; successful changes are saved best-effort.
    pub fn load_and_backfill_hashes<F>(&self, resolve_mod_file: F) -> MergeInventorySnapshot
    where
        F: Fn(&InventoryMerge, &InventoryFileHash) -> Option<PathBuf>,
    {
        let mut inventory = self.read();
        if inventory.load_error.is_some() {
            return inventory;
        }

        let mut added = false;
        for merge_index in 0..inventory.merges.len() {
            let merge_snapshot = inventory.merges[merge_index].clone();
            for source_index in 0..inventory.merges[merge_index].mods.len() {
                let source_snapshot = inventory.merges[merge_index].mods[source_index].clone();
                if source_snapshot.hash.is_some() {
                    continue;
                }

                let source_path = source_snapshot
                    .source_file_path
                    .as_deref()
                    .map(PathBuf::from)
                    .or_else(|| resolve_mod_file(&merge_snapshot, &source_snapshot));

                let Some(source_path) = source_path else {
                    continue;
                };
                if !source_path.is_file() {
                    continue;
                }

                match source_hash_file(&source_path) {
                    Ok(hash) => {
                        inventory.merges[merge_index].mods[source_index].hash = Some(hash);
                        added = true;
                    }
                    Err(_) => return inventory,
                }
            }
        }

        if added {
            // Match the C# behavior: retain the in-memory records even when
            // writing the newly discovered hashes fails.
            let _ = self.save(&inventory);
        }

        inventory
    }
}

/// Compute the original C# `Hasher.ComputeHash` value (xxHash32, seed 0).
///
/// This is intentionally separate from SHA-256: inventory `IncludedMod.Hash`
/// values are the legacy 32-bit xxHash strings, while merge manifests and
/// persistent cache envelopes use SHA-256.
pub fn source_hash_file(path: impl AsRef<Path>) -> io::Result<String> {
    const PRIME1: u32 = 2_654_435_761;
    const PRIME2: u32 = 2_246_822_519;
    const PRIME3: u32 = 3_266_489_917;
    const PRIME4: u32 = 668_265_263;
    const PRIME5: u32 = 374_761_393;

    fn round(accumulator: u32, input: u32) -> u32 {
        accumulator
            .wrapping_add(input.wrapping_mul(2_246_822_519))
            .rotate_left(13)
            .wrapping_mul(2_654_435_761)
    }

    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut position = 0u64;
    let mut v1 = PRIME1.wrapping_add(PRIME2);
    let mut v2 = PRIME2;
    let mut v3 = 0u32;
    let mut v4 = PRIME1;

    if length >= 16 {
        while position <= length - 16 {
            let mut word = [0u8; 4];
            file.read_exact(&mut word)?;
            v1 = round(v1, u32::from_le_bytes(word));
            file.read_exact(&mut word)?;
            v2 = round(v2, u32::from_le_bytes(word));
            file.read_exact(&mut word)?;
            v3 = round(v3, u32::from_le_bytes(word));
            file.read_exact(&mut word)?;
            v4 = round(v4, u32::from_le_bytes(word));
            position += 16;
        }
    }

    let mut hash = if length >= 16 {
        v1.rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18))
    } else {
        PRIME5
    };
    hash = hash.wrapping_add(length as u32);

    while position + 4 <= length {
        let mut word = [0u8; 4];
        file.read_exact(&mut word)?;
        hash = hash
            .wrapping_add(u32::from_le_bytes(word).wrapping_mul(PRIME3))
            .rotate_left(17)
            .wrapping_mul(PRIME4);
        position += 4;
    }

    while position < length {
        let mut byte = [0u8; 1];
        file.read_exact(&mut byte)?;
        hash = hash
            .wrapping_add(u32::from(byte[0]).wrapping_mul(PRIME5))
            .rotate_left(11)
            .wrapping_mul(PRIME1);
        position += 1;
    }

    hash ^= hash >> 15;
    hash = hash.wrapping_mul(PRIME2);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(PRIME3);
    hash ^= hash >> 16;

    // C# UInt32.ToString("X") uses uppercase hexadecimal without zero padding.
    Ok(format!("{hash:X}"))
}

impl MergeInventorySnapshot {
    /// Serialize the inventory exactly like the C# `XmlSerializer` default
    /// output: an XML declaration, two-space indentation with every element on
    /// its own line, attributes in class order, `<X />` for empty values and a
    /// re-indented BlobMergeState subtree. Custom root namespace declarations
    /// are dropped because the object model does not carry them, matching C#.
    /// BlobMergeState is appended after the Merge records.
    pub fn to_xml(&self) -> Result<Vec<u8>, InventoryXmlError> {
        if self.blob_merge_state_present && self.blob_merge_state_xml.is_none() {
            return Err(InventoryXmlError::InvalidBlobMergeState);
        }

        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        let mut output = String::new();
        output.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
        output.push_str(newline);
        output.push_str("<MergeInventory");
        append_xml_attribute(&mut output, "xmlns:xsi", XSI_NAMESPACE)?;
        append_xml_attribute(&mut output, "xmlns:xsd", XSD_NAMESPACE)?;
        output.push('>');

        for merge in &self.merges {
            output.push_str(newline);
            output.push_str("  <Merge>");
            append_indented_element(
                &mut output,
                newline,
                2,
                "RelativePath",
                &merge.relative_path,
            )?;

            for source in &merge.mods {
                output.push_str(newline);
                output.push_str("    <IncludedMod");
                append_optional_attribute(&mut output, "Hash", source.hash.as_deref())?;
                append_optional_attribute(
                    &mut output,
                    "BundleName",
                    source.bundle_name.as_deref(),
                )?;
                append_optional_attribute(
                    &mut output,
                    "SourceDirectory",
                    source.source_directory.as_deref(),
                )?;
                append_optional_attribute(
                    &mut output,
                    "SourceFilePath",
                    source.source_file_path.as_deref(),
                )?;
                append_optional_attribute(&mut output, "Origin", source.origin.as_deref())?;
                append_xml_attribute(&mut output, "ModIoId", &source.mod_io_id.to_string())?;
                output.push('>');
                if source.name.is_empty() {
                    output.push_str(" />");
                } else {
                    append_xml_text(&mut output, &source.name)?;
                    output.push_str("</IncludedMod>");
                }
            }

            if let Some(bundle_name) = merge.bundle_name.as_deref() {
                append_indented_element(&mut output, newline, 2, "BundleName", bundle_name)?;
            }
            append_indented_element(
                &mut output,
                newline,
                2,
                "MergedModName",
                &merge.merged_mod_name,
            )?;
            if let Some(blob_merge_id) = merge.blob_merge_id.as_deref() {
                append_indented_element(&mut output, newline, 2, "BlobMergeId", blob_merge_id)?;
            }
            output.push_str(newline);
            output.push_str("  </Merge>");
        }

        if let Some(state) = self.blob_merge_state_xml.as_deref() {
            // Validate the opaque subtree in its expected direct-child context
            // before appending it to the newly serialized document.
            let mut wrapped = b"<MergeInventory>".to_vec();
            wrapped.extend_from_slice(state);
            wrapped.extend_from_slice(b"</MergeInventory>");
            let parsed = MergeInventorySnapshot::from_xml(&wrapped)
                .map_err(|_| InventoryXmlError::InvalidBlobMergeState)?;
            if !parsed.blob_merge_state_present {
                return Err(InventoryXmlError::InvalidBlobMergeState);
            }
            // The C# XmlSerializer parses BlobMergeState into an XmlElement and
            // re-emits it through the indented writer, so byte-preserving the
            // original subtree would not match the reference output. Re-emit it
            // with the same indentation rules instead.
            output.push_str(newline);
            output.push_str("  ");
            append_indented_subtree(&mut output, newline, 1, state)?;
        }

        output.push_str(newline);
        output.push_str("</MergeInventory>");
        Ok(output.into_bytes())
    }
}

/// Append one element with inline text, indented on its own line. An empty
/// value becomes the self-closing `<Name />` form used by `XmlSerializer`.
fn append_indented_element(
    output: &mut String,
    newline: &str,
    depth: usize,
    name: &str,
    value: &str,
) -> Result<(), InventoryXmlError> {
    output.push_str(newline);
    push_indent(output, depth);
    output.push('<');
    output.push_str(name);
    if value.is_empty() {
        output.push_str(" />");
        return Ok(());
    }
    output.push('>');
    append_xml_text(output, value)?;
    output.push_str("</");
    output.push_str(name);
    output.push('>');
    Ok(())
}

fn push_indent(output: &mut String, depth: usize) {
    for _ in 0..depth {
        output.push_str("  ");
    }
}

/// Re-emit an opaque XML subtree with `XmlSerializer` indentation: elements
/// start on their own line unless text precedes them, an element that directly
/// contains text closes inline, and whitespace-only text between elements is
/// replaced by the indentation.
fn append_indented_subtree(
    output: &mut String,
    newline: &str,
    depth: usize,
    bytes: &[u8],
) -> Result<(), InventoryXmlError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    // The subtree is validated by the caller through `from_xml`; tolerate
    // unclosed documents here only if they cannot occur after validation.
    let mut has_content_at_depth: Vec<bool> = Vec::new();
    let mut pending_indent = false;
    let mut current_depth = depth;
    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(error) => return Err(InventoryXmlError::Xml(error.to_string())),
        };
        match event {
            Event::Start(start) => {
                if pending_indent {
                    output.push_str(newline);
                    push_indent(output, current_depth);
                }
                output.push('<');
                output.push_str(&local_name(start.name().as_ref()));
                for attribute in start.attributes().with_checks(false) {
                    let attribute =
                        attribute.map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                    output.push(' ');
                    output.push_str(&local_name(attribute.key.as_ref()));
                    output.push_str("=\"");
                    let value = attribute.decoded_and_normalized_value(
                        quick_xml::XmlVersion::Explicit1_0,
                        reader.decoder(),
                    );
                    match value {
                        Ok(value) => {
                            append_xml_attribute_value(output, &value)?;
                        }
                        Err(_) => {
                            // Keep the raw escaped bytes when re-decoding is
                            // not possible; the caller validated the subtree.
                            let raw = attribute.value;
                            output.push_str(&String::from_utf8_lossy(&raw));
                        }
                    }
                    output.push('"');
                }
                output.push('>');
                has_content_at_depth.push(false);
                pending_indent = true;
                current_depth += 1;
            }
            Event::Empty(start) => {
                if pending_indent {
                    output.push_str(newline);
                    push_indent(output, current_depth);
                }
                output.push('<');
                output.push_str(&local_name(start.name().as_ref()));
                for attribute in start.attributes().with_checks(false) {
                    let attribute =
                        attribute.map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                    output.push(' ');
                    output.push_str(&local_name(attribute.key.as_ref()));
                    output.push_str("=\"");
                    let raw = attribute.value;
                    output.push_str(&String::from_utf8_lossy(&raw));
                    output.push('"');
                }
                output.push_str(" />");
                pending_indent = true;
            }
            Event::Text(text) => {
                let raw = match text.xml_content(quick_xml::XmlVersion::Explicit1_0) {
                    Ok(value) => value,
                    Err(_) => return Err(InventoryXmlError::InvalidBlobMergeState),
                };
                let raw = raw.as_ref();
                if raw.chars().any(|character| !character.is_whitespace()) {
                    append_xml_text(output, raw)?;
                    if let Some(flag) = has_content_at_depth.last_mut() {
                        *flag = true;
                    }
                    pending_indent = false;
                }
            }
            Event::End(end) => {
                current_depth = current_depth.saturating_sub(1);
                let contains_text = has_content_at_depth.pop().unwrap_or(false);
                if contains_text {
                    output.push_str("</");
                    output.push_str(&local_name(end.name().as_ref()));
                    output.push('>');
                } else {
                    output.push_str(newline);
                    push_indent(output, current_depth);
                    output.push_str("</");
                    output.push_str(&local_name(end.name().as_ref()));
                    output.push('>');
                }
                pending_indent = true;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(())
}

fn append_xml_attribute_value(output: &mut String, value: &str) -> Result<(), InventoryXmlError> {
    for character in value.chars() {
        validate_xml_character(character)?;
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\t' => output.push_str("&#x9;"),
            '\n' => output.push_str("&#xA;"),
            '\r' => output.push_str("&#xD;"),
            value => output.push(value),
        }
    }
    Ok(())
}

fn append_optional_attribute(
    output: &mut String,
    name: &str,
    value: Option<&str>,
) -> Result<(), InventoryXmlError> {
    if let Some(value) = value {
        append_xml_attribute(output, name, value)?;
    }
    Ok(())
}

fn append_xml_attribute(
    output: &mut String,
    name: &str,
    value: &str,
) -> Result<(), InventoryXmlError> {
    output.push(' ');
    output.push_str(name);
    output.push_str("=\"");
    for character in value.chars() {
        validate_xml_character(character)?;
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\t' => output.push_str("&#x9;"),
            '\n' => output.push_str("&#xA;"),
            '\r' => output.push_str("&#xD;"),
            value => output.push(value),
        }
    }
    output.push('"');
    Ok(())
}

fn append_xml_text(output: &mut String, value: &str) -> Result<(), InventoryXmlError> {
    for character in value.chars() {
        validate_xml_character(character)?;
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            value => output.push(value),
        }
    }
    Ok(())
}

fn validate_xml_character(character: char) -> Result<(), InventoryXmlError> {
    let value = character as u32;
    let valid = matches!(value, 0x9 | 0xA | 0xD)
        || (0x20..=0xD7FF).contains(&value)
        || (0xE000..=0xFFFD).contains(&value)
        || (0x10000..=0x10FFFF).contains(&value);
    if valid {
        Ok(())
    } else {
        Err(InventoryXmlError::InvalidCharacter(value))
    }
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn atomic_replace(path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        fs::create_dir_all(parent)?;
    }

    let sequence = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let temporary = append_suffix(path, &format!(".{}.{}.tmp", std::process::id(), sequence));
    let backup = append_suffix(path, ".bak");

    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);

        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                if !metadata.file_type().is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Merge inventory path is not a regular file.",
                    ));
                }
                match fs::remove_file(&backup) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }

                #[cfg(unix)]
                {
                    // POSIX rename replaces an existing regular file atomically.
                    // Keep a copy as a recovery aid without first removing the live file.
                    fs::copy(path, &backup)?;
                    if let Err(error) = fs::rename(&temporary, path) {
                        let _ = fs::remove_file(&backup);
                        return Err(error);
                    }
                }

                #[cfg(windows)]
                {
                    // std::fs::rename does not replace an existing Windows file.
                    // Move it aside and restore it if publishing the new file fails.
                    fs::rename(path, &backup)?;
                    if let Err(error) = fs::rename(&temporary, path) {
                        let restore = fs::rename(&backup, path);
                        return match restore {
                            Ok(()) => Err(error),
                            Err(restore_error) => Err(io::Error::new(
                                error.kind(),
                                format!(
                                    "Inventory replacement failed ({error}); backup restoration also failed ({restore_error}). Backup retained at {}.",
                                    backup.display()
                                ),
                            )),
                        };
                    }
                }

                #[cfg(not(any(unix, windows)))]
                {
                    fs::rename(path, &backup)?;
                    if let Err(error) = fs::rename(&temporary, path) {
                        let restore = fs::rename(&backup, path);
                        return match restore {
                            Ok(()) => Err(error),
                            Err(restore_error) => Err(io::Error::new(
                                error.kind(),
                                format!(
                                    "Inventory replacement failed ({error}); backup restoration also failed ({restore_error}). Backup retained at {}.",
                                    backup.display()
                                ),
                            )),
                        };
                    }
                }

                let _ = fs::remove_file(&backup);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::rename(&temporary, path)?;
            }
            Err(error) => return Err(error),
        }

        if let Some(parent) = parent {
            if let Ok(directory) = File::open(parent) {
                let _ = directory.sync_all();
            }
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory::{InventoryChangeFlags, InventoryMergeKind};
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static NEXT_TEST_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEST_ID.fetch_add(1, AtomicOrdering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "smr-inventory-store-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn sample_inventory() -> MergeInventorySnapshot {
        let xml = br#"<?xml version="1.0" encoding="utf-8"?>
<MergeInventory xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <Merge>
    <RelativePath>scripts/A&amp;B.ws</RelativePath>
    <IncludedMod Hash="A1" BundleName="scripts.bundle" SourceDirectory="external" SourceFilePath="C:\Mods\A.ws" Origin="mod.io" ModIoId="42">Source&amp;Mod</IncludedMod>
    <MergedModName>modMerged</MergedModName>
    <BlobMergeId>blob-123</BlobMergeId>
  </Merge>
  <Merge>
    <RelativePath>archive.bundle</RelativePath>
    <BundleName>bundles/archive.bundle</BundleName>
    <MergedModName>modBundle</MergedModName>
  </Merge>
  <BlobMergeState><Manifest type="object"><Id type="string">blob-123</Id></Manifest></BlobMergeState>
</MergeInventory>"#;
        MergeInventorySnapshot::from_xml(xml).unwrap()
    }

    #[test]
    fn source_hash_matches_csharp_xxhash32_reference_vectors() {
        let root = temp_dir("xxhash-vectors");
        let vectors: [(&str, &[u8], &str); 4] = [
            ("empty", b"", "2CC5D05"),
            ("a", b"a", "550D7456"),
            ("abc", b"abc", "32D153FF"),
            ("hello", b"hello", "FB0077F9"),
        ];
        for (name, bytes, expected) in vectors {
            let path = root.join(name);
            fs::write(&path, bytes).unwrap();
            assert_eq!(source_hash_file(&path).unwrap(), expected, "{name}");
        }

        let stripe_path = root.join("sixteen-bytes");
        fs::write(&stripe_path, b"1234567890123456").unwrap();
        assert_eq!(source_hash_file(&stripe_path).unwrap(), "227FC14");

        let tail_path = root.join("multi-stripe-tail");
        let tail: Vec<u8> = (0u8..100).collect();
        fs::write(&tail_path, &tail).unwrap();
        assert_eq!(source_hash_file(&tail_path).unwrap(), "B4154AAE");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializer_round_trips_inventory_records_and_opaque_blob_state() {
        let inventory = sample_inventory();
        let serialized = inventory.to_xml().unwrap();
        let restored = MergeInventorySnapshot::from_xml(&serialized).unwrap();

        assert_eq!(restored.merges, inventory.merges);
        // The state subtree is re-indented like the C# XmlSerializer, so the
        // raw bytes change; re-serializing the restored snapshot must be
        // byte-stable though.
        assert_eq!(restored.to_xml().unwrap(), inventory.to_xml().unwrap());
        assert!(restored.blob_merge_state_present);
        assert_eq!(restored.merges[0].mods[0].mod_io_id, 42);
        assert_eq!(restored.merges[0].mods[0].name, "Source&Mod");
    }

    #[test]
    fn serializer_escapes_text_attributes_and_rejects_invalid_xml_characters() {
        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(InventoryMerge {
            relative_path: "scripts/A&B<test>.ws".into(),
            merged_mod_name: "mod\"quoted".into(),
            mods: vec![InventoryFileHash {
                name: "A&B <mod>".into(),
                source_file_path: Some("C:\\Mods\\A\"B.ws".into()),
                ..InventoryFileHash::default()
            }],
            ..InventoryMerge::default()
        });

        let xml = inventory.to_xml().unwrap();
        let parsed = MergeInventorySnapshot::from_xml(&xml).unwrap();
        assert_eq!(parsed.merges, inventory.merges);

        inventory.merges[0].relative_path.push('\u{0001}');
        assert!(matches!(
            inventory.to_xml(),
            Err(InventoryXmlError::InvalidCharacter(1))
        ));
    }

    #[test]
    fn store_reads_missing_inventory_as_empty_and_saves_serializer_shape() {
        let root = temp_dir("save");
        let path = root.join("Data").join("MergeInventory.xml");
        let store = MergeInventoryStore::new(&path);

        assert!(store.read().merges.is_empty());
        let inventory = sample_inventory();
        store.save(&inventory).unwrap();

        let bytes = fs::read(&path).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<MergeInventory"));
        assert!(text.contains("<IncludedMod"));
        assert!(text.contains("ModIoId=\"42\""));
        assert!(text.contains("<BlobMergeState>"));

        let restored = store.read();
        assert_eq!(restored.merges, inventory.merges);
        // The saved state subtree is re-indented by the serializer; the
        // re-serialized bytes must stay stable across a save/read cycle.
        assert_eq!(restored.to_xml().unwrap(), inventory.to_xml().unwrap());
        assert!(!path.with_file_name("MergeInventory.xml.bak").exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_existing_inventory_is_never_overwritten() {
        let root = temp_dir("unreadable");
        let path = root.join("MergeInventory.xml");
        fs::write(&path, b"<MergeInventory><Merge>").unwrap();
        let store = MergeInventoryStore::new(&path);
        let mut inventory = store.read();
        assert!(inventory.load_error.is_some());

        inventory.merges.push(InventoryMerge {
            relative_path: "new.ws".into(),
            ..InventoryMerge::default()
        });
        assert!(matches!(
            store.save(&inventory),
            Err(MergeInventoryStoreError::ExistingInventoryUnreadable(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"<MergeInventory><Merge>");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_restores_backup_when_primary_was_lost_during_replacement() {
        let root = temp_dir("backup-recovery");
        let path = root.join("MergeInventory.xml");
        let backup = append_suffix(&path, ".bak");
        fs::write(&backup, sample_inventory().to_xml().unwrap()).unwrap();

        let store = MergeInventoryStore::new(&path);
        let restored = store.read();

        assert_eq!(restored.merges, sample_inventory().merges);
        assert!(path.is_file());
        assert!(!backup.exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn save_replaces_existing_inventory_and_cleans_backup() {
        let root = temp_dir("replace");
        let path = root.join("MergeInventory.xml");
        fs::write(&path, b"<MergeInventory/>").unwrap();
        let store = MergeInventoryStore::new(&path);
        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(InventoryMerge {
            relative_path: "next.ws".into(),
            merged_mod_name: "modMerged".into(),
            ..InventoryMerge::default()
        });

        store.save(&inventory).unwrap();
        assert_eq!(store.read().merges, inventory.merges);
        assert!(!append_suffix(&path, ".bak").exists());
        assert!(!append_suffix(&path, ".tmp").exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backfill_adds_missing_hashes_and_preserves_existing_hashes() {
        let root = temp_dir("backfill");
        let source_path = root.join("source.ws");
        fs::write(&source_path, b"class Source {}\n").unwrap();
        let path = root.join("MergeInventory.xml");
        let xml = format!(
            "<MergeInventory><Merge><RelativePath>source.ws</RelativePath><IncludedMod Hash=\"KEEP\">Known</IncludedMod><IncludedMod SourceFilePath=\"{}\">MissingHash</IncludedMod><MergedModName>modMerged</MergedModName></Merge></MergeInventory>",
            source_path.to_string_lossy().replace('&', "&amp;").replace('"', "&quot;")
        );
        fs::write(&path, xml).unwrap();

        let store = MergeInventoryStore::new(&path);
        let loaded = store.load_and_backfill_hashes(|_, _| None);
        assert_eq!(loaded.merges[0].mods[0].hash.as_deref(), Some("KEEP"));
        let expected = source_hash_file(&source_path).unwrap();
        assert_eq!(
            loaded.merges[0].mods[1].hash.as_deref(),
            Some(expected.as_str())
        );

        let persisted = store.read();
        assert_eq!(persisted.merges[0].mods, loaded.merges[0].mods);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolver_supplies_the_normal_mod_path_when_source_file_path_is_absent() {
        let root = temp_dir("resolver");
        let resolved = root.join("resolved.ws");
        fs::write(&resolved, b"class Resolved {}\n").unwrap();
        let path = root.join("MergeInventory.xml");
        fs::write(
            &path,
            r#"<MergeInventory><Merge><RelativePath>file.ws</RelativePath><IncludedMod>Source</IncludedMod><MergedModName>modMerged</MergedModName></Merge></MergeInventory>"#,
        )
        .unwrap();

        let store = MergeInventoryStore::new(&path);
        let loaded = store.load_and_backfill_hashes(|_, _| Some(resolved.clone()));
        let expected = source_hash_file(&resolved).unwrap();
        assert_eq!(
            loaded.merges[0].mods[0].hash.as_deref(),
            Some(expected.as_str())
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn change_tracking_matches_inventory_collection_categories() {
        let mut inventory = MergeInventorySnapshot::default();
        inventory.add_merge(InventoryMerge {
            relative_path: "A.ws".into(),
            ..InventoryMerge::default()
        });
        assert!(inventory.change_flags.scripts_changed);
        inventory.clear_change_tracking();

        inventory.add_merge(InventoryMerge {
            relative_path: "A.xml".into(),
            ..InventoryMerge::default()
        });
        assert!(inventory.change_flags.xml_changed);
        inventory.clear_change_tracking();

        inventory.add_merge(InventoryMerge {
            relative_path: "archive.bundle".into(),
            bundle_name: Some("archive.bundle".into()),
            ..InventoryMerge::default()
        });
        assert!(inventory.change_flags.bundle_changed);
        inventory.clear_change_tracking();

        inventory.add_merge(InventoryMerge {
            relative_path: "precompiled.rsblob".into(),
            blob_merge_id: Some("id".into()),
            ..InventoryMerge::default()
        });
        assert!(!inventory.has_changed());
        assert_eq!(
            inventory.merges.last().unwrap().kind(),
            InventoryMergeKind::PrecompiledScript
        );
        assert_eq!(inventory.change_flags, InventoryChangeFlags::default());
    }

    #[test]
    fn removing_a_record_marks_its_category_and_out_of_range_is_noop() {
        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(InventoryMerge {
            relative_path: "A.xml".into(),
            ..InventoryMerge::default()
        });
        assert!(inventory.remove_merge(9).is_none());
        assert!(inventory.remove_merge(0).is_some());
        assert!(inventory.change_flags.xml_changed);
    }

    #[test]
    fn backfill_skips_missing_files_and_does_not_create_hashes_for_them() {
        let root = temp_dir("missing");
        let path = root.join("MergeInventory.xml");
        fs::write(
            &path,
            r#"<MergeInventory><Merge><RelativePath>A.ws</RelativePath><IncludedMod>Missing</IncludedMod><MergedModName>modMerged</MergedModName></Merge></MergeInventory>"#,
        )
        .unwrap();
        let store = MergeInventoryStore::new(&path);
        let inventory = store.load_and_backfill_hashes(|_, _| Some(root.join("missing.ws")));
        assert!(inventory.merges[0].mods[0].hash.is_none());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod vanilla_compaction_tests {
    use super::*;
    use crate::merge_inventory::{InventoryFileHash, InventoryMerge};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-inv-store-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn merge(relative: &str, merged_mod: &str) -> InventoryMerge {
        InventoryMerge {
            relative_path: relative.to_owned(),
            bundle_name: None,
            merged_mod_name: merged_mod.to_owned(),
            blob_merge_id: None,
            mods: vec![InventoryFileHash {
                hash: Some("hash".to_owned()),
                bundle_name: None,
                source_directory: None,
                source_file_path: None,
                origin: None,
                mod_io_id: 0,
                name: "modA".to_owned(),
                is_outdated: false,
            }],
        }
    }

    #[test]
    fn save_without_vanilla_behaves_like_the_plain_save() {
        let root = unique_root("plain");
        let store = MergeInventoryStore::new(root.join("Data").join("MergeInventory.xml"));
        let mut inventory = MergeInventorySnapshot::default();
        inventory.merges.push(merge("a.ws", "modA"));

        store.save(&inventory).unwrap();
        assert_eq!(store.read().merges.len(), 1);

        let mut mutable = inventory.clone();
        store.save_with_vanilla(&mut mutable, None).unwrap();
        assert_eq!(store.read().merges.len(), 1);
        // No merge state means nothing was compacted.
        assert!(!mutable.blob_merge_state_present);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_state_bearing_inventory_compacts_against_the_vanilla_directory() {
        let root = unique_root("compact");
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let store = MergeInventoryStore::new(data.join("MergeInventory.xml"));

        // A vanilla scripts tree with one script.
        let vanilla = root.join("content").join("content0").join("scripts");
        std::fs::create_dir_all(vanilla.join("community")).unwrap();
        std::fs::write(vanilla.join("community").join("a.ws"), b"function A() {}").unwrap();

        // A manifest whose input lives inside the vanilla tree.
        let mut manifest = crate::blob_merge_transaction::tests::valid_manifest(
            &root.join("Mods").to_string_lossy(),
        );
        manifest.inputs = vec![crate::merge_build::MergeInputFile {
            path: vanilla
                .join("community")
                .join("a.ws")
                .to_string_lossy()
                .replace('\\', "/"),
            sha256: crate::merge_build::hash_bytes(b"function A() {}"),
            suppressed_path: None,
            read_path: None,
        }];
        let applied = crate::blob_merge_transaction::AppliedBlobMerge {
            manifest,
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: Some(crate::blob_merge_transaction::MergeSidecarState {
                path: data
                    .join("MergeInventory.xml")
                    .to_string_lossy()
                    .into_owned(),
                applied_hash: String::new(),
                previous: None,
            }),
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: true,
        };
        let spliced = crate::blob_merge_transaction::set_inventory_state(
            &MergeInventorySnapshot::from_xml(
                b"<?xml version=\"1.0\"?><MergeInventory><Merges></Merges></MergeInventory>",
            )
            .unwrap()
            .to_xml()
            .unwrap(),
            Some(&applied),
        )
        .unwrap();
        let mut inventory = MergeInventorySnapshot::from_xml(&spliced).unwrap();
        assert!(inventory.blob_merge_state_present);

        // Saving with the vanilla directory compacts the baseline into the
        // saved state and updates the in-memory snapshot.
        store
            .save_with_vanilla(
                &mut inventory,
                Some(
                    &root
                        .join("content")
                        .join("content0")
                        .join("scripts")
                        .to_string_lossy(),
                ),
            )
            .unwrap();

        let saved = std::fs::read(data.join("MergeInventory.xml")).unwrap();
        let applied = crate::blob_merge_transaction::read_inventory_state(&saved)
            .expect("the saved state parses");
        // The saved state carries a baseline with one vanilla entry.
        let baseline = applied
            .manifest
            .vanilla_baseline
            .expect("baseline compacted");
        assert_eq!(baseline.count, 1);
        // The in-memory snapshot kept the compacted state.
        assert!(inventory.blob_merge_state_present);

        // Saving without a vanilla directory leaves the state untouched.
        let mut again = store.read();
        let before = again.blob_merge_state_xml.clone();
        store.save_with_vanilla(&mut again, None).unwrap();
        assert_eq!(again.blob_merge_state_xml, before);

        std::fs::remove_dir_all(&root).unwrap();
    }
}
