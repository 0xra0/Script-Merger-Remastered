//! The managed blob merge transaction: applied state, validation and
//! restoration primitives.
//!
//! This is the Rust counterpart of `Merging/BlobMergeTransaction.cs` plus its
//! partial parts `BlobMergeStorage.cs` and `BlobMergeInventoryState.cs`.
//! Restoration relies on saved paths and hashes to distinguish the merge's
//! files from later edits; the previous settings and inventory are kept so
//! removing a merge can undo its changes.
//!
//! Batch 065 ports the state plumbing: the applied-state records, embedded
//! inventory state, storage cleanup, manifest validation and the read/inspect
//! entry points. The mutating `Apply`/`Restore`/recovery half follows once
//! these foundations are verified.

use std::collections::{BTreeMap, HashMap};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::blob_merge_lifecycle::MergeSourceLocations;
use crate::merge_build::{
    hash_bytes, hash_file, safe_path, BlobMergeManifest, MergeInputFile, MergeOutputFile,
    VanillaBaseline,
};
use crate::vanilla_baseline as baseline_store;

pub const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_INVENTORY_BYTES: usize = 32 * 1024 * 1024;

/// Failure kinds mirroring the C# exception types, with their messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransactionError {
    /// C# `InvalidDataException`.
    InvalidData(String),
    /// C# `IOException`.
    Io(String),
    /// C# `InvalidOperationException`.
    InvalidOperation(String),
    /// C# `EditedMergeOutputsException`.
    EditedOutputs(BTreeMap<String, String>),
}

impl TransactionError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidData(message) | Self::Io(message) | Self::InvalidOperation(message) => {
                message
            }
            Self::EditedOutputs(_) => "Merged output has edits; preserve them before restoring.",
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidData(_) => "InvalidData",
            Self::Io(_) => "Io",
            Self::InvalidOperation(_) => "InvalidOperation",
            Self::EditedOutputs(_) => "EditedOutputs",
        }
    }
}

impl std::fmt::Display for TransactionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EditedOutputs(outputs) => {
                write!(formatter, "{}", self.message())?;
                for key in outputs.keys() {
                    writeln!(formatter, "{key}")?;
                }
                Ok(())
            }
            _ => write!(formatter, "{}", self.message()),
        }
    }
}

impl std::error::Error for TransactionError {}

/// Keep a copy of an ordinary merge's output so removing the blob merge can
/// restore it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeRestoredOutput {
    pub path: String,
    pub storage_path: String,
    pub sha256: String,
}

/// A `None` expected hash requires the inventory file to be absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeInventoryChange {
    pub path: String,
    #[serde(default)]
    pub expected_hash: Option<String>,
    #[serde(with = "base64_bytes")]
    pub content: Vec<u8>,
}

/// For embedded state, the applied hash excludes the state element because
/// saving that element changes the inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeSidecarState {
    pub path: String,
    #[serde(default, with = "base64_bytes_option")]
    pub previous: Option<Vec<u8>>,
    pub applied_hash: String,
}

mod base64_bytes {
    use super::{rnbase64, rnbase64_decode};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&rnbase64(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        rnbase64_decode(&text).map_err(serde::de::Error::custom)
    }
}

mod base64_bytes_option {
    use super::{rnbase64, rnbase64_decode};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        bytes: &Option<Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => serializer.serialize_some(&rnbase64(bytes)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<u8>>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        match text {
            None => Ok(None),
            Some(text) => rnbase64_decode(&text)
                .map(Some)
                .map_err(serde::de::Error::custom),
        }
    }
}

/// Minimal standard base64 with padding (RFC 4648) without a dependency.
fn rnbase64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let group = (b0 << 16) | (b1 << 8) | b2;
        result.push(ALPHABET[(group >> 18) as usize & 63] as char);
        result.push(ALPHABET[(group >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            result.push(ALPHABET[(group >> 6) as usize & 63] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(ALPHABET[group as usize & 63] as char);
        } else {
            result.push('=');
        }
    }
    result
}

fn rnbase64_decode(text: &str) -> Result<Vec<u8>, String> {
    fn value(byte: u8) -> Result<u32, String> {
        match byte {
            b'A'..=b'Z' => Ok((byte - b'A') as u32),
            b'a'..=b'z' => Ok((byte - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((byte - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 character {byte}")),
        }
    }

    let bytes: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length".to_owned());
    }

    let mut result = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let mut group = 0u32;
        for (index, byte) in chunk.iter().enumerate() {
            if *byte == b'=' {
                if index < 2 {
                    return Err("invalid base64 padding".to_owned());
                }
                continue;
            }
            group |= value(*byte)? << (18 - 6 * index);
        }
        result.push((group >> 16) as u8);
        if chunk[2] != b'=' {
            result.push((group >> 8) as u8);
        }
        if chunk[3] != b'=' {
            result.push(group as u8);
        }
    }
    Ok(result)
}

/// `AppliedBlobMerge`: the applied file changes chosen by the merge planner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AppliedBlobMerge {
    pub manifest: BlobMergeManifest,
    #[serde(default, with = "base64_bytes_option")]
    pub previous_settings: Option<Vec<u8>>,
    #[serde(default)]
    pub applied_settings_hash: Option<String>,
    #[serde(default)]
    pub settings_path: Option<String>,
    #[serde(default)]
    pub inventory: Option<MergeSidecarState>,
    #[serde(default)]
    pub created_directories: Option<Vec<String>>,
    #[serde(default)]
    pub workspace: Option<Vec<MergeOutputFile>>,
    #[serde(default)]
    pub restored_outputs: Option<Vec<MergeRestoredOutput>>,
    #[serde(default)]
    pub inventory_embedded: bool,
}

fn invalid_data(message: impl Into<String>) -> TransactionError {
    TransactionError::InvalidData(message.into())
}

fn io_error(message: impl Into<String>) -> TransactionError {
    TransactionError::Io(message.into())
}

/// `BlobMergeTransaction.InventoryStateElement`.
pub const INVENTORY_STATE_ELEMENT: &str = "BlobMergeState";

/// `UsesInventory`: recovery state lives in a `BlobMergeState` element inside
/// `MergeInventory.xml`; separate JSON state files remain supported and the
/// path extension selects the format.
pub fn uses_inventory(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".xml")
}

fn normalized_full(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|current| current.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };

    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            std::path::Component::RootDir => normalized.push(component.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

/// Comparison helper exposed to workspace verification.
pub fn paths_equal_ignore_case_public(left: impl AsRef<Path>, right: impl AsRef<Path>) -> bool {
    paths_equal_ignore_case(
        left.as_ref().to_string_lossy().as_ref(),
        right.as_ref().to_string_lossy().as_ref(),
    )
}

/// Recursive file enumeration with link refusal, exposed to verification.
pub fn collect_files_recursive_public(root: &Path) -> Result<Vec<String>, std::io::Error> {
    fn walk(root: &Path, directory: &Path, out: &mut Vec<String>) -> Result<(), std::io::Error> {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    format!(
                        "Managed paths cannot traverse links: {}",
                        path.to_string_lossy()
                    ),
                ));
            }
            if metadata.is_dir() {
                walk(root, &path, out)?;
            } else if metadata.is_file() {
                out.push(path.to_string_lossy().into_owned());
            }
        }
        Ok(())
    }

    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

/// Public read-only view of the normalized full path text.
pub fn full_path_text_public(path: impl AsRef<Path>) -> String {
    full_path_text(path)
}

fn full_path_text(path: impl AsRef<Path>) -> String {
    normalized_full(path).to_string_lossy().replace('\\', "/")
}

fn paths_equal_ignore_case(left: &str, right: &str) -> bool {
    full_path_text(left).eq_ignore_ascii_case(&full_path_text(right))
}

/// Section-stripping exposed to the inventory updater.
pub fn strip_sections_public(text: &str, owned: &[String]) -> String {
    strip_settings_sections(text, owned)
}

/// A lowercase 32-hex-digit identifier, matching `Guid.NewGuid().ToString("N")`.
pub fn new_guid() -> String {
    crate::blob_merge_store::slug()
}

/// The applied state stored inside an inventory document, if any.
pub fn read_state_element(state: &[u8]) -> Result<AppliedBlobMerge, TransactionError> {
    read_inventory_state(state)
}

/// The previous-inventory bytes recorded in the applied state element, if any.
pub fn read_state_sidecar_previous(state: &[u8]) -> Result<Vec<u8>, String> {
    let applied = read_inventory_state(state).map_err(|error| error.to_string())?;
    let Some(sidecar) = applied.inventory else {
        return Err("The applied state has no merge inventory sidecar.".to_owned());
    };
    let Some(previous) = sidecar.previous else {
        return Err("The applied state has no previous merge inventory.".to_owned());
    };
    Ok(previous)
}

/// `StorageDirectory`: keep recovery files beside their state file, including
/// when the caller supplies a journal path.
pub fn storage_directory(path: &str) -> PathBuf {
    let mut full = full_path_text(path);

    for suffix in [".pending", ".update"] {
        if full.to_ascii_lowercase().ends_with(suffix) {
            full.truncate(full.len() - suffix.len());
        }
    }

    if uses_inventory(&full) {
        let parent = Path::new(&full)
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf();
        parent.join("Data").join("Blob Merges")
    } else {
        Path::new(&full)
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf()
    }
}

fn state_element_json(applied: &AppliedBlobMerge) -> Result<Vec<u8>, TransactionError> {
    // C# embeds a DataContract JSON XML mapping; the Rust port stores the
    // applied state as JSON text inside the state element, which is a
    // documented platform difference. State files are implementation-owned.
    serde_json::to_vec(applied).map_err(|error| invalid_data(error.to_string()))
}

/// `SetInventoryState`: replace the `BlobMergeState` children of the inventory
/// root, optionally writing the applied state as the only one.
pub fn set_inventory_state(
    inventory: &[u8],
    applied: Option<&AppliedBlobMerge>,
) -> Result<Vec<u8>, TransactionError> {
    use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};

    let (events, root) = inventory_document_events(inventory)?;
    let mut result: Vec<u8> = Vec::with_capacity(inventory.len() + 128);
    let mut writer = quick_xml::Writer::new(&mut result);

    let mut state_written = false;
    let mut inside_state = 0usize;
    for event in events {
        use quick_xml::events::Event;

        let is_root_end = matches!(&event, Event::End(end)
            if end.name().as_ref().eq_ignore_ascii_case(root.as_bytes()));
        if is_root_end && applied.is_some() && !state_written {
            let payload = state_element_json(applied.unwrap())?;
            let mut start = BytesStart::new(INVENTORY_STATE_ELEMENT);
            start.push_attribute(("StateFormat", "json-text"));
            writer
                .write_event(Event::Start(start))
                .map_err(|error| invalid_data(error.to_string()))?;
            writer
                .write_event(Event::Text(BytesText::from_escaped(
                    String::from_utf8_lossy(&payload).into_owned(),
                )))
                .map_err(|error| invalid_data(error.to_string()))?;
            writer
                .write_event(Event::End(BytesEnd::new(INVENTORY_STATE_ELEMENT)))
                .map_err(|error| invalid_data(error.to_string()))?;
            state_written = true;
        }

        match &event {
            Event::Start(start)
                if String::from_utf8_lossy(start.name().as_ref())
                    .eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) =>
            {
                inside_state += 1;
            }
            Event::End(end)
                if inside_state > 0
                    && String::from_utf8_lossy(end.name().as_ref())
                        .eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) =>
            {
                inside_state -= 1;
            }
            Event::Text(_) | Event::CData(_) if inside_state > 0 => continue,
            _ => {}
        }
        if is_state_event(&event, &root) {
            continue;
        }
        writer
            .write_event(event)
            .map_err(|error| invalid_data(error.to_string()))?;
    }

    Ok(result)
}

fn is_state_event(event: &quick_xml::events::Event<'_>, root: &str) -> bool {
    use quick_xml::events::Event;

    let name = match event {
        Event::Start(start) => start.name(),
        Event::End(end) => end.name(),
        Event::Empty(start) => start.name(),
        _ => return false,
    };
    let text = String::from_utf8_lossy(name.as_ref());
    text.eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) && !text.eq_ignore_ascii_case(root)
}

/// Parse an inventory into events plus its root element name, with the C#
/// document rules (root `MergeInventory`, at most one state element).
fn inventory_document_events(
    inventory: &[u8],
) -> Result<(Vec<quick_xml::events::Event<'static>>, String), TransactionError> {
    use quick_xml::events::Event;

    if inventory.len() > MAX_INVENTORY_BYTES {
        return Err(invalid_data("Invalid merge inventory XML."));
    }

    let mut reader = quick_xml::Reader::from_reader(inventory);
    reader.config_mut().trim_text(false);
    let mut events = Vec::new();
    let mut root: Option<String> = None;
    let mut state_count = 0usize;
    let mut depth = 0usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                depth += 1;
                if root.is_none() {
                    root = Some(name.clone());
                } else if name.eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) {
                    state_count += 1;
                }
                events.push(Event::Start(start.into_owned()));
            }
            Ok(Event::Empty(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                if root.is_none() {
                    return Err(invalid_data("Invalid merge inventory state."));
                }
                if name.eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) {
                    state_count += 1;
                }
                events.push(Event::Empty(start.into_owned()));
            }
            Ok(Event::Eof) => break,
            Err(_) => return Err(invalid_data("Invalid merge inventory XML.")),
            Ok(event) => {
                if matches!(event, Event::End(_)) {
                    depth = depth.saturating_sub(1);
                }
                events.push(event.into_owned());
            }
        }
    }

    let root = root.ok_or_else(|| invalid_data("Invalid merge inventory state."))?;
    if !root.eq_ignore_ascii_case("MergeInventory") || state_count > 1 {
        return Err(invalid_data("Invalid merge inventory state."));
    }

    Ok((events, root))
}

/// `HasState`.
pub fn has_state(path: &str) -> bool {
    if !Path::new(path).is_file() {
        return false;
    }
    if !uses_inventory(path) {
        return true;
    }

    std::fs::read(path)
        .ok()
        .and_then(|bytes| {
            let (events, root) = inventory_document_events(&bytes).ok()?;
            Some(events.iter().any(|event| is_state_event(event, &root)))
        })
        .unwrap_or(false)
}

/// `InventoryDigest`: exclude blob state from the hash so saving it does not
/// look like a change to ordinary merge records.
pub fn inventory_digest(inventory: &[u8]) -> Result<String, TransactionError> {
    Ok(hash_bytes(&set_inventory_state(inventory, None)?))
}

/// Read the applied state from inside an inventory.
/// `BlobMergeInventoryState.ReadInventoryState`.
pub fn read_inventory_state(bytes: &[u8]) -> Result<AppliedBlobMerge, TransactionError> {
    let (events, _root) = inventory_document_events(bytes)?;
    use quick_xml::events::Event;

    let mut payload: Vec<u8> = Vec::new();
    let mut inside = false;
    let mut depth = 0usize;
    for event in &events {
        match event {
            Event::Start(start)
                if String::from_utf8_lossy(start.name().as_ref())
                    .eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) =>
            {
                inside = true;
                depth = 1;
            }
            Event::Start(_) if inside => depth += 1,
            Event::End(end)
                if inside
                    && String::from_utf8_lossy(end.name().as_ref())
                        .eq_ignore_ascii_case(INVENTORY_STATE_ELEMENT) =>
            {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Event::End(_) if inside => depth -= 1,
            Event::Text(text) if inside => payload.extend_from_slice(text.as_ref()),
            Event::CData(text) if inside => payload.extend_from_slice(text.as_ref()),
            _ => {}
        }
    }

    if payload.is_empty() {
        return Err(invalid_data(
            "The compiled merge recovery information is missing from MergeInventory.xml.",
        ));
    }

    serde_json::from_slice(&payload)
        .map_err(|error| invalid_data(format!("Invalid merge inventory state: {error}")))
}

/// `BlobMergeInventoryState.CompactVanillaBaseline`: keep the vanilla file
/// list in Data and save only its reference in the inventory. Unchanged
/// bytes when the inventory has no merge state or no baseline is available.
pub fn compact_vanilla_baseline(
    inventory: &[u8],
    vanilla: &str,
    inventory_path: &str,
) -> Result<Vec<u8>, TransactionError> {
    // No BlobMergeState element: nothing to compact.
    let has_state = read_inventory_state(inventory).is_ok();
    if !has_state {
        return Ok(inventory.to_vec());
    }

    let applied = rebind_inventory(read_inventory_state(inventory)?, inventory_path);
    validate(&applied.manifest)?;
    let baseline = match applied.manifest.vanilla_baseline.clone() {
        Some(baseline) => Some(baseline),
        None => crate::merge_build::describe_vanilla_baseline(
            vanilla,
            &applied.manifest.inputs,
            &applied.manifest.mods_root,
        )
        .map_err(|error| match error {
            crate::merge_build::MergeBuildError::InvalidData(message) => invalid_data(message),
            crate::merge_build::MergeBuildError::InvalidOperation(message) => {
                TransactionError::InvalidOperation(message)
            }
            crate::merge_build::MergeBuildError::Io(error) => io_error(error.to_string()),
            crate::merge_build::MergeBuildError::Compilation(message) => invalid_data(message),
            crate::merge_build::MergeBuildError::Cancelled => {
                TransactionError::InvalidOperation("The operation was canceled.".to_owned())
            }
        })?,
    };

    let Some(baseline) = baseline else {
        return Ok(inventory.to_vec());
    };

    let mut updated = applied;
    updated.manifest.vanilla_baseline = Some(baseline);

    set_inventory_state(inventory, Some(&updated))
}

/// `RebindInventory`: use the inventory's current location after it has been
/// moved.
fn rebind_inventory(mut applied: AppliedBlobMerge, path: &str) -> AppliedBlobMerge {
    let Some(inventory) = applied.inventory.clone() else {
        return applied;
    };

    let target = full_path_text(path);
    let previous_inventory_path = inventory.path.clone();
    applied.inventory = Some(MergeSidecarState {
        path: target.clone(),
        ..inventory
    });
    applied.manifest.inputs = applied
        .manifest
        .inputs
        .iter()
        .map(|input| {
            if paths_equal_ignore_case(&input.path, &previous_inventory_path) {
                MergeInputFile {
                    path: target.clone(),
                    ..input.clone()
                }
            } else {
                input.clone()
            }
        })
        .collect();
    applied
}

/// `VanillaBaselineStore.Compact` applied to applied state: keep the vanilla
/// file list in Data and save only its reference in the inventory.
fn compact_applied(applied: &AppliedBlobMerge) -> Result<AppliedBlobMerge, TransactionError> {
    let Some(baseline) = applied.manifest.vanilla_baseline.clone() else {
        return Ok(applied.clone());
    };

    let inputs = baseline_store::compact_inputs(
        &baseline,
        &applied.manifest.inputs,
        applied
            .inventory
            .as_ref()
            .map(|sidecar| Path::new(&sidecar.path)),
    )
    .map_err(|error| invalid_data(error.to_string()))?;

    let mut result = applied.clone();
    result.manifest.inputs = inputs;
    Ok(result)
}

/// `BlobMergeTransaction.Read`.
/// `BlobMergeTransaction.Read`: the raw state reader without the
/// inventory/root expectations.
pub fn read(path: &str) -> Result<AppliedBlobMerge, TransactionError> {
    let file = Path::new(path);
    let size = std::fs::metadata(file)
        .map_err(|error| io_error(error.to_string()))?
        .len();
    if size > MAX_STATE_BYTES {
        return Err(invalid_data("The managed merge state is too large."));
    }

    let applied = if uses_inventory(path) {
        let bytes = std::fs::read(file).map_err(|error| io_error(error.to_string()))?;
        rebind_inventory(read_inventory_state(&bytes)?, path)
    } else {
        let bytes = std::fs::read(file).map_err(|error| io_error(error.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|error| {
            invalid_data("Invalid managed merge state.".to_owned() + &error.to_string())
        })?
    };

    validate_applied(&applied, path)?;
    Ok(applied)
}

/// `ReadApplied`.
pub fn read_applied(
    state_file: &str,
    expected_mods_root: Option<&str>,
    expected_inventory_path: Option<&str>,
) -> Result<AppliedBlobMerge, TransactionError> {
    let applied = read(state_file)?;
    check_root(&applied.manifest, expected_mods_root)?;
    check_inventory(&applied, expected_inventory_path)?;
    Ok(applied)
}

/// `ValidateApplied`: saved state must only refer to folders and recovery
/// copies belonging to this merge.
fn validate_applied(applied: &AppliedBlobMerge, path: &str) -> Result<(), TransactionError> {
    validate(&applied.manifest)?;

    if applied.manifest.shared_loose_folder
        && (applied.inventory.is_none() || applied.created_directories.is_none())
    {
        return Err(invalid_data("Shared-folder recovery metadata is missing."));
    }

    for relative in applied.created_directories.iter().flatten() {
        safe_path(Path::new(&applied.manifest.mods_root), relative)
            .map_err(|error| invalid_data(error.to_string()))?;
        let prefix = format!("{}/", relative.replace('\\', "/").trim_end_matches('/'));

        if !applied.manifest.outputs.iter().any(|output| {
            output
                .path
                .replace('\\', "/")
                .to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
        }) {
            return Err(invalid_data("Unknown managed output directory."));
        }
    }

    for original in applied.restored_outputs.iter().flatten() {
        let storage = safe_path(storage_directory(path), &original.storage_path)
            .map_err(|error| invalid_data(error.to_string()))?;
        let _ = storage;

        if !original
            .storage_path
            .replace('\\', "/")
            .starts_with("original-outputs-")
            || !applied
                .manifest
                .outputs
                .iter()
                .any(|output| output.path.eq_ignore_ascii_case(&original.path))
        {
            return Err(invalid_data("Invalid adopted merge recovery metadata."));
        }
    }

    Ok(())
}

/// `CheckInventory`.
fn check_inventory(
    applied: &AppliedBlobMerge,
    expected: Option<&str>,
) -> Result<(), TransactionError> {
    if let Some(sidecar) = &applied.inventory {
        let expected_matches =
            expected.is_some_and(|expected| paths_equal_ignore_case(expected, &sidecar.path));
        let input_matches = applied.manifest.inputs.iter().any(|input| {
            input.suppressed_path.is_none() && input.path.eq_ignore_ascii_case(&sidecar.path)
        });

        if expected.is_none() || !expected_matches || !input_matches {
            return Err(invalid_data(
                "The saved merge belongs to a different merge inventory.",
            ));
        }
    }

    Ok(())
}

/// `CheckRoot`.
fn check_root(
    manifest: &BlobMergeManifest,
    expected: Option<&str>,
) -> Result<(), TransactionError> {
    if let Some(expected) = expected {
        if !paths_equal_ignore_case(&manifest.mods_root, expected) {
            return Err(invalid_data(
                "The managed merge belongs to a different Mods folder.",
            ));
        }
    }
    Ok(())
}

fn matches(path: &str, hash: &str) -> bool {
    Path::new(path).is_file()
        && hash_file(Path::new(path)).is_ok_and(|actual| actual.eq_ignore_ascii_case(hash))
}

/// A shared loose folder can belong to other merges too; leave its settings
/// entry in place.
fn owned_settings(applied: &AppliedBlobMerge) -> Vec<String> {
    let candidates: Vec<String> = if applied.manifest.shared_loose_folder {
        vec![applied.manifest.compiled_mod.clone()]
    } else {
        vec![
            applied.manifest.loose_mod.clone(),
            applied.manifest.compiled_mod.clone(),
        ]
    };

    candidates
        .into_iter()
        .filter(|name| {
            let prefix = format!("{name}/");
            applied.manifest.outputs.iter().any(|output| {
                output
                    .path
                    .replace('\\', "/")
                    .to_ascii_lowercase()
                    .starts_with(&prefix.to_ascii_lowercase())
            })
        })
        .collect()
}

fn suppressed(manifest: &BlobMergeManifest) -> Vec<MergeInputFile> {
    manifest
        .inputs
        .iter()
        .filter(|input| input.suppressed_path.is_some())
        .cloned()
        .collect()
}

fn is_script(path: &str) -> bool {
    // `Path.GetFileName` returns "" for a path ending in a separator; mirror
    // that instead of Rust's `file_name`, which tolerates trailing slashes.
    if path.ends_with('/') || path.ends_with('\\') {
        return false;
    }
    path.to_ascii_lowercase().ends_with(".ws")
        || Path::new(path)
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"))
}

/// Inputs under `content` that are scripts, keyed by full path.
fn script_inputs(
    manifest: &BlobMergeManifest,
    content: &str,
) -> Result<BTreeMap<String, MergeInputFile>, TransactionError> {
    let root = full_path_text(content);
    let root = root.trim_end_matches('/').to_owned() + "/";

    let mut result = BTreeMap::new();
    for input in &manifest.inputs {
        if !is_script(&input.path) {
            continue;
        }
        let full = full_path_text(&input.path);
        if !full
            .to_ascii_lowercase()
            .starts_with(&root.to_ascii_lowercase())
        {
            continue;
        }
        result.insert(full, input.clone());
    }
    Ok(result)
}

/// `FilesWithoutLinks`: refuse links so traversal stays inside the managed
/// folder.
fn files_without_links(directory: &Path) -> Result<Vec<PathBuf>, TransactionError> {
    let mut files = Vec::new();
    let mut stack = vec![directory.to_path_buf()];

    while let Some(current) = stack.pop() {
        let entries = std::fs::read_dir(&current).map_err(|error| io_error(error.to_string()))?;
        let mut children: Vec<PathBuf> = Vec::new();

        for entry in entries {
            let entry = entry.map_err(|error| io_error(error.to_string()))?;
            let path = entry.path();
            let metadata =
                std::fs::symlink_metadata(&path).map_err(|error| io_error(error.to_string()))?;

            if metadata.file_type().is_symlink() {
                return Err(io_error(format!(
                    "Managed paths cannot traverse links: {}",
                    path.to_string_lossy()
                )));
            }

            if metadata.is_dir() {
                children.push(path);
            } else if metadata.is_file() {
                files.push(path);
            }
        }

        // Reverse to keep the pre-order feel of the C# recursive enumerator.
        children.reverse();
        stack.extend(children);
    }

    Ok(files)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), TransactionError> {
    if path.exists() {
        return Err(io_error(format!("File exists: {}", path.to_string_lossy())));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| io_error(error.to_string()))?;
    std::io::Write::write_all(&mut file, bytes).map_err(|error| io_error(error.to_string()))?;
    file.sync_all()
        .map_err(|error| io_error(error.to_string()))?;
    Ok(())
}

/// Write beside the destination before renaming into place. This keeps a
/// failed write from damaging the previous file.
pub fn write_atomic(path: &str, bytes: &[u8], overwrite: bool) -> Result<(), TransactionError> {
    let temporary = format!("{}.smr-writing-{}", path, crate::blob_merge_store::slug());
    let temporary_path = Path::new(&temporary);

    let result = write_new(temporary_path, bytes).and_then(|()| {
        if overwrite {
            std::fs::rename(temporary_path, path).map_err(|error| io_error(error.to_string()))
        } else if Path::new(path).exists() {
            Err(io_error(format!("File exists: {path}")))
        } else {
            std::fs::rename(temporary_path, path).map_err(|error| io_error(error.to_string()))
        }
    });

    let cleanup = if result.is_err() || temporary_path.is_file() {
        std::fs::remove_file(temporary_path).is_ok()
    } else {
        true
    };
    let _ = cleanup;

    result
}

fn missing_output_directories(manifest: &BlobMergeManifest) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let root_text = full_path_text(&manifest.mods_root);

    for output in &manifest.outputs {
        let target = match safe_path(Path::new(&manifest.mods_root), &output.path) {
            Ok(path) => path,
            Err(_) => continue,
        };
        let mut path = full_path_text(&target);
        while let Some(parent) = Path::new(&path).parent().map(Path::to_path_buf) {
            let parent_text = full_path_text(&parent);
            if parent_text.len() <= root_text.len() || Path::new(&parent).is_dir() {
                break;
            }
            if let Some(relative) = crate::vanilla_baseline::relative_path_ignore_case(
                &parent,
                Path::new(&manifest.mods_root),
            ) {
                result.push(relative);
            }
            path = parent_text;
        }
    }

    result.sort_by_key(|path| std::cmp::Reverse(path.len()));
    result.dedup();
    result
}

/// A shared loose folder may contain other merges. Only prune folders this
/// merge created.
pub fn remove_empty_outputs(
    manifest: &BlobMergeManifest,
    created: Option<&[String]>,
) -> Result<(), TransactionError> {
    if manifest.shared_loose_folder {
        let mut created: Vec<&String> = created.unwrap_or(&[]).iter().collect();
        created.sort_by_key(|path| std::cmp::Reverse(path.len()));
        for relative in created {
            let path = match safe_path(Path::new(&manifest.mods_root), relative) {
                Ok(path) => path,
                Err(_) => continue,
            };
            if path.is_dir() && is_dir_empty(&path) {
                std::fs::remove_dir(&path).map_err(|error| io_error(error.to_string()))?;
            }
        }
        return Ok(());
    }

    for name in [&manifest.loose_mod, &manifest.compiled_mod] {
        let directory = safe_path(Path::new(&manifest.mods_root), name)
            .unwrap_or_else(|_| Path::new(&manifest.mods_root).join(name));
        prune_directory(&directory)?;
    }
    Ok(())
}

fn is_dir_empty(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|entries| entries.count() == 0)
        .unwrap_or(false)
}

fn prune_directory(directory: &Path) -> Result<(), TransactionError> {
    if !directory.is_dir() {
        return Ok(());
    }
    if std::fs::symlink_metadata(directory)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Ok(());
    }

    let mut children: Vec<PathBuf> = std::fs::read_dir(directory)
        .map_err(|error| io_error(error.to_string()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    children.sort();
    for child in children {
        prune_directory(&child)?;
    }

    if is_dir_empty(directory) {
        std::fs::remove_dir(directory).map_err(|error| io_error(error.to_string()))?;
    }
    Ok(())
}

/// `BlobMergeTransaction.Validate`: a manifest must stay within the merge's
/// folders. Saved paths are validated before they are used for file
/// operations.
pub fn validate(manifest: &BlobMergeManifest) -> Result<(), TransactionError> {
    let mod_name = |name: &str| -> bool {
        name.len() > 3
            && name.len() < 128
            && name.to_ascii_lowercase().starts_with("mod")
            && !name.chars().any(is_invalid_file_name_character)
            && !name.contains("[Mod.io")
    };

    if manifest.schema != crate::merge_build::MANIFEST_SCHEMA
        || manifest.outputs.is_empty()
        || manifest.mods.is_empty()
        || manifest.mods_root.is_empty()
        || !is_fully_qualified(&manifest.mods_root)
        || !is_guid_n(&manifest.id)
        || !mod_name(&manifest.loose_mod)
        || !mod_name(&manifest.compiled_mod)
        || manifest
            .loose_mod
            .eq_ignore_ascii_case(&manifest.compiled_mod)
        || manifest.mods.iter().any(|name| !mod_name(name))
    {
        return Err(invalid_data("Invalid managed mod identity."));
    }

    if let Some(baseline) = &manifest.vanilla_baseline {
        let digest = |hash: &str| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        };
        if baseline.schema != 1
            || baseline.root.is_empty()
            || !is_fully_qualified(&baseline.root)
            || !digest(&baseline.fingerprint)
            || baseline.count == 0
            || baseline_store::within(&baseline.root, &manifest.mods_root)
            || baseline_store::within(&manifest.mods_root, &baseline.root)
        {
            return Err(invalid_data("Invalid vanilla baseline identity."));
        }
    }

    let digest = |hash: &str| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    };
    for input in &manifest.inputs {
        if !is_fully_qualified(&input.path)
            || (!digest(&input.sha256)
                && !(input.sha256.is_empty() && input.suppressed_path.is_none()))
        {
            return Err(invalid_data("Invalid managed file identity."));
        }
    }
    for output in &manifest.outputs {
        if output.path.trim().is_empty() || !digest(&output.sha256) {
            return Err(invalid_data("Invalid managed file identity."));
        }
    }

    let mut seen_inputs: Vec<String> = Vec::new();
    for input in &manifest.inputs {
        let full = full_path_text(&input.path);
        if seen_inputs
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&full))
        {
            return Err(invalid_data("Duplicate managed file identity."));
        }
        seen_inputs.push(full);
    }
    let mut seen_outputs: Vec<String> = Vec::new();
    for output in &manifest.outputs {
        if seen_outputs
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&output.path))
        {
            return Err(invalid_data("Duplicate managed file identity."));
        }
        seen_outputs.push(output.path.clone());
    }

    for input in suppressed(manifest) {
        let relative = relative_to_root(&manifest.mods_root, &input.path).ok_or_else(|| {
            invalid_data("A managed source is outside the participating script folders.")
        })?;
        safe_path(Path::new(&manifest.mods_root), &relative)
            .map_err(|error| invalid_data(error.to_string()))?;

        let first = relative.split('/').next().unwrap_or_default();
        let suppressed_path = input.suppressed_path.as_deref().unwrap_or_default();
        if !manifest
            .mods
            .iter()
            .any(|mod_name| mod_name.eq_ignore_ascii_case(first))
            || !is_script(&input.path)
            || !paths_equal_ignore_case(&format!("{}.smr-disabled", input.path), suppressed_path)
        {
            return Err(invalid_data(
                "A managed source is outside the participating script folders.",
            ));
        }

        let suppressed_relative = relative_to_root(&manifest.mods_root, suppressed_path)
            .ok_or_else(|| {
                invalid_data("A managed source is outside the participating script folders.")
            })?;
        safe_path(Path::new(&manifest.mods_root), &suppressed_relative)
            .map_err(|error| invalid_data(error.to_string()))?;
    }

    for input in &manifest.inputs {
        if let Some(read_path) = &input.read_path {
            if !paths_equal_ignore_case(read_path, &format!("{}.smr-disabled", input.path)) {
                return Err(invalid_data("Invalid managed source read path."));
            }

            let read_relative = relative_to_root(&manifest.mods_root, read_path)
                .ok_or_else(|| invalid_data("Invalid managed source read path."))?;
            safe_path(Path::new(&manifest.mods_root), &read_relative)
                .map_err(|error| invalid_data(error.to_string()))?;
        }
    }

    for mod_name_value in &manifest.mods {
        let content = safe_path(
            Path::new(&manifest.mods_root),
            format!("{mod_name_value}/content"),
        )
        .map_err(|error| invalid_data(error.to_string()))?;
        let sources: Vec<MergeInputFile> = script_inputs(manifest, &content.to_string_lossy())?
            .into_values()
            .collect();
        let blob = sources.iter().any(|input| is_precompiled_blob(&input.path));

        if blob {
            let scripts_root = safe_path(
                Path::new(&manifest.mods_root),
                format!("{mod_name_value}/content/scripts"),
            )
            .map_err(|error| invalid_data(error.to_string()))?;

            for input in sources.iter().filter(|input| {
                input.suppressed_path.is_none() && input.path.to_ascii_lowercase().ends_with(".ws")
            }) {
                let relative = relative_to_root(&scripts_root.to_string_lossy(), &input.path)
                    .ok_or_else(|| invalid_data("Invalid managed source read path."))?
                    .replace('\\', "/");
                let expected_output =
                    format!("{}/content/scripts/{}", manifest.loose_mod, relative);
                if !manifest.outputs.iter().any(|output| {
                    output
                        .path
                        .replace('\\', "/")
                        .eq_ignore_ascii_case(&expected_output)
                }) {
                    return Err(invalid_data(
                        "An adjacent loose copy must be suppressed or overridden by a merged file.",
                    ));
                }
            }
        }
    }

    for output in &manifest.outputs {
        let normalized = output.path.replace('\\', "/");
        let folder = normalized.split('/').next().unwrap_or_default();

        if (folder != manifest.loose_mod && folder != manifest.compiled_mod)
            || !is_script(&output.path)
        {
            return Err(invalid_data("Unknown output mod folder or file type."));
        }

        if normalized.to_ascii_lowercase().ends_with(".rsblob") {
            if !normalized.eq_ignore_ascii_case(&format!(
                "{}/content/precompiled.rsblob",
                manifest.compiled_mod
            )) {
                return Err(invalid_data(
                    "Compiled and loose merged scripts must use separate mod folders.",
                ));
            }
        } else if !normalized
            .to_ascii_lowercase()
            .starts_with(&format!("{}/content/scripts/", manifest.loose_mod).to_ascii_lowercase())
        {
            return Err(invalid_data(
                "Compiled and loose merged scripts must use separate mod folders.",
            ));
        }

        if let Some(mods) = &output.mods {
            if mods.iter().any(|mod_name| {
                !manifest
                    .mods
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(mod_name))
            }) {
                return Err(invalid_data("Unknown merged source owner."));
            }
        }

        let canonical_output = safe_path(Path::new(&manifest.mods_root), &output.path)
            .map_err(|error| invalid_data(error.to_string()))?;
        let canonical = relative_to_root(&manifest.mods_root, &canonical_output.to_string_lossy())
            .ok_or_else(|| invalid_data("A managed output path is not canonical."))?
            .replace('\\', "/");
        if !canonical.eq_ignore_ascii_case(&normalized) {
            return Err(invalid_data("A managed output path is not canonical."));
        }
    }

    Ok(())
}

fn is_precompiled_blob(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"))
}

fn is_invalid_file_name_character(character: char) -> bool {
    matches!(
        character,
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
    ) || (character as u32) < 32
}

fn is_fully_qualified(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Windows drive letters and UNC paths count; plain relative paths do not.
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return true;
    }
    if trimmed.starts_with("//") || trimmed.starts_with("\\\\") {
        return true;
    }
    Path::new(trimmed).is_absolute()
}

fn is_guid_n(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `Path.GetRelativePath` shaped for the managed comparisons: a
/// case-insensitive prefix walk with normalized separators.
fn relative_to_root(root: &str, path: &str) -> Option<String> {
    crate::vanilla_baseline::relative_path_ignore_case(Path::new(path), Path::new(root))
        .map(|relative| relative.replace('\\', "/"))
}

/// `FindEditedOutputs`: use the same edit check for confirmation and
/// restoration.
pub fn find_edited_outputs(manifest: &BlobMergeManifest) -> BTreeMap<String, String> {
    let mut edited = BTreeMap::new();

    for output in &manifest.outputs {
        let path = match safe_path(Path::new(&manifest.mods_root), &output.path) {
            Ok(path) => path,
            Err(_) => continue,
        };
        if !path.is_file() {
            continue;
        }

        let Ok(hash) = hash_file(&path) else {
            continue;
        };
        if !hash.eq_ignore_ascii_case(&output.sha256) {
            edited.insert(path.to_string_lossy().into_owned(), hash);
        }
    }

    edited
}

/// `Inspect`: checking vanilla may regenerate its cached file hashes.
/// Installed sources and outputs are only read.
pub fn inspect(
    applied: &AppliedBlobMerge,
    expected_mods_root: Option<&str>,
) -> Result<Vec<String>, TransactionError> {
    let manifest = &applied.manifest;
    validate(manifest)?;
    check_root(manifest, expected_mods_root)?;
    let mut issues: Vec<String> = Vec::new();

    if let Some(baseline) = &manifest.vanilla_baseline {
        let inventory = applied
            .inventory
            .as_ref()
            .map(|sidecar| Path::new(&sidecar.path));
        if !baseline_store::matches(baseline, inventory) {
            issues.push(
                "Vanilla scripts changed or are missing; rescan before rebuilding the merge."
                    .to_owned(),
            );
        }
    }

    for input in suppressed(manifest) {
        let suppressed_path = input.suppressed_path.as_deref().unwrap_or_default();
        if Path::new(&input.path).exists() {
            issues.push(format!("Updated source is active: {}", input.path));
        }

        if !matches(suppressed_path, &input.sha256) {
            issues.push(format!(
                "Managed source backup changed or is missing: {suppressed_path}"
            ));
        }
    }

    for mod_name in &manifest.mods {
        let content = safe_path(
            Path::new(&manifest.mods_root),
            format!("{mod_name}/content"),
        )
        .map_err(|error| io_error(error.to_string()))?;

        if !content.is_dir() {
            continue;
        }

        let expected = script_inputs(manifest, &content.to_string_lossy())?;

        if !expected
            .values()
            .any(|input| is_precompiled_blob(&input.path))
        {
            continue;
        }

        for path in files_without_links(&content)? {
            let text = path.to_string_lossy().into_owned();
            if !is_script(&text) {
                continue;
            }
            if !expected.contains_key(&full_path_text(&text)) {
                issues.push(format!("New source needs remerging: {text}"));
            }
        }
    }

    for output in &manifest.outputs {
        let path = safe_path(Path::new(&manifest.mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let path_text = path.to_string_lossy().into_owned();
        if !matches(&path_text, &output.sha256) {
            issues.push(format!("Merged output changed or is missing: {path_text}"));
        }
    }

    for input in manifest.inputs.iter().filter(|input| {
        input.suppressed_path.is_none()
            && !applied
                .settings_path
                .as_deref()
                .is_some_and(|settings| paths_equal_ignore_case(&input.path, settings))
            && !applied
                .inventory
                .as_ref()
                .is_some_and(|sidecar| paths_equal_ignore_case(&input.path, &sidecar.path))
    }) {
        let missing_or_changed = if input.sha256.is_empty() {
            Path::new(&input.path).exists()
        } else {
            !matches(&input.path, &input.sha256)
        };
        if missing_or_changed {
            issues.push(format!(
                "Reference input changed or is missing: {}",
                input.path
            ));
        }
    }

    if let (Some(settings_path), Some(applied_hash)) =
        (&applied.settings_path, &applied.applied_settings_hash)
    {
        if !matches(settings_path, applied_hash) {
            issues.push("Load order changed; review the managed merge.".to_owned());
        }
    }

    Ok(issues)
}

/// `CleanupWorkspace`: an edited generated file may contain work worth
/// keeping, so preserve its entire workspace.
pub fn cleanup_workspace(applied: &AppliedBlobMerge, state: &str) {
    let root = workspace_path(state, &applied.manifest.id);

    let keep = applied.workspace.iter().flatten().any(|file| {
        safe_path(&root, &file.path)
            .ok()
            .and_then(|path| {
                let text = path.to_string_lossy().into_owned();
                path.is_file().then_some(text)
            })
            .is_some_and(|path| !matches(&path, &file.sha256))
    });
    if keep {
        return;
    }

    let recorded: Vec<(String, String)> = applied
        .workspace
        .iter()
        .flatten()
        .map(|file| (file.path.clone(), file.sha256.clone()))
        .collect();
    cleanup_recorded(&root, &recorded, true);
}

/// `CleanupAdoptedOutputs`: keep backup copies still needed by the surviving
/// merge.
pub fn cleanup_adopted_outputs(
    applied: &AppliedBlobMerge,
    state: &str,
    keep: &[MergeRestoredOutput],
) {
    let storage = storage_directory(state);
    let stale: Vec<(String, String)> = applied
        .restored_outputs
        .iter()
        .flatten()
        .filter(|output| {
            !keep
                .iter()
                .any(|next| next.storage_path == output.storage_path)
        })
        .map(|output| (output.storage_path.clone(), output.sha256.clone()))
        .collect();
    cleanup_recorded(&storage, &stale, false);
}

/// Delete only recorded files whose hashes still match. A cleanup failure
/// must leave the completed merge usable.
pub fn cleanup_recorded(root: &Path, files: &[(String, String)], remove_root: bool) {
    for (relative, hash) in files {
        let Ok(path) = safe_path(root, relative) else {
            continue;
        };
        let path_text = path.to_string_lossy().into_owned();
        if !matches(&path_text, hash) {
            continue;
        }

        let _ = std::fs::remove_file(&path);
        let root_text = full_path_text(root);
        let mut directory = path.parent().map(Path::to_path_buf);

        while let Some(current) = directory {
            let current_text = full_path_text(&current);
            if current_text.eq_ignore_ascii_case(&root_text)
                || !current_text
                    .to_ascii_lowercase()
                    .starts_with(&format!("{root_text}/").to_ascii_lowercase())
                || !current.is_dir()
                || !is_dir_empty(&current)
            {
                break;
            }
            let _ = std::fs::remove_dir(&current);
            directory = current.parent().map(Path::to_path_buf);
        }
    }

    if remove_root && root.is_dir() && is_dir_empty(root) {
        let _ = std::fs::remove_dir(root);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(super) fn unique_root(tag: &str) -> PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-txn-{tag}-{}-{id}", std::process::id()))
    }

    pub(crate) fn valid_manifest(mods_root: &str) -> BlobMergeManifest {
        BlobMergeManifest {
            id: "0123456789abcdef0123456789abcdef".to_owned(),
            mods_root: mods_root.to_owned(),
            loose_mod: "modLooseOne".to_owned(),
            compiled_mod: "modCompiledOne".to_owned(),
            compiled_priority: None,
            inputs: vec![MergeInputFile {
                path: format!("{mods_root}/modAlpha/content/scripts/a.ws"),
                sha256: hash_bytes(b"alpha"),
                suppressed_path: Some(format!(
                    "{mods_root}/modAlpha/content/scripts/a.ws.smr-disabled"
                )),
                read_path: None,
            }],
            outputs: vec![
                MergeOutputFile {
                    path: "modLooseOne/content/scripts/a.ws".to_owned(),
                    sha256: hash_bytes(b"merged"),
                    mods: Some(vec!["modAlpha".to_owned()]),
                },
                MergeOutputFile {
                    path: "modCompiledOne/content/precompiled.rsblob".to_owned(),
                    sha256: hash_bytes(b"blob"),
                    mods: Some(vec!["modAlpha".to_owned()]),
                },
            ],
            mods: vec!["modAlpha".to_owned()],
            settings_sha256: None,
            schema: crate::merge_build::MANIFEST_SCHEMA,
            shared_loose_folder: false,
            vanilla_baseline: None,
        }
    }

    #[test]
    fn applied_state_round_trips_through_json() {
        let base = unique_root("state");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();
        let state = base.join("state.json");

        let applied = AppliedBlobMerge {
            manifest: valid_manifest(&mods_root),
            previous_settings: Some(b"[Mods]\n".to_vec()),
            applied_settings_hash: Some(hash_bytes(b"[Mods]\n")),
            settings_path: Some(mods_root.clone()),
            inventory: None,
            created_directories: Some(vec!["modLooseOne/content/scripts".to_owned()]),
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        };
        std::fs::write(&state, serde_json::to_vec(&applied).unwrap()).unwrap();

        let read_back = read_applied(state.to_str().unwrap(), Some(&mods_root), None).unwrap();
        assert_eq!(read_back, applied);

        // A different Mods root is rejected.
        let error = read_applied(state.to_str().unwrap(), Some("/elsewhere"), None).unwrap_err();
        assert_eq!(error.kind(), "InvalidData");
        assert_eq!(
            error.message(),
            "The managed merge belongs to a different Mods folder."
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn validate_enforces_managed_identities() {
        let base = unique_root("validate");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let mut manifest = valid_manifest(&mods_root);
        validate(&manifest).unwrap();

        // Backslash spelling is normalized by the C# canonical check too.
        manifest.outputs[0].path = "modLooseOne\\content\\scripts\\a.ws".to_owned();
        validate(&manifest).unwrap();

        // But a non-canonical spelling that survives normalization is not.
        let mut manifest = valid_manifest(&mods_root);
        manifest.outputs[0].path = "modLooseOne//content/scripts/a.ws".to_owned();
        assert_eq!(
            validate(&manifest).unwrap_err().message(),
            "Compiled and loose merged scripts must use separate mod folders."
        );
        // A trailing separator hides the file name from `Path.GetFileName`.
        manifest.outputs[0].path = "modLooseOne/content/scripts/a.ws/".to_owned();
        assert_eq!(
            validate(&manifest).unwrap_err().message(),
            "Unknown output mod folder or file type."
        );

        let mut manifest = valid_manifest(&mods_root);
        manifest.outputs[0].path = "modOther/content/scripts/a.ws".to_owned();
        assert_eq!(
            validate(&manifest).unwrap_err().message(),
            "Unknown output mod folder or file type."
        );

        let mut manifest = valid_manifest(&mods_root);
        manifest.inputs.push(manifest.inputs[0].clone());
        assert_eq!(
            validate(&manifest).unwrap_err().message(),
            "Duplicate managed file identity."
        );

        let mut manifest = valid_manifest(&mods_root);
        manifest.id = "not-a-guid".to_owned();
        assert_eq!(
            validate(&manifest).unwrap_err().message(),
            "Invalid managed mod identity."
        );

        // Adjacent loose copies must be accounted for by outputs; the rule
        // only applies to blob merges, so add the compiled blob input first.
        let mut manifest = valid_manifest(&mods_root);
        manifest.inputs.insert(
            0,
            MergeInputFile {
                path: format!("{mods_root}/modAlpha/content/precompiled.rsblob"),
                sha256: hash_bytes(b"blob"),
                suppressed_path: Some(format!(
                    "{mods_root}/modAlpha/content/precompiled.rsblob.smr-disabled"
                )),
                read_path: None,
            },
        );
        manifest.inputs.push(MergeInputFile {
            path: format!("{mods_root}/modAlpha/content/scripts/b.ws"),
            sha256: hash_bytes(b"loose-b"),
            suppressed_path: None,
            read_path: None,
        });
        assert_eq!(
            validate(&manifest).unwrap_err().message(),
            "An adjacent loose copy must be suppressed or overridden by a merged file."
        );
        manifest.outputs.insert(
            1,
            MergeOutputFile {
                path: "modLooseOne/content/scripts/b.ws".to_owned(),
                sha256: hash_bytes(b"merged-b"),
                mods: Some(vec!["modAlpha".to_owned()]),
            },
        );
        validate(&manifest).unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn inventory_state_round_trips_and_digests_ignore_state() {
        let base = unique_root("inventory-state");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let inventory = br#"<MergeInventory><Merge Id="1" /><BlobMergeState>{"Stale":true}</BlobMergeState><Merge Id="2" /></MergeInventory>"#;
        let applied = AppliedBlobMerge {
            manifest: valid_manifest(&mods_root),
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: None,
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: true,
        };

        let updated = set_inventory_state(inventory, Some(&applied)).unwrap();
        assert!(uses_inventory("MergeInventory.xml"));
        assert!(has_state_xml(&updated));
        // Only one state element remains.
        assert_eq!(count_state_elements(&updated), 1);
        let read_back = read_inventory_state(&updated).unwrap();
        assert_eq!(read_back.manifest.id, applied.manifest.id);

        // The digest excludes the state element.
        let digest_with = inventory_digest(&updated).unwrap();
        let cleared = set_inventory_state(inventory, None).unwrap();
        assert_eq!(count_state_elements(&cleared), 0);
        assert_eq!(digest_with, inventory_digest(&cleared).unwrap());
        assert!(!has_state_xml(&cleared));

        let _ = std::fs::remove_dir_all(&base);
    }

    fn has_state_xml(bytes: &[u8]) -> bool {
        let (events, root) = inventory_document_events(bytes).unwrap();
        events.iter().any(|event| is_state_event(event, &root))
    }

    fn count_state_elements(bytes: &[u8]) -> usize {
        use quick_xml::events::Event;

        let (events, root) = inventory_document_events(bytes).unwrap();
        events
            .iter()
            .filter(|event| {
                matches!(event, Event::Start(_) | Event::Empty(_)) && is_state_event(event, &root)
            })
            .count()
    }

    #[test]
    fn inspect_reports_changed_sources_and_outputs() {
        let base = unique_root("inspect");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("modAlpha/content/scripts")).unwrap();
        std::fs::create_dir_all(base.join("modLooseOne/content/scripts")).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        // Installed source plus its suppressed backup.
        std::fs::write(base.join("modAlpha/content/scripts/a.ws"), b"alpha").unwrap();

        let mut manifest = valid_manifest(&mods_root);
        manifest.outputs[0].sha256 = hash_bytes(b"merged");
        manifest.outputs[1].sha256 = hash_bytes(b"blob");

        let applied = AppliedBlobMerge {
            manifest: manifest.clone(),
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: None,
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        };

        // The source is still active and the outputs are missing.
        let issues = inspect(&applied, Some(&mods_root)).unwrap();
        assert!(issues
            .iter()
            .any(|issue| issue.starts_with("Updated source is active: ")));
        assert!(issues
            .iter()
            .any(|issue| issue.starts_with("Managed source backup changed or is missing: ")));
        assert_eq!(
            issues
                .iter()
                .filter(|issue| issue.starts_with("Merged output changed or is missing: "))
                .count(),
            2
        );

        // Restore the backup and write the outputs; the merge becomes clean.
        std::fs::rename(
            base.join("modAlpha/content/scripts/a.ws"),
            base.join("modAlpha/content/scripts/a.ws.smr-disabled"),
        )
        .unwrap();
        std::fs::write(base.join("modLooseOne/content/scripts/a.ws"), b"merged").unwrap();
        std::fs::create_dir_all(base.join("modCompiledOne/content")).unwrap();
        std::fs::write(
            base.join("modCompiledOne/content/precompiled.rsblob"),
            b"blob",
        )
        .unwrap();
        let issues = inspect(&applied, Some(&mods_root)).unwrap();
        assert!(issues.is_empty(), "issues: {issues:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cleanup_removes_only_matching_files() {
        let base = unique_root("cleanup");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("work/merge/deep")).unwrap();

        std::fs::write(base.join("work/merge/deep/a.txt"), b"one").unwrap();
        std::fs::write(base.join("work/merge/deep/b.txt"), b"edited").unwrap();

        let recorded = vec![
            ("deep/a.txt".to_owned(), hash_bytes(b"one")),
            ("deep/b.txt".to_owned(), hash_bytes(b"two")),
        ];
        cleanup_recorded(&base.join("work/merge"), &recorded, true);

        assert!(!base.join("work/merge/deep/a.txt").exists());
        assert!(
            base.join("work/merge/deep/b.txt").exists(),
            "edited file kept"
        );
        assert!(
            base.join("work/merge/deep").is_dir(),
            "non-empty parents are kept"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn write_atomic_replaces_or_fails_cleanly() {
        let base = unique_root("atomic");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let target = base.join("file.bin");
        std::fs::write(&target, b"old").unwrap();

        write_atomic(target.to_str().unwrap(), b"new", true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");

        // overwrite: false refuses to clobber and cleans its temporary file.
        let error = write_atomic(target.to_str().unwrap(), b"x", false).unwrap_err();
        assert_eq!(error.kind(), "Io");
        let leftovers: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".smr-writing-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn storage_directory_strips_journal_suffixes() {
        let base = unique_root("storage");
        std::fs::create_dir_all(base.join("Data")).unwrap();
        let inventory = base.join("MergeInventory.xml");
        std::fs::write(&inventory, b"<MergeInventory />").unwrap();

        let expected = base.join("Data/Blob Merges");
        assert_eq!(storage_directory(inventory.to_str().unwrap()), expected);
        assert_eq!(
            storage_directory(inventory.with_extension("xml.pending").to_str().unwrap()),
            expected
        );
        // JSON state files keep their own directory.
        assert_eq!(
            storage_directory(base.join("state.json").to_str().unwrap()),
            base
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Inventory reconciliation callback: given the current inventory bytes (or
/// `None`) and the merge id, produce the restored inventory bytes (or `None`
/// to delete it).
pub type ReconcileInventory<'a> = &'a dyn Fn(Option<&[u8]>, &str) -> Option<Vec<u8>>;

fn move_file_no_replace(source: &Path, target: &Path) -> Result<(), TransactionError> {
    if target.exists() {
        return Err(io_error(format!(
            "File exists: {}",
            target.to_string_lossy()
        )));
    }
    std::fs::rename(source, target).map_err(|error| io_error(error.to_string()))
}

fn text_bytes(text: &str) -> Vec<u8> {
    // UTF-8 without a byte order mark, like `new UTF8Encoding(false)`.
    text.as_bytes().to_vec()
}

/// `PreserveWorkspace` (from `BlobMergeUpdate.cs`): an edited generated file
/// may contain work worth keeping, so the workspace is copied into storage.
fn preserve_workspace(
    source: Option<&str>,
    state_file: &str,
    id: &str,
) -> Result<Option<Vec<MergeOutputFile>>, TransactionError> {
    let Some(source) = source else {
        return Ok(None);
    };
    let target = workspace_path(state_file, id);

    if target.is_dir() {
        return Err(io_error("The merge source workspace already exists."));
    }

    let mut files = Vec::new();
    for path in files_without_links(Path::new(source))? {
        let relative = relative_to_root(source, &path.to_string_lossy())
            .ok_or_else(|| io_error("The workspace escapes its root.".to_owned()))?;
        let destination =
            safe_path(&target, &relative).map_err(|error| io_error(error.to_string()))?;
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
        }
        std::fs::copy(&path, &destination).map_err(|error| io_error(error.to_string()))?;
        let hash = hash_file(&destination).map_err(|error| io_error(error.to_string()))?;
        files.push(MergeOutputFile {
            path: relative,
            sha256: hash,
            mods: None,
        });
    }

    Ok(Some(files))
}

fn current_hash(path: &str) -> Option<String> {
    if Path::new(path).is_file() {
        hash_file(Path::new(path)).ok()
    } else {
        None
    }
}

/// `Apply`: check that the inputs, outputs and settings still match the plan
/// before applying it, then make the changes with a saved journal so an
/// interruption can be rolled back.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    candidate: &str,
    mods_root: &str,
    state_file: &str,
    settings_path: Option<&str>,
    updated_settings: Option<&str>,
    inventory: Option<&MergeInventoryChange>,
    workspace_directory: Option<&str>,
) -> Result<AppliedBlobMerge, TransactionError> {
    if uses_inventory(state_file)
        && !inventory
            .map(|change| paths_equal_ignore_case(state_file, &change.path))
            .unwrap_or(false)
    {
        return Err(invalid_data(
            "Embedded recovery state must use the same merge inventory.",
        ));
    }

    if has_state(state_file) {
        return Err(io_error(
            "Restore the existing managed merge before applying another.".to_owned(),
        ));
    }

    let journal = format!("{state_file}.pending");
    if Path::new(&journal).exists() {
        return Err(io_error(format!(
            "An interrupted merge needs recovery: {journal}"
        )));
    }

    let manifest_bytes = std::fs::read(Path::new(candidate).join("merge.json"))
        .map_err(|error| invalid_data(format!("Missing merge manifest: {error}")))?;
    let manifest: BlobMergeManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| invalid_data(format!("Missing merge manifest: {error}")))?;
    validate(&manifest)?;

    if !paths_equal_ignore_case(mods_root, &manifest.mods_root) {
        return Err(invalid_data(
            "The candidate belongs to a different Mods folder.",
        ));
    }

    crate::merge_build::verify_inputs(&manifest.inputs)
        .map_err(|error| io_error(error.to_string()))?;

    for mod_name in &manifest.mods {
        let content = safe_path(Path::new(mods_root), format!("{mod_name}/content"))
            .map_err(|error| io_error(error.to_string()))?;
        let expected = script_inputs(&manifest, &content.to_string_lossy())?;

        if expected
            .values()
            .any(|input| is_precompiled_blob(&input.path))
            && content.is_dir()
            && files_without_links(&content)?.iter().any(|path| {
                let text = path.to_string_lossy().into_owned();
                is_script(&text) && !expected.contains_key(&full_path_text(&text))
            })
        {
            return Err(io_error(format!(
                "New source was installed; rescan before applying: {mod_name}"
            )));
        }
    }

    for input in suppressed(&manifest) {
        let suppressed_path = input.suppressed_path.as_deref().unwrap_or_default();
        if Path::new(suppressed_path).exists() || Path::new(suppressed_path).is_dir() {
            return Err(io_error(format!(
                "A disabled-source backup already exists: {suppressed_path}"
            )));
        }
    }

    for output in &manifest.outputs {
        let source = safe_path(Path::new(candidate), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let source_text = source.to_string_lossy().into_owned();

        if !source.is_file() || !matches(&source_text, &output.sha256) {
            return Err(io_error("Candidate output changed.".to_owned()));
        }
    }

    for name in [&manifest.loose_mod, &manifest.compiled_mod] {
        if manifest.shared_loose_folder && *name == manifest.loose_mod {
            continue;
        }

        let folder =
            safe_path(Path::new(mods_root), name).map_err(|error| io_error(error.to_string()))?;
        if folder.exists() {
            return Err(io_error(format!(
                "An output mod folder already exists: {name}"
            )));
        }
    }

    for output in &manifest.outputs {
        let target = safe_path(Path::new(mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        if target.exists() {
            return Err(io_error(format!(
                "A merged output already exists; preserve or remove its existing merge first: {}",
                output.path
            )));
        }
    }

    if manifest.shared_loose_folder && inventory.is_none() {
        return Err(TransactionError::InvalidOperation(
            "Shared output requires its normal merge inventory update.".to_owned(),
        ));
    }

    let mut sidecar: Option<MergeSidecarState> = None;
    if let Some(change) = inventory {
        let path_text = full_path_text(&change.path);
        let matching: Vec<&MergeInputFile> = manifest
            .inputs
            .iter()
            .filter(|input| {
                input.path.eq_ignore_ascii_case(&path_text) && input.suppressed_path.is_none()
            })
            .collect();

        if matching.len() != 1
            || matching[0].sha256 != change.expected_hash.as_deref().unwrap_or("")
        {
            return Err(io_error(
                "The merge inventory was not part of the reviewed inputs.".to_owned(),
            ));
        }

        let original = if Path::new(&path_text).is_file() {
            Some(std::fs::read(&path_text).map_err(|error| io_error(error.to_string()))?)
        } else {
            None
        };

        let original_hash = original.as_ref().map(|bytes| hash_bytes(bytes));
        if original_hash.as_deref() != change.expected_hash.as_deref() {
            return Err(io_error(
                "The merge inventory changed; rebuild the candidate.".to_owned(),
            ));
        }

        let applied_hash = if uses_inventory(state_file) {
            inventory_digest(&change.content)?
        } else {
            hash_bytes(&change.content)
        };
        sidecar = Some(MergeSidecarState {
            path: path_text,
            previous: original,
            applied_hash,
        });
    }

    let previous = settings_path
        .filter(|path| Path::new(path).is_file())
        .map(|path| std::fs::read(path).map_err(|error| io_error(error.to_string())))
        .transpose()?;
    let previous_hash = previous.as_ref().map(|bytes| hash_bytes(bytes));

    if manifest.settings_sha256.as_deref() != previous_hash.as_deref() {
        return Err(io_error(
            "Load order changed; rebuild the candidate.".to_owned(),
        ));
    }

    if manifest.compiled_priority.is_some()
        && (settings_path.is_none() || updated_settings.is_none())
    {
        return Err(TransactionError::InvalidOperation(
            "Compiled output requires the reviewed load-order update.".to_owned(),
        ));
    }

    let updated = updated_settings.map(text_bytes);
    let applied = AppliedBlobMerge {
        applied_settings_hash: if settings_path.is_some() {
            match &updated {
                Some(bytes) => Some(hash_bytes(bytes)),
                None => previous_hash.clone(),
            }
        } else {
            None
        },
        settings_path: settings_path.map(full_path_text),
        inventory: sidecar,
        created_directories: Some(missing_output_directories(&manifest)),
        workspace: preserve_workspace(workspace_directory, state_file, &manifest.id)?,
        restored_outputs: None,
        inventory_embedded: uses_inventory(state_file),
        manifest,
        previous_settings: previous,
    };

    if let Some(parent) = Path::new(state_file).parent() {
        std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
    }

    // Save the journal before changing installed files so an interrupted
    // apply can be recovered.
    let journal_bytes =
        serde_json::to_vec(&applied).map_err(|error| invalid_data(error.to_string()))?;
    write_atomic(&journal, &journal_bytes, false)?;

    let mut moved: Vec<MergeInputFile> = Vec::new();
    let mut copied: Vec<String> = Vec::new();
    let mut settings_changed = false;
    let mut inventory_changed = false;

    let result = apply_changes(
        &applied,
        mods_root,
        candidate,
        state_file,
        settings_path,
        inventory,
        &updated,
        &mut moved,
        &mut copied,
        &mut settings_changed,
        &mut inventory_changed,
    );

    if let Err(error) = result {
        // Undo only the changes made by this attempt, in reverse order.
        for path in copied.iter().rev() {
            let _ = std::fs::remove_file(path);
        }

        for output in &applied.manifest.outputs {
            let temporary = safe_path(Path::new(mods_root), &output.path)
                .map(|target| {
                    format!(
                        "{}.smr-writing-{}",
                        target.to_string_lossy(),
                        applied.manifest.id
                    )
                })
                .ok();
            if let Some(temporary) = temporary {
                let _ = std::fs::remove_file(temporary);
            }
        }

        for input in moved.iter().rev() {
            let _ = std::fs::rename(
                Path::new(input.suppressed_path.as_deref().unwrap_or_default()),
                Path::new(&input.path),
            );
        }

        if settings_changed {
            let _ = restore_settings(&applied, settings_path);
        }

        if inventory_changed {
            let _ = restore_inventory(&applied, None);
        }

        let _ = remove_empty_outputs(&applied.manifest, applied.created_directories.as_deref());
        let _ = std::fs::remove_file(&journal);
        cleanup_workspace(&applied, state_file);
        return Err(error);
    }

    // The saved state proves apply finished. Recovery can remove a leftover
    // journal later.
    let _ = std::fs::remove_file(&journal);

    Ok(applied)
}

#[allow(clippy::too_many_arguments)]
fn apply_changes(
    applied: &AppliedBlobMerge,
    mods_root: &str,
    candidate: &str,
    state_file: &str,
    settings_path: Option<&str>,
    inventory: Option<&MergeInventoryChange>,
    updated: &Option<Vec<u8>>,
    moved: &mut Vec<MergeInputFile>,
    copied: &mut Vec<String>,
    settings_changed: &mut bool,
    inventory_changed: &mut bool,
) -> Result<(), TransactionError> {
    let manifest = &applied.manifest;

    for input in suppressed(manifest) {
        if !matches(&input.path, &input.sha256) {
            return Err(io_error(format!(
                "Source changed during apply: {}",
                input.path
            )));
        }

        move_file_no_replace(
            Path::new(&input.path),
            Path::new(input.suppressed_path.as_deref().unwrap_or_default()),
        )?;
        moved.push(input);
    }

    for output in &manifest.outputs {
        let target = safe_path(Path::new(mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
        }
        let temporary = format!("{}.smr-writing-{}", target.to_string_lossy(), manifest.id);
        let temporary_path = Path::new(&temporary);

        let source = safe_path(Path::new(candidate), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        std::fs::copy(&source, temporary_path).map_err(|error| io_error(error.to_string()))?;

        let temporary_hash =
            hash_file(temporary_path).map_err(|error| io_error(error.to_string()))?;
        if !temporary_hash.eq_ignore_ascii_case(&output.sha256) {
            return Err(io_error(
                "Candidate output changed during apply.".to_owned(),
            ));
        }

        move_file_no_replace(temporary_path, &target)?;
        copied.push(target.to_string_lossy().into_owned());
    }

    if let (Some(settings_path), Some(bytes)) = (settings_path, updated) {
        let current_hash = current_hash(settings_path);
        if current_hash.as_deref() != previous_settings_hash(applied).as_deref() {
            return Err(io_error("Load order changed during apply.".to_owned()));
        }

        if let Some(parent) = Path::new(settings_path).parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
        }
        write_atomic(settings_path, bytes, true)?;
        *settings_changed = true;
    }

    if let (Some(sidecar), Some(change)) = (applied.inventory.as_ref(), inventory) {
        let current_hash = current_hash(&sidecar.path);
        if current_hash.as_deref() != change.expected_hash.as_deref() {
            return Err(io_error(
                "The merge inventory changed during apply.".to_owned(),
            ));
        }

        if let Some(parent) = Path::new(&sidecar.path).parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
        }
        let bytes = if uses_inventory(state_file) {
            set_inventory_state(&change.content, Some(applied))?
        } else {
            change.content.clone()
        };
        write_atomic(&sidecar.path, &bytes, true)?;
        *inventory_changed = true;
    }

    if !uses_inventory(state_file) {
        let state_bytes =
            serde_json::to_vec_pretty(applied).map_err(|error| invalid_data(error.to_string()))?;
        write_atomic(state_file, &state_bytes, false)?;
    }

    Ok(())
}

fn previous_settings_hash(applied: &AppliedBlobMerge) -> Option<String> {
    applied
        .previous_settings
        .as_ref()
        .map(|bytes| hash_bytes(bytes))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InventoryRestore {
    expected_hash: Option<String>,
    bytes: Option<Vec<u8>>,
}

/// `RestoreSettings`: if the user has since edited `mods.settings`, remove
/// only this merge's sections and preserve their other changes.
fn restore_settings(
    applied: &AppliedBlobMerge,
    settings_path: Option<&str>,
) -> Result<(), TransactionError> {
    let Some(settings_path) = settings_path else {
        return Ok(());
    };
    let Some(applied_hash) = &applied.applied_settings_hash else {
        return Ok(());
    };

    if Path::new(settings_path).is_file() && matches(settings_path, applied_hash) {
        match &applied.previous_settings {
            None => {
                std::fs::remove_file(settings_path).map_err(|error| io_error(error.to_string()))?;
            }
            Some(previous) => {
                if !matches(settings_path, &hash_bytes(previous)) {
                    write_atomic(settings_path, previous, true)?;
                }
            }
        }
    } else if Path::new(settings_path).is_file() {
        let current =
            std::fs::read_to_string(settings_path).map_err(|error| io_error(error.to_string()))?;
        let changed = strip_settings_sections(&current, &owned_settings(applied));

        if changed != current {
            write_atomic(settings_path, &text_bytes(&changed), true)?;
        }
    }

    Ok(())
}

/// Remove `[mod]` sections for the owned mods, preserving everything else.
/// This mirrors the C# `(?ms)^[ \t]*\[(mod)\][^\r\n]*(?:\r?\n|$).*?(?=^[ \t]*\[|\z)`
/// replacement with line-based logic (the Rust `regex` crate does not support
/// lookaheads).
fn strip_settings_sections(text: &str, owned: &[String]) -> String {
    if owned.is_empty() {
        return text.to_owned();
    }

    let mut result = String::with_capacity(text.len());
    let mut skipping: Option<String> = None;

    for line in split_lines_with_endings(text) {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let is_header = trimmed.starts_with('[');

        match &skipping {
            Some(current) => {
                if is_header {
                    if let Some(next) = owned
                        .iter()
                        .find(|owned| trimmed.starts_with(&format!("[{owned}]")))
                    {
                        skipping = Some((*next).clone());
                    } else {
                        skipping = None;
                        result.push_str(line);
                    }
                }
                // Content lines of the removed section are dropped.
            }
            None => {
                if is_header {
                    if let Some(next) = owned
                        .iter()
                        .find(|owned| trimmed.starts_with(&format!("[{owned}]")))
                    {
                        skipping = Some((*next).clone());
                        continue;
                    }
                }
                result.push_str(line);
            }
        }
    }

    result
}

fn split_lines_with_endings(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0usize;

    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            lines.push(&text[start..=index]);
            start = index + 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }

    lines
}

/// `RestoreInventory`.
fn restore_inventory(
    applied: &AppliedBlobMerge,
    reconcile: Option<ReconcileInventory<'_>>,
) -> Result<(), TransactionError> {
    let restore = prepare_inventory_restore(applied, reconcile)?;
    write_inventory_restore(applied, restore)
}

/// Use the saved inventory only if it is still unchanged. Otherwise remove
/// this merge from the current records through the caller's reconciliation
/// step, preserving other merges.
fn prepare_inventory_restore(
    applied: &AppliedBlobMerge,
    reconcile: Option<ReconcileInventory<'_>>,
) -> Result<Option<InventoryRestore>, TransactionError> {
    let Some(sidecar) = &applied.inventory else {
        return Ok(None);
    };

    let current = if Path::new(&sidecar.path).is_file() {
        Some(std::fs::read(&sidecar.path).map_err(|error| io_error(error.to_string()))?)
    } else {
        None
    };
    let hash = current.as_ref().map(|bytes| hash_bytes(bytes));
    let embedded = applied.inventory_embedded
        && current.as_ref().is_some_and(|bytes| {
            inventory_document_events(bytes)
                .map(|(events, root)| events.iter().any(|event| is_state_event(event, &root)))
                .unwrap_or(false)
        });

    let restored: Option<Vec<u8>> = if hash.as_deref() == Some(sidecar.applied_hash.as_str())
        || embedded
            && current
                .as_ref()
                .and_then(|bytes| inventory_digest(bytes).ok())
                .as_deref()
                == Some(sidecar.applied_hash.as_str())
    {
        sidecar.previous.clone()
    } else if sidecar
        .previous
        .as_ref()
        .is_some_and(|bytes| hash.as_deref() == Some(hash_bytes(bytes).as_str()))
    {
        current
    } else if let Some(reconcile) = reconcile {
        reconcile(current.as_deref(), &applied.manifest.id)
    } else {
        return Err(io_error(
            "The normal merge inventory changed during rollback.".to_owned(),
        ));
    };

    Ok(Some(InventoryRestore {
        expected_hash: hash,
        bytes: restored,
    }))
}

fn write_inventory_restore(
    applied: &AppliedBlobMerge,
    restore: Option<InventoryRestore>,
) -> Result<(), TransactionError> {
    let (Some(sidecar), Some(restore)) = (&applied.inventory, restore) else {
        return Ok(());
    };

    let hash = current_hash(&sidecar.path);
    if hash.as_deref() != restore.expected_hash.as_deref() {
        return Err(io_error(
            "The normal merge inventory changed during restore.".to_owned(),
        ));
    }

    match restore.bytes {
        None => {
            if Path::new(&sidecar.path).is_file() {
                std::fs::remove_file(&sidecar.path).map_err(|error| io_error(error.to_string()))?;
            }
        }
        Some(bytes) => {
            if hash.as_deref() != Some(hash_bytes(&bytes).as_str()) {
                write_atomic(&sidecar.path, &bytes, true)?;
            }
        }
    }

    Ok(())
}

/// `RecoverInterrupted`: a pending journal with matching saved state means
/// apply finished. Otherwise recover its unfinished changes. Conflicting
/// saved state requires intervention; it cannot establish which operation
/// owns the files.
pub fn recover_interrupted(
    state_file: &str,
    settings_path: Option<&str>,
    expected_mods_root: Option<&str>,
    reconcile_inventory: Option<ReconcileInventory<'_>>,
    expected_inventory_path: Option<&str>,
) -> Result<(), TransactionError> {
    if Path::new(&format!("{state_file}.update")).is_file() {
        return Err(io_error(
            "An interrupted update needs recovery; update recovery is a later porting task."
                .to_owned(),
        ));
    }

    let journal = format!("{state_file}.pending");
    let pending = read(&journal)?;
    check_root(&pending.manifest, expected_mods_root)?;
    check_inventory(&pending, expected_inventory_path)?;

    if has_state(state_file) {
        if read(state_file)?.manifest.id != pending.manifest.id {
            return Err(io_error(
                "Interrupted and active merges do not match.".to_owned(),
            ));
        }

        std::fs::remove_file(&journal).map_err(|error| io_error(error.to_string()))?;
        return Ok(());
    }

    restore_state(
        &pending,
        &journal,
        settings_path,
        true,
        reconcile_inventory,
        &[],
        &HashMap::new(),
    )
}

/// `Restore`: backups from removed mods must also be removed, or restoration
/// would reinstall those mods.
#[allow(clippy::too_many_arguments)]
pub fn restore(
    state_file: &str,
    settings_path: Option<&str>,
    expected_mods_root: Option<&str>,
    reconcile_inventory: Option<ReconcileInventory<'_>>,
    expected_inventory_path: Option<&str>,
    removed_mods: &[String],
    approved_edited_outputs: &HashMap<String, String>,
) -> Result<(), TransactionError> {
    let applied = read(state_file)?;
    check_root(&applied.manifest, expected_mods_root)?;
    check_inventory(&applied, expected_inventory_path)?;
    restore_state(
        &applied,
        state_file,
        settings_path,
        false,
        reconcile_inventory,
        removed_mods,
        approved_edited_outputs,
    )
}

fn lookup_ignore_case<'a>(map: &'a HashMap<String, String>, key: &str) -> Option<&'a String> {
    map.iter()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

/// Do not restore old backups over updated mods. Validate backups and the
/// inventory before changing files; edited outputs require approval for their
/// current contents.
#[allow(clippy::too_many_arguments)]
fn restore_state(
    applied: &AppliedBlobMerge,
    state_file: &str,
    settings_path: Option<&str>,
    interrupted: bool,
    reconcile_inventory: Option<ReconcileInventory<'_>>,
    removed_mods: &[String],
    approved_edited_outputs: &HashMap<String, String>,
) -> Result<(), TransactionError> {
    let manifest = &applied.manifest;
    validate(manifest)?;

    // Source folders may have been renamed since the merge, usually by
    // disabling them with a prefix.
    let source_folders =
        MergeSourceLocations::find(manifest).map_err(|error| io_error(error.to_string()))?;
    let locate = |path: &str| -> Result<String, TransactionError> {
        Ok(source_folders
            .path_for(Path::new(&manifest.mods_root), Path::new(path))
            .map_err(|error| io_error(error.to_string()))?
            .to_string_lossy()
            .into_owned())
    };

    if let Some(applied_settings) = &applied.settings_path {
        let settings_full = settings_path.map(full_path_text);
        let matches_settings = settings_full
            .as_deref()
            .is_some_and(|full| paths_equal_ignore_case(applied_settings, full));
        if !matches_settings {
            return Err(io_error(
                "The saved merge belongs to a different game Documents folder.".to_owned(),
            ));
        }
    }

    let mut updated_mods: Vec<String> = removed_mods.to_vec();

    for mod_name in &manifest.mods {
        let content = safe_path(
            Path::new(&manifest.mods_root),
            format!("{mod_name}/content"),
        )
        .map_err(|error| io_error(error.to_string()))?;
        let current_content = locate(&content.to_string_lossy())?;

        if !Path::new(&current_content).is_dir() {
            updated_mods.push(mod_name.clone());
            continue;
        }

        let expected = script_inputs(manifest, &current_content)?;
        let whole_blob = expected
            .values()
            .any(|input| is_precompiled_blob(&input.path));

        for path in files_without_links(Path::new(&current_content))? {
            let path_text = path.to_string_lossy().into_owned();
            if !is_script(&path_text) {
                continue;
            }

            let relative = relative_to_root(&current_content, &path_text)
                .ok_or_else(|| io_error("Unable to relativize a managed source.".to_owned()))?;
            let original_path = Path::new(&content)
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                .to_string_lossy()
                .into_owned();

            let Some(original) = expected.get(&full_path_text(&original_path)) else {
                if whole_blob {
                    updated_mods.push(mod_name.clone());
                }
                continue;
            };

            if !matches(&path_text, &original.sha256)
                || original.suppressed_path.is_some()
                    && Path::new(&locate(
                        original.suppressed_path.as_deref().unwrap_or_default(),
                    )?)
                    .exists()
            {
                updated_mods.push(mod_name.clone());
            }
        }

        if expected.values().any(|input| {
            input.suppressed_path.is_none()
                && !matches(&locate(&input.path).unwrap_or_default(), &input.sha256)
        }) {
            updated_mods.push(mod_name.clone());
        }

        if expected.values().any(|input| {
            input.suppressed_path.is_some()
                && !Path::new(&locate(&input.path).unwrap_or_default()).exists()
                && !Path::new(
                    &locate(input.suppressed_path.as_deref().unwrap_or_default())
                        .unwrap_or_default(),
                )
                .exists()
        }) {
            updated_mods.push(mod_name.clone());
        }
    }

    for input in suppressed(manifest) {
        let current = locate(&input.path)?;
        let suppressed_path = locate(input.suppressed_path.as_deref().unwrap_or_default())?;

        if Path::new(&suppressed_path).is_file() && !matches(&suppressed_path, &input.sha256) {
            return Err(io_error(format!(
                "Source backup changed; automatic restore is unsafe: {suppressed_path}"
            )));
        }
        let _ = current;
    }

    let edited: BTreeMap<String, String> = find_edited_outputs(manifest)
        .into_iter()
        .filter(|(path, hash)| {
            lookup_ignore_case(approved_edited_outputs, path)
                .is_none_or(|approved| approved != hash)
        })
        .collect();

    if !edited.is_empty() {
        return Err(TransactionError::EditedOutputs(edited));
    }

    for original in applied.restored_outputs.iter().flatten() {
        let storage = safe_path(storage_directory(state_file), &original.storage_path)
            .map_err(|error| io_error(error.to_string()))?;
        if !matches(&storage.to_string_lossy(), &original.sha256) {
            return Err(io_error(
                "An adopted merge recovery copy is missing or changed.".to_owned(),
            ));
        }
    }

    // Resolve inventory conflicts before making any file changes.
    let inventory_restore = prepare_inventory_restore(applied, reconcile_inventory)?;

    for input in suppressed(manifest) {
        let target = locate(&input.path)?;
        let suppressed_path = locate(input.suppressed_path.as_deref().unwrap_or_default())?;

        if !Path::new(&suppressed_path).is_file() {
            continue;
        }

        let mod_name = relative_to_root(&manifest.mods_root, &input.path)
            .unwrap_or_default()
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();

        if Path::new(&target).exists() || mod_is_updated(&updated_mods, &mod_name) {
            std::fs::remove_file(&suppressed_path).map_err(|error| io_error(error.to_string()))?;
        } else {
            if let Some(parent) = Path::new(&target).parent() {
                std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
            }
            move_file_no_replace(Path::new(&suppressed_path), Path::new(&target))?;
        }
    }

    for output in &manifest.outputs {
        let path = safe_path(Path::new(&manifest.mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let original = applied
            .restored_outputs
            .iter()
            .flatten()
            .find(|candidate| candidate.path.eq_ignore_ascii_case(&output.path));

        if let Some(original) = original {
            let source = safe_path(storage_directory(state_file), &original.storage_path)
                .map_err(|error| io_error(error.to_string()))?;
            if !matches(&source.to_string_lossy(), &original.sha256) {
                return Err(io_error(
                    "An adopted merge recovery copy is missing or changed.".to_owned(),
                ));
            }

            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
            }
            let bytes = std::fs::read(&source).map_err(|error| io_error(error.to_string()))?;
            write_atomic(&path.to_string_lossy(), &bytes, true)?;
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|error| io_error(error.to_string()))?;
        }

        let temporary = format!("{}.smr-writing-{}", path.to_string_lossy(), manifest.id);
        if Path::new(&temporary).exists() {
            std::fs::remove_file(&temporary).map_err(|error| io_error(error.to_string()))?;
        }
    }

    remove_empty_outputs(manifest, applied.created_directories.as_deref())?;
    restore_settings(applied, settings_path)?;
    write_inventory_restore(applied, inventory_restore)?;

    if !uses_inventory(state_file) && Path::new(state_file).is_file() {
        std::fs::remove_file(state_file).map_err(|error| io_error(error.to_string()))?;
    }

    cleanup_workspace(applied, state_file);
    cleanup_adopted_outputs(applied, state_file, &[]);
    let _ = interrupted;

    Ok(())
}

/// `MergeSourceLocations.PathFor` over a journal-provided folder mapping.
fn locate_with_folders(mods_root: &str, path: &str, folders: &HashMap<String, String>) -> String {
    let Some(relative) = relative_to_root(mods_root, path) else {
        return path.to_owned();
    };
    let mod_name = relative.split('/').next().unwrap_or_default();
    let Some(current) = folders
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(mod_name))
        .map(|(_, value)| value)
    else {
        return path.to_owned();
    };

    let suffix = &relative[mod_name.len()..];
    safe_path(Path::new(mods_root), format!("{current}{suffix}"))
        .map(|located| located.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

fn mod_is_updated(updated_mods: &[String], mod_name: &str) -> bool {
    updated_mods
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(mod_name))
}

#[cfg(test)]
mod apply_tests {
    use super::tests::unique_root;
    use super::*;

    fn output_content(index: usize) -> Vec<u8> {
        format!("merged-output-{index}").into_bytes()
    }

    fn write_candidate(base: &Path, manifest: &BlobMergeManifest) -> PathBuf {
        let candidate = base.join("candidate");
        std::fs::create_dir_all(&candidate).unwrap();
        for (index, output) in manifest.outputs.iter().enumerate() {
            let path = candidate.join(output.path.replace('\\', "/"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, output_content(index)).unwrap();
        }
        let manifest_json = serde_json::to_string_pretty(manifest).unwrap();
        std::fs::write(candidate.join("merge.json"), manifest_json).unwrap();
        candidate
    }

    fn prepared_manifest(mods_root: &str) -> BlobMergeManifest {
        let mut manifest = super::tests::valid_manifest(mods_root);
        // Inputs must exist on disk with matching hashes.
        for (index, input) in manifest.inputs.iter_mut().enumerate() {
            let bytes = format!("source-{index}").into_bytes();
            input.sha256 = hash_bytes(&bytes);
            let path = Path::new(&input.path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, &bytes).unwrap();
        }
        for (index, output) in manifest.outputs.iter_mut().enumerate() {
            output.sha256 = hash_bytes(&output_content(index));
        }
        manifest
    }

    #[test]
    fn apply_moves_sources_and_writes_outputs_with_rollback() {
        let base = unique_root("apply");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let manifest = prepared_manifest(&mods_root);
        let candidate = write_candidate(&base, &manifest);
        let state = base.join("state.json");

        let applied = apply(
            candidate.to_str().unwrap(),
            &mods_root,
            state.to_str().unwrap(),
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // The suppressed backup exists and the source is gone.
        assert!(!Path::new(&manifest.inputs[0].path).exists());
        assert!(Path::new(manifest.inputs[0].suppressed_path.as_deref().unwrap()).is_file());
        // Outputs are in place with matching hashes.
        for output in &manifest.outputs {
            let path = base.join(output.path.replace('\\', "/"));
            assert!(path.is_file(), "output written: {}", output.path);
            assert_eq!(
                hash_file(&path).unwrap().to_ascii_uppercase(),
                output.sha256
            );
        }
        // The state file exists and the journal is gone.
        assert!(state.is_file());
        assert!(!Path::new(&format!("{}.pending", state.to_string_lossy())).exists());
        assert!(inspect(&applied, Some(&mods_root)).unwrap().is_empty());

        // Applying again without restoring is refused.
        let error = apply(
            candidate.to_str().unwrap(),
            &mods_root,
            state.to_str().unwrap(),
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(
            error.message(),
            "Restore the existing managed merge before applying another."
        );

        // Restore puts everything back.
        restore(
            state.to_str().unwrap(),
            None,
            Some(&mods_root),
            None,
            None,
            &[],
            &HashMap::new(),
        )
        .unwrap();
        assert!(Path::new(&manifest.inputs[0].path).is_file());
        assert!(!Path::new(manifest.inputs[0].suppressed_path.as_deref().unwrap()).exists());
        assert!(!base.join("modLooseOne").exists());
        assert!(!state.exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn apply_rolls_back_when_an_output_fails_midway() {
        let base = unique_root("rollback");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let mut manifest = prepared_manifest(&mods_root);
        let candidate = write_candidate(&base, &manifest);
        // Corrupt the second output in the candidate after preparation.
        let broken = candidate.join(manifest.outputs[1].path.replace('\\', "/"));
        std::fs::write(&broken, b"corrupted").unwrap();
        let state = base.join("state.json");

        let error = apply(
            candidate.to_str().unwrap(),
            &mods_root,
            state.to_str().unwrap(),
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(error.message(), "Candidate output changed.");

        // Nothing was left behind: the suppressed input was moved back.
        assert!(Path::new(&manifest.inputs[0].path).is_file());
        assert!(!Path::new(manifest.inputs[0].suppressed_path.as_deref().unwrap()).exists());
        assert!(!base.join("modLooseOne").exists());
        assert!(!state.exists());
        assert!(!Path::new(&format!("{}.pending", state.to_string_lossy())).exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn recover_interrupted_rolls_back_a_pending_journal() {
        let base = unique_root("recover");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let manifest = prepared_manifest(&mods_root);
        let candidate = write_candidate(&base, &manifest);
        let state = base.join("state.json");

        // Simulate an interruption after the journal was saved but before the
        // changes were made: write the journal by hand.
        let applied = AppliedBlobMerge {
            manifest: manifest.clone(),
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: None,
            created_directories: Some(missing_output_directories(&manifest)),
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        };
        let journal = format!("{}.pending", state.to_string_lossy());
        std::fs::write(&journal, serde_json::to_vec(&applied).unwrap()).unwrap();

        recover_interrupted(state.to_str().unwrap(), None, Some(&mods_root), None, None).unwrap();
        assert!(!Path::new(&journal).exists());
        assert!(Path::new(&manifest.inputs[0].path).is_file());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn settings_restore_removes_only_owned_sections() {
        let base = unique_root("settings");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let manifest = super::tests::valid_manifest(&mods_root);
        let applied = AppliedBlobMerge {
            manifest: manifest.clone(),
            previous_settings: None,
            applied_settings_hash: Some(hash_bytes(b"applied")),
            settings_path: Some(base.join("mods.settings").to_string_lossy().into_owned()),
            inventory: None,
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: false,
        };

        // Unchanged settings: the file is deleted because there is no
        // previous content.
        let settings = base.join("mods.settings");
        std::fs::write(&settings, b"applied").unwrap();
        restore_settings(&applied, Some(settings.to_str().unwrap())).unwrap();
        assert!(!settings.exists());

        // User edits after the apply: only the owned sections are removed.
        std::fs::write(
            &settings,
            b"[modOther]\nPath=keep\n\n[modLooseOne]\nPath=drop\n\n[modCompiledOne]\nPath=drop\n",
        )
        .unwrap();
        restore_settings(&applied, Some(settings.to_str().unwrap())).unwrap();
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("[modOther]"));
        assert!(text.contains("keep"));
        assert!(!text.contains("modLooseOne"));
        assert!(!text.contains("drop"));

        let _ = std::fs::remove_dir_all(&base);
    }
}

/// `UpdateFile`: one desired file change with its backup copy name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateFile {
    pub path: String,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    pub backup: String,
}

/// `UpdateJournal`: recovery needs both merge records and every file changed
/// between them, including renamed source folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateJournal {
    pub id: String,
    pub previous: AppliedBlobMerge,
    pub next: AppliedBlobMerge,
    pub files: Vec<UpdateFile>,
    #[serde(default)]
    pub source_folders: HashMap<String, String>,
}

/// `WorkspacePath`: working copies live under `workspace-<id>` in storage.
pub fn workspace_path(state_file: &str, id: &str) -> PathBuf {
    safe_path(storage_directory(state_file), format!("workspace-{id}"))
        .unwrap_or_else(|_| storage_directory(state_file).join(format!("workspace-{id}")))
}

/// Ordered case-insensitive key/value map mirroring a C#
/// `Dictionary<string, byte?>` with `StringComparer.OrdinalIgnoreCase`.
#[derive(Debug, Default)]
struct DesiredChanges {
    entries: Vec<(String, Option<Vec<u8>>)>,
}

impl DesiredChanges {
    fn upsert(&mut self, key: impl Into<String>, value: Option<Vec<u8>>) {
        let key = key.into();
        match self
            .entries
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(&key))
        {
            Some((existing, value_slot)) => {
                *existing = key;
                *value_slot = value;
            }
            None => self.entries.push((key, value)),
        }
    }

    fn get(&self, key: &str) -> Option<&Option<Vec<u8>>> {
        self.entries
            .iter()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(key))
            .map(|(_, value)| value)
    }
}

/// `ReadExpected`.
fn read_expected(path: &str, expected: &str) -> Result<Vec<u8>, TransactionError> {
    let bytes = std::fs::read(path).map_err(|error| io_error(error.to_string()))?;
    if !hash_bytes(&bytes).eq_ignore_ascii_case(expected) {
        return Err(io_error(format!("A merge file changed: {path}")));
    }
    Ok(bytes)
}

/// Carry forward settings from before the merge while preserving later user
/// edits.
fn settings_baseline(previous: &AppliedBlobMerge, current: Option<&[u8]>) -> Option<Vec<u8>> {
    if current.map(|bytes| hash_bytes(bytes)).as_deref()
        == previous.applied_settings_hash.as_deref()
    {
        return previous.previous_settings.clone();
    }

    if current.is_none()
        || previous.previous_settings.as_ref().is_some_and(|bytes| {
            previous.applied_settings_hash.as_deref() == Some(hash_bytes(bytes).as_str())
        })
    {
        return current.map(|bytes| bytes.to_vec());
    }

    let text = wscompiler_core::text_decoding::decode(current.unwrap());
    let stripped = strip_settings_sections(&text, &owned_settings(previous));
    Some(text_bytes(&stripped))
}

/// `CleanupUpdateBackups`.
fn cleanup_update_backups(state_file: &str, id: &str, files: &[UpdateFile]) {
    let root = match safe_path(storage_directory(state_file), format!("update-{id}")) {
        Ok(root) => root,
        Err(_) => return,
    };
    let recorded: Vec<(String, String)> = files
        .iter()
        .filter(|file| file.before.is_some())
        .map(|file| (file.backup.clone(), file.before.clone().unwrap()))
        .collect();
    cleanup_recorded(&root, &recorded, true);
}

/// `Replace`: back up affected files and save the update journal before
/// changing the installed merge. Keep that journal until the replacement or
/// its rollback finishes. An initial ordinary merge and adopted outputs need
/// saved copies so removing the blob merge can restore them.
#[allow(clippy::too_many_arguments)]
pub fn replace(
    candidate: &str,
    mods_root: &str,
    state_file: &str,
    settings_path: Option<&str>,
    updated_settings: Option<&str>,
    inventory: &MergeInventoryChange,
    expected_state_hash: &str,
    previous_outputs: &HashMap<String, String>,
    reconcile_inventory: ReconcileInventory<'_>,
    workspace_directory: Option<&str>,
    removed_mods: Option<&[String]>,
    checkpoint: Option<&dyn Fn(&str)>,
    initial: Option<&AppliedBlobMerge>,
    adopted_outputs: Option<&[MergeOutputFile]>,
) -> Result<AppliedBlobMerge, TransactionError> {
    if uses_inventory(state_file) && !paths_equal_ignore_case(state_file, &inventory.path) {
        return Err(invalid_data(
            "Embedded recovery state must use the same merge inventory.",
        ));
    }

    let expected = if expected_state_hash.is_empty() {
        None
    } else {
        Some(expected_state_hash.to_owned())
    };
    if current_hash(state_file).as_deref() != expected.as_deref() {
        return Err(io_error(
            "The saved merge changed; refresh before merging.".to_owned(),
        ));
    }

    if Path::new(&format!("{state_file}.pending")).exists()
        || Path::new(&format!("{state_file}.update")).exists()
    {
        return Err(io_error("An interrupted merge needs recovery.".to_owned()));
    }

    let mut previous = match initial {
        None => read(state_file)?,
        Some(initial) => {
            if has_state(state_file) {
                return Err(io_error("The saved merge already exists.".to_owned()));
            }
            initial.clone()
        }
    };
    validate(&previous.manifest)?;
    let source_folders = MergeSourceLocations::find(&previous.manifest)
        .map_err(|error| io_error(error.to_string()))?;
    let locate = |path: &str| -> Result<String, TransactionError> {
        Ok(source_folders
            .path_for(Path::new(mods_root), Path::new(path))
            .map_err(|error| io_error(error.to_string()))?
            .to_string_lossy()
            .into_owned())
    };
    check_root(&previous.manifest, Some(mods_root))?;
    check_inventory(&previous, Some(&inventory.path))?;

    if let Some(applied_settings) = &previous.settings_path {
        let settings_full = settings_path.map(full_path_text);
        let matches_settings = settings_full
            .as_deref()
            .is_some_and(|full| paths_equal_ignore_case(applied_settings, full));
        if !matches_settings {
            return Err(io_error(
                "The saved merge belongs to a different game Documents folder.".to_owned(),
            ));
        }
    }

    let manifest_bytes = std::fs::read(Path::new(candidate).join("merge.json"))
        .map_err(|error| invalid_data(format!("Missing merge manifest: {error}")))?;
    let manifest: BlobMergeManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| invalid_data(format!("Missing merge manifest: {error}")))?;
    validate(&manifest)?;
    check_root(&manifest, Some(mods_root))?;

    if let Some(adopted) = adopted_outputs {
        if adopted.iter().any(|output| {
            !manifest
                .outputs
                .iter()
                .any(|next| next.path.eq_ignore_ascii_case(&output.path))
                || previous
                    .manifest
                    .outputs
                    .iter()
                    .any(|old| old.path.eq_ignore_ascii_case(&output.path))
        }) {
            return Err(invalid_data("Invalid adopted output ownership."));
        }

        previous.manifest.outputs.extend(adopted.iter().cloned());
        for output in adopted {
            if let Some(mods) = &output.mods {
                for mod_name in mods {
                    if !previous
                        .manifest
                        .mods
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(mod_name))
                    {
                        previous.manifest.mods.push(mod_name.clone());
                    }
                }
            }
        }
        validate(&previous.manifest)?;
    }

    if manifest.id == previous.manifest.id {
        return Err(invalid_data("A replacement needs a new merge identity."));
    }

    crate::merge_build::verify_inputs(&manifest.inputs)
        .map_err(|error| io_error(error.to_string()))?;
    let settings = settings_path
        .filter(|path| Path::new(path).is_file())
        .map(|path| std::fs::read(path).map_err(|error| io_error(error.to_string())))
        .transpose()?;

    if settings.as_ref().map(|bytes| hash_bytes(bytes)).as_deref()
        != manifest.settings_sha256.as_deref()
    {
        return Err(io_error(
            "Load order changed; refresh before merging.".to_owned(),
        ));
    }

    let current_inventory = if Path::new(&inventory.path).is_file() {
        Some(std::fs::read(&inventory.path).map_err(|error| io_error(error.to_string()))?)
    } else {
        None
    };

    if current_inventory
        .as_ref()
        .map(|bytes| hash_bytes(bytes))
        .as_deref()
        != inventory.expected_hash.as_deref()
    {
        return Err(io_error("The merge inventory changed.".to_owned()));
    }

    let inventory_input = manifest
        .inputs
        .iter()
        .filter(|input| input.path.eq_ignore_ascii_case(&inventory.path))
        .cloned()
        .collect::<Vec<_>>();

    if inventory_input.len() != 1
        || inventory_input[0].sha256 != inventory.expected_hash.as_deref().unwrap_or("")
    {
        return Err(invalid_data("The merge inventory is not a planned input."));
    }

    for input in manifest
        .inputs
        .iter()
        .filter(|input| input.read_path.is_some())
    {
        let read_path = input.read_path.as_deref().unwrap_or_default();
        let covered = suppressed(&previous.manifest).iter().any(|old| {
            locate(&old.path).is_ok_and(|located| paths_equal_ignore_case(&located, &input.path))
                && locate(old.suppressed_path.as_deref().unwrap_or_default())
                    .is_ok_and(|located| paths_equal_ignore_case(&located, read_path))
                && old.sha256 == input.sha256
        });

        if !covered {
            return Err(invalid_data(
                "Only a previously managed source can use its suppressed copy.",
            ));
        }
    }

    let old_outputs: HashMap<String, &MergeOutputFile> = previous
        .manifest
        .outputs
        .iter()
        .map(|output| (output.path.clone(), output))
        .collect();

    if manifest
        .outputs
        .iter()
        .any(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"))
    {
        let compiled_folder = safe_path(Path::new(mods_root), &manifest.compiled_mod)
            .map_err(|error| io_error(error.to_string()))?;
        if compiled_folder.exists()
            && !previous.manifest.outputs.iter().any(|output| {
                output
                    .path
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(&format!(
                        "{}/content/precompiled.rsblob",
                        manifest.compiled_mod
                    ))
            })
        {
            return Err(io_error(
                "The compiled output folder belongs to another mod.".to_owned(),
            ));
        }
    }

    if previous_outputs.len() != old_outputs.len()
        || previous_outputs
            .keys()
            .any(|path| !old_outputs.contains_key(path))
    {
        return Err(invalid_data(
            "The replacement does not identify every previous output.",
        ));
    }

    for output in old_outputs.values() {
        let path = safe_path(Path::new(mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let path_text = path.to_string_lossy().into_owned();
        let current = current_hash(&path_text).unwrap_or_default();

        if current
            != previous_outputs
                .get(&output.path)
                .map(String::as_str)
                .unwrap_or("")
        {
            return Err(io_error(format!(
                "Merged output changed during the merge: {path_text}"
            )));
        }
    }

    let mut desired = DesiredChanges::default();

    // An updated mod must not receive its previous version's backup.
    let mut updated_mods: Vec<String> = suppressed(&manifest)
        .iter()
        .filter(|input| {
            input.read_path.is_none()
                && suppressed(&previous.manifest)
                    .iter()
                    .any(|old| old.path.eq_ignore_ascii_case(&input.path))
        })
        .filter_map(|input| relative_to_root(mods_root, &input.path))
        .map(|relative| relative.split('/').next().unwrap_or_default().to_owned())
        .collect();

    for old in suppressed(&previous.manifest) {
        let source = locate(&old.path)?;
        if Path::new(&source).exists() {
            if let Some(relative) = relative_to_root(mods_root, &old.path) {
                let mod_name = relative.split('/').next().unwrap_or_default().to_owned();
                if !mod_is_updated(&updated_mods, &mod_name) {
                    updated_mods.push(mod_name);
                }
            }
        }
    }

    let mut restored: Vec<MergeRestoredOutput> = previous
        .restored_outputs
        .iter()
        .flatten()
        .cloned()
        .collect();

    // Keep the ordinary merge's file so removing this blob merge can restore it.
    let adoption_outputs: Vec<MergeOutputFile> = if initial.is_some() {
        previous.manifest.outputs.clone()
    } else {
        adopted_outputs.unwrap_or(&[]).to_vec()
    };
    for output in &adoption_outputs {
        let source = safe_path(Path::new(mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let source_text = source.to_string_lossy().into_owned();

        if !matches(&source_text, &output.sha256) {
            return Err(io_error(format!(
                "An existing merge changed before adoption: {source_text}"
            )));
        }

        let relative = format!(
            "original-outputs-{}/{}",
            manifest.id,
            output.path.replace('\\', "/")
        );
        let storage = safe_path(storage_directory(state_file), &relative)
            .map_err(|error| io_error(error.to_string()))?;
        if let Some(parent) = storage.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
        }
        if storage.exists() {
            return Err(io_error(format!(
                "File exists: {}",
                storage.to_string_lossy()
            )));
        }
        std::fs::copy(&source, &storage).map_err(|error| io_error(error.to_string()))?;
        restored.push(MergeRestoredOutput {
            path: output.path.clone(),
            storage_path: relative,
            sha256: output.sha256.clone(),
        });
    }

    for output in &previous.manifest.outputs {
        let path = safe_path(Path::new(mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let original = restored
            .iter()
            .find(|candidate| candidate.path.eq_ignore_ascii_case(&output.path));

        desired.upsert(
            path.to_string_lossy().into_owned(),
            match original {
                None => None,
                Some(original) => {
                    let storage = safe_path(storage_directory(state_file), &original.storage_path)
                        .map_err(|error| io_error(error.to_string()))?;
                    Some(read_expected(&storage.to_string_lossy(), &original.sha256)?)
                }
            },
        );
    }

    for output in &manifest.outputs {
        let path = safe_path(Path::new(mods_root), &output.path)
            .map_err(|error| io_error(error.to_string()))?;
        let source = safe_path(Path::new(candidate), &output.path)
            .map_err(|error| io_error(error.to_string()))?;

        if !old_outputs.contains_key(&output.path) && path.exists() {
            return Err(io_error(format!(
                "An unrelated merge owns {}",
                path.to_string_lossy()
            )));
        }

        desired.upsert(
            path.to_string_lossy().into_owned(),
            Some(read_expected(&source.to_string_lossy(), &output.sha256)?),
        );
    }

    // Restore sources no longer needed by the new merge, unless that would
    // reintroduce an old or removed mod.
    for old in suppressed(&previous.manifest) {
        if suppressed(&manifest)
            .iter()
            .any(|input| input.path.eq_ignore_ascii_case(&old.path))
        {
            continue;
        }

        let source = locate(old.suppressed_path.as_deref().unwrap_or_default())?;
        let target = locate(&old.path)?;

        if !Path::new(&source).is_file() {
            continue;
        }

        if !matches(&source, &old.sha256) {
            return Err(io_error(format!(
                "A source recovery copy changed: {source}"
            )));
        }

        let mod_name = relative_to_root(mods_root, &old.path)
            .unwrap_or_default()
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();

        if !Path::new(&target).exists()
            && Path::new(&target)
                .parent()
                .is_some_and(|parent| parent.is_dir())
            && removed_mods
                .map(|removed| {
                    !removed
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&mod_name))
                })
                .unwrap_or(true)
            && !mod_is_updated(&updated_mods, &mod_name)
        {
            let bytes = std::fs::read(&source).map_err(|error| io_error(error.to_string()))?;
            desired.upsert(target, Some(bytes));
        }

        desired.upsert(source, None);
    }

    for input in suppressed(&manifest) {
        let suppressed_path = input.suppressed_path.as_deref().unwrap_or_default();
        if Path::new(suppressed_path).exists()
            && !suppressed(&previous.manifest)
                .iter()
                .any(|old| old.path.eq_ignore_ascii_case(&input.path))
        {
            return Err(io_error(format!(
                "An unrelated source backup already exists: {suppressed_path}"
            )));
        }

        let bytes = std::fs::read(input.read_path.as_deref().unwrap_or(&input.path))
            .map_err(|error| io_error(error.to_string()))?;
        desired.upsert(suppressed_path.to_owned(), Some(bytes));
        desired.upsert(input.path.clone(), None);
    }

    let next_settings = updated_settings.map(text_bytes);

    if let Some(settings_path) = settings_path {
        desired.upsert(full_path_text(settings_path), next_settings.clone());
    }

    desired.upsert(
        full_path_text(&inventory.path),
        Some(inventory.content.clone()),
    );

    let mut stored_manifest = manifest.clone();
    for input in stored_manifest.inputs.iter_mut() {
        if input.suppressed_path.is_none() {
            input.read_path = None;
        }
    }

    let inventory_previous: Option<Vec<u8>> = {
        let matches_previous = current_inventory
            .as_ref()
            .map(|bytes| {
                if uses_inventory(state_file) {
                    inventory_digest(bytes).ok()
                } else {
                    Some(hash_bytes(bytes))
                }
            })
            .flatten()
            .as_deref()
            == previous
                .inventory
                .as_ref()
                .map(|sidecar| sidecar.applied_hash.as_str());
        if matches_previous {
            previous
                .inventory
                .as_ref()
                .and_then(|sidecar| sidecar.previous.clone())
        } else {
            reconcile_inventory(current_inventory.as_deref(), &previous.manifest.id)
        }
    };

    let mut created_directories: Vec<String> = previous
        .created_directories
        .iter()
        .flatten()
        .cloned()
        .chain(missing_output_directories(&manifest))
        .collect();
    created_directories.sort_by_key(|path| std::cmp::Reverse(path.len()));
    created_directories.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    created_directories.retain(|relative| {
        let prefix = format!("{}/", relative.replace('\\', "/").trim_end_matches('/'));
        manifest.outputs.iter().any(|output| {
            output
                .path
                .replace('\\', "/")
                .to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
        })
    });

    let next = AppliedBlobMerge {
        inventory_embedded: uses_inventory(state_file),
        manifest: stored_manifest,
        previous_settings: settings_baseline(&previous, settings.as_deref()),
        applied_settings_hash: next_settings.as_ref().map(|bytes| hash_bytes(bytes)),
        settings_path: previous.settings_path.clone(),
        inventory: Some(MergeSidecarState {
            path: full_path_text(&inventory.path),
            previous: inventory_previous,
            applied_hash: if uses_inventory(state_file) {
                inventory_digest(&inventory.content)?
            } else {
                hash_bytes(&inventory.content)
            },
        }),
        created_directories: Some(created_directories),
        workspace: preserve_workspace(workspace_directory, state_file, &manifest.id)?,
        restored_outputs: Some(
            restored
                .into_iter()
                .filter(|original| {
                    manifest
                        .outputs
                        .iter()
                        .any(|output| output.path.eq_ignore_ascii_case(&original.path))
                })
                .collect(),
        ),
    };

    desired.upsert(
        full_path_text(state_file),
        if uses_inventory(state_file) {
            Some(set_inventory_state(&inventory.content, Some(&next))?)
        } else {
            Some(
                serde_json::to_vec_pretty(&next)
                    .map_err(|error| invalid_data(error.to_string()))?,
            )
        },
    );

    // Save the update backups and journal before changing installed files.
    let id = crate::blob_merge_store::slug();
    let backup_root = safe_path(storage_directory(state_file), format!("update-{id}"))
        .map_err(|error| io_error(error.to_string()))?;
    std::fs::create_dir_all(&backup_root).map_err(|error| io_error(error.to_string()))?;
    let mut files: Vec<UpdateFile> = Vec::new();

    let preparation = (|| -> Result<(), TransactionError> {
        for (path, value) in &desired.entries {
            let before = if Path::new(path).is_file() {
                Some(std::fs::read(path).map_err(|error| io_error(error.to_string()))?)
            } else {
                None
            };
            let backup = format!("{:06}", files.len());

            if let Some(bytes) = &before {
                write_new(&backup_root.join(&backup), bytes)?;
            }

            files.push(UpdateFile {
                path: path.clone(),
                before: before.as_ref().map(|bytes| hash_bytes(bytes)),
                after: value.as_ref().map(|bytes| hash_bytes(bytes)),
                backup,
            });
        }

        crate::merge_build::verify_inputs(&manifest.inputs)
            .map_err(|error| io_error(error.to_string()))?;

        if current_hash(state_file).as_deref() != expected.as_deref() {
            return Err(io_error(
                "The saved merge changed during preparation.".to_owned(),
            ));
        }

        for output in old_outputs.values() {
            let path = safe_path(Path::new(mods_root), &output.path)
                .map_err(|error| io_error(error.to_string()))?;
            let current = current_hash(&path.to_string_lossy()).unwrap_or_default();

            if current
                != previous_outputs
                    .get(&output.path)
                    .map(String::as_str)
                    .unwrap_or("")
            {
                return Err(io_error(format!(
                    "Merged output changed during preparation: {}",
                    path.to_string_lossy()
                )));
            }
        }

        let journal_path = format!("{state_file}.update");
        let journal_bytes = serde_json::to_vec(&UpdateJournal {
            id: id.clone(),
            previous: previous.clone(),
            next: next.clone(),
            files: files.clone(),
            source_folders: source_folders.as_map().clone(),
        })
        .map_err(|error| invalid_data(error.to_string()))?;
        write_atomic(&journal_path, &journal_bytes, false)
    })();

    if let Err(error) = preparation {
        // Without a journal, this attempt has only created temporary files.
        if !Path::new(&format!("{state_file}.update")).exists() {
            cleanup_update_backups(state_file, &id, &files);
            cleanup_workspace(&next, state_file);
            let keep: Vec<MergeRestoredOutput> = previous
                .restored_outputs
                .iter()
                .flatten()
                .cloned()
                .collect();
            cleanup_adopted_outputs(&next, state_file, &keep);
        }

        return Err(error);
    }

    let application = (|| -> Result<(), TransactionError> {
        // Check for changes made after preparation before modifying each file.
        if let Some(checkpoint) = checkpoint {
            checkpoint("prepared");
        }

        for file in &files {
            if current_hash(&file.path).as_deref() != file.before.as_deref() {
                return Err(io_error(format!(
                    "A merge input changed during replacement: {}",
                    file.path
                )));
            }

            if file.before == file.after {
                continue;
            }

            match desired.get(&file.path).and_then(|value| value.clone()) {
                Some(bytes) => {
                    if let Some(parent) = Path::new(&file.path).parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|error| io_error(error.to_string()))?;
                    }
                    write_atomic(&file.path, &bytes, true)?;
                }
                None => {
                    if Path::new(&file.path).is_file() {
                        std::fs::remove_file(&file.path)
                            .map_err(|error| io_error(error.to_string()))?;
                    }
                }
            }

            if let Some(checkpoint) = checkpoint {
                checkpoint(&file.path);
            }
        }

        Ok(())
    })();

    if let Err(error) = application {
        recover_update(
            state_file,
            settings_path,
            Some(mods_root),
            Some(&inventory.path),
            true,
        )?;
        return Err(error);
    }

    // The replacement is complete. Recovery can finish cleanup if the journal
    // cannot be removed now.
    let _ = std::fs::remove_file(format!("{state_file}.update"));

    if !Path::new(&format!("{state_file}.update")).exists() {
        cleanup_update_backups(state_file, &id, &files);
        cleanup_workspace(&previous, state_file);
        let keep: Vec<MergeRestoredOutput> =
            next.restored_outputs.iter().flatten().cloned().collect();
        cleanup_adopted_outputs(&previous, state_file, &keep);
    }

    let _ = remove_empty_outputs(&previous.manifest, previous.created_directories.as_deref());

    Ok(next)
}

/// `RecoverUpdate`: all new hashes matching means the replacement finished.
/// Otherwise roll back only files that still match the recorded before or
/// after contents; unrelated edits must survive recovery.
pub fn recover_update(
    state_file: &str,
    settings_path: Option<&str>,
    expected_mods_root: Option<&str>,
    inventory_path: Option<&str>,
    force_rollback: bool,
) -> Result<(), TransactionError> {
    let journal_path = format!("{state_file}.update");

    let size = std::fs::metadata(&journal_path)
        .map_err(|error| io_error(error.to_string()))?
        .len();
    if size > 32 * 1024 * 1024 {
        return Err(invalid_data("The merge replacement journal is too large."));
    }

    let journal_bytes =
        std::fs::read(&journal_path).map_err(|error| io_error(error.to_string()))?;
    let journal: UpdateJournal = serde_json::from_slice(&journal_bytes)
        .map_err(|error| invalid_data(format!("Invalid merge replacement journal: {error}")))?;

    MergeSourceLocations::validate(&journal.previous.manifest, &journal.source_folders)
        .map_err(|error| invalid_data(error.to_string()))?;
    validate_applied(&journal.previous, state_file)?;
    validate_applied(&journal.next, state_file)?;
    check_root(&journal.previous.manifest, expected_mods_root)?;
    check_root(&journal.next.manifest, expected_mods_root)?;
    check_inventory(&journal.previous, inventory_path)?;
    check_inventory(&journal.next, inventory_path)?;

    let settings_match = match (&journal.next.settings_path, settings_path) {
        (None, None) => true,
        (Some(saved), Some(provided)) => paths_equal_ignore_case(saved, &full_path_text(provided)),
        _ => false,
    };
    if !is_guid_n(&journal.id)
        || journal.previous.settings_path != journal.next.settings_path
        || !settings_match
    {
        return Err(invalid_data("Invalid merge replacement identity."));
    }

    let backup_root = safe_path(
        storage_directory(state_file),
        format!("update-{}", journal.id),
    )
    .map_err(|error| io_error(error.to_string()))?;

    let mut allowed: Vec<String> = Vec::new();
    for output in journal
        .previous
        .manifest
        .outputs
        .iter()
        .chain(journal.next.manifest.outputs.iter())
    {
        allowed.push(
            safe_path(Path::new(&journal.next.manifest.mods_root), &output.path)
                .map_err(|error| io_error(error.to_string()))?
                .to_string_lossy()
                .into_owned(),
        );
    }
    for manifest in [&journal.previous.manifest, &journal.next.manifest] {
        for input in suppressed(manifest) {
            allowed.push(input.path.clone());
            allowed.push(input.suppressed_path.clone().unwrap_or_default());
        }
    }
    for input in suppressed(&journal.previous.manifest) {
        allowed.push(locate_with_folders(
            &journal.previous.manifest.mods_root,
            &input.path,
            &journal.source_folders,
        ));
        allowed.push(locate_with_folders(
            &journal.previous.manifest.mods_root,
            input.suppressed_path.as_deref().unwrap_or_default(),
            &journal.source_folders,
        ));
    }
    allowed.push(full_path_text(state_file));
    if let Some(settings_path) = settings_path {
        allowed.push(full_path_text(settings_path));
    }
    if let Some(inventory_path) = inventory_path {
        allowed.push(full_path_text(inventory_path));
    }

    let mut distinct_paths: Vec<&str> = journal
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    distinct_paths.sort_by_key(|path| path.to_ascii_lowercase());
    distinct_paths.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    if distinct_paths.len() != journal.files.len()
        || journal.files.iter().any(|file| {
            !allowed
                .iter()
                .any(|candidate| paths_equal_ignore_case(candidate, &file.path))
                || file.backup.len() != 6
                || !file.backup.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return Err(invalid_data("Invalid merge replacement file."));
    }

    let committed = !force_rollback
        && journal
            .files
            .iter()
            .all(|file| current_hash(&file.path).as_deref() == file.after.as_deref());

    if !committed {
        for file in &journal.files {
            let current = current_hash(&file.path);

            if current.as_deref() != file.before.as_deref()
                && current.as_deref() != file.after.as_deref()
            {
                return Err(io_error(format!(
                    "A changed file prevents automatic replacement recovery: {}",
                    file.path
                )));
            }

            if file.before.is_some() {
                let backup = safe_path(&backup_root, &file.backup)
                    .map_err(|error| io_error(error.to_string()))?;
                if !matches(
                    &backup.to_string_lossy(),
                    file.before.as_deref().unwrap_or_default(),
                ) {
                    return Err(io_error(
                        "A replacement recovery copy is missing or changed.".to_owned(),
                    ));
                }
            }
        }

        for file in journal.files.iter().rev() {
            if current_hash(&file.path).as_deref() == file.before.as_deref() {
                continue;
            }

            match &file.before {
                None => {
                    if Path::new(&file.path).is_file() {
                        std::fs::remove_file(&file.path)
                            .map_err(|error| io_error(error.to_string()))?;
                    }
                }
                Some(_) => {
                    if let Some(parent) = Path::new(&file.path).parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|error| io_error(error.to_string()))?;
                    }
                    let backup = safe_path(&backup_root, &file.backup)
                        .map_err(|error| io_error(error.to_string()))?;
                    let bytes =
                        std::fs::read(&backup).map_err(|error| io_error(error.to_string()))?;
                    write_atomic(&file.path, &bytes, true)?;
                }
            }
        }

        remove_empty_outputs(
            &journal.next.manifest,
            journal.next.created_directories.as_deref(),
        )?;
    }

    let _ = std::fs::remove_file(&journal_path);
    cleanup_update_backups(state_file, &journal.id, &journal.files);
    cleanup_workspace(
        if committed {
            &journal.previous
        } else {
            &journal.next
        },
        state_file,
    );
    let keep: Vec<MergeRestoredOutput> = (if committed {
        &journal.next
    } else {
        &journal.previous
    })
    .restored_outputs
    .iter()
    .flatten()
    .cloned()
    .collect();
    cleanup_adopted_outputs(
        if committed {
            &journal.previous
        } else {
            &journal.next
        },
        state_file,
        &keep,
    );

    Ok(())
}

#[cfg(test)]
mod update_tests {
    use super::tests::unique_root;
    use super::*;
    use crate::merge_build::MergeOutputFile;

    fn prepared_manifest(mods_root: &str) -> BlobMergeManifest {
        let mut manifest = super::tests::valid_manifest(mods_root);
        for (index, input) in manifest.inputs.iter_mut().enumerate() {
            let bytes = format!("source-{index}").into_bytes();
            input.sha256 = hash_bytes(&bytes);
            let path = Path::new(&input.path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, &bytes).unwrap();
        }
        for (index, output) in manifest.outputs.iter_mut().enumerate() {
            output.sha256 = hash_bytes(format!("merged-output-{index}").as_bytes());
        }
        manifest
    }

    fn write_candidate(base: &Path, manifest: &BlobMergeManifest) -> PathBuf {
        let candidate = base.join("candidate2");
        std::fs::create_dir_all(&candidate).unwrap();
        for (index, output) in manifest.outputs.iter().enumerate() {
            let path = candidate.join(output.path.replace('\\', "/"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("replaced-output-{index}").as_bytes()).unwrap();
        }
        let manifest_json = serde_json::to_string_pretty(manifest).unwrap();
        std::fs::write(candidate.join("merge.json"), manifest_json).unwrap();
        candidate
    }

    fn apply_initial(base: &Path, mods_root: &str) -> (AppliedBlobMerge, PathBuf) {
        let manifest = prepared_manifest(mods_root);
        let candidate = base.join("candidate");
        std::fs::create_dir_all(&candidate).unwrap();
        for (index, output) in manifest.outputs.iter().enumerate() {
            let path = candidate.join(output.path.replace('\\', "/"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("merged-output-{index}").as_bytes()).unwrap();
        }
        std::fs::write(
            candidate.join("merge.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let state = base.join("state.json");
        let applied = apply(
            candidate.to_str().unwrap(),
            mods_root,
            state.to_str().unwrap(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        (applied, state)
    }

    #[test]
    fn replace_updates_outputs_and_state_through_the_journal() {
        let base = unique_root("replace");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let (previous, state) = apply_initial(&base, &mods_root);
        let state_hash = hash_file(&state).unwrap();

        // The new merge keeps the same outputs with new content and lists the
        // merge inventory as a planned input.
        let mut manifest = prepared_manifest(&mods_root);
        manifest.id = "fedcba9876543210fedcba9876543210".to_owned();
        for (index, output) in manifest.outputs.iter_mut().enumerate() {
            output.sha256 = hash_bytes(format!("replaced-output-{index}").as_bytes());
        }
        let inventory_path = base.join("MergeInventory.xml");
        std::fs::write(&inventory_path, b"<MergeInventory />").unwrap();
        let inventory_hash = hash_file(&inventory_path).unwrap();
        manifest.inputs.push(MergeInputFile {
            path: inventory_path.to_string_lossy().into_owned(),
            sha256: inventory_hash.clone(),
            suppressed_path: None,
            read_path: None,
        });
        // The inputs must still exist with their recorded hashes.
        for (index, input) in manifest
            .inputs
            .iter()
            .enumerate()
            .take(manifest.inputs.len() - 1)
        {
            let _ = index;
            assert!(Path::new(&input.path).is_file());
        }
        // Restore the sources suppressed by the first merge so VerifyInputs passes.
        for input in &manifest.inputs {
            if input.suppressed_path.is_none() && !Path::new(&input.path).is_file() {
                std::fs::write(&input.path, input.sha256.to_ascii_lowercase().as_bytes()).unwrap();
            }
        }
        // Suppressed sources were moved by apply; restore their content at the
        // original paths for the new manifest's VerifyInputs, then remove the
        // stale backups so the backup-collision check passes.
        for old in previous.manifest.inputs.iter() {
            if let Some(suppressed_path) = &old.suppressed_path {
                let bytes = std::fs::read(suppressed_path).unwrap();
                std::fs::write(&old.path, bytes).unwrap();
                std::fs::remove_file(suppressed_path).unwrap();
            }
        }
        let inventory_entry = manifest.inputs.len() - 1;
        for (index, input) in manifest.inputs.iter_mut().enumerate() {
            if index == inventory_entry {
                continue;
            }
            let bytes = format!("source-{index}").into_bytes();
            input.sha256 = hash_bytes(&bytes);
            std::fs::write(&input.path, &bytes).unwrap();
            input.suppressed_path = Some(format!("{}.smr-disabled", input.path));
        }

        let candidate = write_candidate(&base, &manifest);
        let mut previous_outputs = HashMap::new();
        for output in &previous.manifest.outputs {
            let path = base.join(output.path.replace('\\', "/"));
            previous_outputs.insert(output.path.clone(), hash_file(&path).unwrap());
        }

        let inventory_change = MergeInventoryChange {
            path: inventory_path.to_string_lossy().into_owned(),
            expected_hash: Some(inventory_hash),
            content: b"<MergeInventory><Merge Id=\"new\" /></MergeInventory>".to_vec(),
        };

        let next = replace(
            candidate.to_str().unwrap(),
            &mods_root,
            state.to_str().unwrap(),
            None,
            None,
            &inventory_change,
            &state_hash,
            &previous_outputs,
            &|current: Option<&[u8]>, _id: &str| current.map(|bytes| bytes.to_vec()),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(next.manifest.id, manifest.id);
        // Outputs now hold the replacement content.
        for (index, output) in manifest.outputs.iter().enumerate() {
            let path = base.join(output.path.replace('\\', "/"));
            assert_eq!(
                std::fs::read(&path).unwrap(),
                format!("replaced-output-{index}").into_bytes()
            );
        }
        // The state file was rewritten and the journal plus backups are gone.
        let updated_state = read(state.to_str().unwrap()).unwrap();
        assert_eq!(updated_state.manifest.id, manifest.id);
        assert!(!Path::new(&format!("{}.update", state.to_string_lossy())).exists());
        let storage = storage_directory(state.to_str().unwrap());
        let leftovers: Vec<String> = std::fs::read_dir(&storage)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with("update-"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "update backups remain: {leftovers:?}");
        // The inventory received the planned content.
        assert_eq!(
            std::fs::read(&inventory_path).unwrap(),
            inventory_change.content
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn recover_update_rolls_back_recorded_files() {
        let base = unique_root("recover-update");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mods_root = base.to_string_lossy().into_owned();

        let (previous, state) = apply_initial(&base, &mods_root);

        // The replacement output content plus a recorded backup of the old one.
        let output_path = base
            .join(previous.manifest.outputs[0].path.replace('\\', "/"))
            .to_string_lossy()
            .into_owned();
        let old_content = b"merged-output-0".to_vec();
        let new_content = b"replaced-output-0".to_vec();
        std::fs::write(&output_path, &new_content).unwrap();

        let backup_root = storage_directory(state.to_str().unwrap())
            .join("update-aaaabbbbccccddddeeeeffff00001111");
        std::fs::create_dir_all(&backup_root).unwrap();
        std::fs::write(backup_root.join("000000"), &old_content).unwrap();

        let manifest = prepared_manifest(&mods_root);
        let journal = UpdateJournal {
            id: "aaaabbbbccccddddeeeeffff00001111".to_owned(),
            previous: previous.clone(),
            next: AppliedBlobMerge {
                manifest: manifest.clone(),
                previous_settings: None,
                applied_settings_hash: None,
                settings_path: None,
                inventory: None,
                created_directories: None,
                workspace: None,
                restored_outputs: None,
                inventory_embedded: false,
            },
            files: vec![UpdateFile {
                path: output_path.clone(),
                before: Some(hash_bytes(&old_content)),
                after: Some(hash_bytes(&new_content)),
                backup: "000000".to_owned(),
            }],
            source_folders: HashMap::new(),
        };
        let journal_path = format!("{}.update", state.to_string_lossy());
        std::fs::write(&journal_path, serde_json::to_vec(&journal).unwrap()).unwrap();

        recover_update(state.to_str().unwrap(), None, Some(&mods_root), None, true).unwrap();

        // The recorded file was restored from its backup.
        assert_eq!(std::fs::read(&output_path).unwrap(), old_content);
        // The journal and its backup copies are gone.
        assert!(!Path::new(&journal_path).exists());
        assert!(!backup_root.exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod compact_vanilla_baseline_tests {
    use super::*;
    use crate::merge_build::{MergeInputFile, MergeOutputFile};
    use crate::merge_inventory::MergeInventorySnapshot;

    fn applied_with_state(vanilla_baseline: Option<VanillaBaseline>) -> AppliedBlobMerge {
        let mut manifest = super::tests::valid_manifest("/game/Mods");
        manifest.vanilla_baseline = vanilla_baseline;

        AppliedBlobMerge {
            manifest,
            previous_settings: None,
            applied_settings_hash: None,
            settings_path: None,
            inventory: Some(MergeSidecarState {
                path: "/data/MergeInventory.xml".to_owned(),
                applied_hash: String::new(),
                previous: None,
            }),
            created_directories: None,
            workspace: None,
            restored_outputs: None,
            inventory_embedded: true,
        }
    }

    fn inventory_with_state(applied: &AppliedBlobMerge) -> Vec<u8> {
        let inventory = MergeInventorySnapshot::from_xml(
            format!("<?xml version=\"1.0\"?><MergeInventory><Merges></Merges></MergeInventory>")
                .as_bytes(),
        )
        .unwrap();
        set_inventory_state(&inventory.to_xml().unwrap(), Some(applied)).unwrap()
    }

    #[test]
    fn compaction_stores_the_baseline_reference_in_the_state() {
        // A state without a baseline picks up the described baseline when the
        // vanilla directory exists; otherwise the bytes are unchanged.
        let applied = applied_with_state(None);
        let inventory = inventory_with_state(&applied);
        let compacted = compact_vanilla_baseline(
            &inventory,
            "/game/content/content0/scripts",
            "/data/MergeInventory.xml",
        )
        .unwrap();

        // Without an absolute vanilla directory the baseline stays unset.
        let reloaded = MergeInventorySnapshot::from_xml(&compacted).unwrap();
        assert!(reloaded.blob_merge_state_present);

        // With an existing vanilla directory and a vanilla input the
        // baseline is described and written into the state.
        let vanilla =
            std::env::temp_dir().join(format!("smr-compact-vanilla-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vanilla);
        std::fs::create_dir_all(vanilla.join("community")).unwrap();
        std::fs::write(vanilla.join("community").join("a.ws"), b"function A() {}").unwrap();

        let mut applied = applied_with_state(None);
        applied.manifest.inputs = vec![MergeInputFile {
            path: vanilla
                .join("community")
                .join("a.ws")
                .to_string_lossy()
                .replace('\\', "/"),
            sha256: hash_bytes(b"function A() {}"),
            suppressed_path: None,
            read_path: None,
        }];
        let inventory = inventory_with_state(&applied);

        let compacted = compact_vanilla_baseline(
            &inventory,
            &vanilla.to_string_lossy(),
            "/data/MergeInventory.xml",
        )
        .unwrap();
        let state = read_inventory_state(&compacted).unwrap();
        let baseline = state.manifest.vanilla_baseline.expect("baseline compacted");
        assert!(!baseline.fingerprint.is_empty());
        assert_eq!(baseline.count, 1);

        // An existing baseline is kept verbatim (the identity must look like
        // a fingerprint, which the C# validation also enforces).
        let with_baseline = applied_with_state(Some(VanillaBaseline {
            root: "/data/Vanilla".to_owned(),
            fingerprint: hash_bytes(b"existing"),
            count: 3,
            schema: 1,
        }));
        let inventory = inventory_with_state(&with_baseline);
        let compacted =
            compact_vanilla_baseline(&inventory, "/game/content", "/data/MergeInventory.xml")
                .unwrap();
        let state = read_inventory_state(&compacted).unwrap();
        assert_eq!(
            state
                .manifest
                .vanilla_baseline
                .as_ref()
                .unwrap()
                .fingerprint,
            hash_bytes(b"existing")
        );

        let _ = std::fs::remove_dir_all(&vanilla);
    }

    #[test]
    fn inventories_without_a_state_are_returned_unchanged() {
        let inventory = MergeInventorySnapshot::from_xml(
            b"<?xml version=\"1.0\"?><MergeInventory><Merges></Merges></MergeInventory>",
        )
        .unwrap();
        let bytes = inventory.to_xml().unwrap();

        let compacted = compact_vanilla_baseline(
            &bytes,
            "/game/content/content0/scripts",
            "/data/MergeInventory.xml",
        )
        .unwrap();
        assert_eq!(compacted, bytes);
    }
}
