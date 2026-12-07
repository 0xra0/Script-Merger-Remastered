//! Merge-inventory XML projection, persistence and safe discovery of outputs
//! that are not registered in the inventory.
//!
//! This ports the read/write and hash-backfill behavior from:
//! - `Inventory/MergeInventory.cs`
//! - `Inventory/MergeInventoryStore.cs`
//! - `Inventory/PathAbsence.cs`
//! - `Inventory/UnregisteredMergeOutputs.cs` (`Find`, not its destructive `Remove`)
//!
//! The writer follows the C# XmlSerializer element/attribute contract and
//! preserves the opaque BlobMergeState subtree. Transaction-aware state
//! compaction remains a separate operation.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::merge_build::{safe_path, MergeBuildError, DEFAULT_COMPILED_NAME, DEFAULT_LOOSE_NAME};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InventoryFileHash {
    pub hash: Option<String>,
    pub bundle_name: Option<String>,
    pub source_directory: Option<String>,
    pub source_file_path: Option<String>,
    pub origin: Option<String>,
    pub mod_io_id: i64,
    pub name: String,
    /// C# `FileHash.IsOutdated`.
    pub is_outdated: bool,
}

impl InventoryFileHash {
    pub fn is_external(&self) -> bool {
        self.source_directory
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InventoryMerge {
    pub relative_path: String,
    pub bundle_name: Option<String>,
    pub merged_mod_name: String,
    pub blob_merge_id: Option<String>,
    pub mods: Vec<InventoryFileHash>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryMergeKind {
    Script,
    Xml,
    Bundle,
    PrecompiledScript,
    Other,
}

impl InventoryMerge {
    pub fn kind(&self) -> InventoryMergeKind {
        if self.is_blob_merge() && self.relative_path.to_ascii_lowercase().ends_with(".rsblob") {
            InventoryMergeKind::PrecompiledScript
        } else if self.bundle_name.is_some() {
            InventoryMergeKind::Bundle
        } else if self.relative_path.to_ascii_lowercase().ends_with(".ws") {
            InventoryMergeKind::Script
        } else if self.relative_path.to_ascii_lowercase().ends_with(".xml") {
            InventoryMergeKind::Xml
        } else {
            InventoryMergeKind::Other
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InventoryChangeFlags {
    pub scripts_changed: bool,
    pub xml_changed: bool,
    pub bundle_changed: bool,
}

impl InventoryChangeFlags {
    pub fn has_changed(self) -> bool {
        self.scripts_changed || self.xml_changed || self.bundle_changed
    }

    fn include(&mut self, kind: InventoryMergeKind) {
        match kind {
            InventoryMergeKind::Script => self.scripts_changed = true,
            InventoryMergeKind::Xml => self.xml_changed = true,
            InventoryMergeKind::Bundle => self.bundle_changed = true,
            InventoryMergeKind::PrecompiledScript | InventoryMergeKind::Other => {}
        }
    }
}

impl InventoryMerge {
    pub fn is_blob_merge(&self) -> bool {
        self.blob_merge_id
            .as_deref()
            .is_some_and(|value| !value.is_empty())
    }

    pub fn is_bundle_content(&self) -> bool {
        self.bundle_name.is_some()
    }
}

/// Parsed, read-only view of the original `MergeInventory.xml`.
///
/// `load_error` mirrors C# `MergeInventory.LoadError`: an unreadable existing
/// inventory must not be treated as an empty inventory when discovering
/// outputs, because doing so could incorrectly classify registered files as
/// unregistered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeInventorySnapshot {
    pub merges: Vec<InventoryMerge>,
    pub load_error: Option<String>,
    pub blob_merge_state_present: bool,
    /// Opaque XML for the transaction state. It is preserved verbatim because
    /// it contains a JSON-to-XML representation owned by BlobMergeTransaction.
    pub blob_merge_state_xml: Option<Vec<u8>>,
    /// Root namespace declarations are retained so opaque state fragments
    /// continue to resolve any prefixes inherited from the inventory root.
    pub root_xmlns: Vec<(String, String)>,
    pub change_flags: InventoryChangeFlags,
}

impl MergeInventorySnapshot {
    pub fn from_xml(bytes: &[u8]) -> Result<Self, InventoryXmlError> {
        let root = parse_xml(bytes)?;
        if root.name != "MergeInventory" {
            return Err(InventoryXmlError::InvalidRoot(root.name));
        }

        let mut snapshot = Self::default();
        snapshot.blob_merge_state_present = root.child("BlobMergeState").is_some();
        snapshot.blob_merge_state_xml = extract_blob_merge_state_xml(bytes)?;
        snapshot.root_xmlns = extract_root_xmlns(bytes)?;

        for node in root.children_named("Merge") {
            let mut merge = InventoryMerge {
                relative_path: node.child_text("RelativePath").unwrap_or_default(),
                bundle_name: node.child_text("BundleName"),
                merged_mod_name: node.child_text("MergedModName").unwrap_or_default(),
                blob_merge_id: node.child_text("BlobMergeId"),
                mods: Vec::new(),
            };

            for source in node.children_named("IncludedMod") {
                let mod_io_id = match source.attributes.get("ModIoId") {
                    Some(value) => {
                        value
                            .parse::<i64>()
                            .map_err(|_| InventoryXmlError::InvalidInteger {
                                field: "ModIoId",
                                value: value.clone(),
                            })?
                    }
                    None => 0,
                };

                merge.mods.push(InventoryFileHash {
                    hash: source.attributes.get("Hash").cloned(),
                    bundle_name: source.attributes.get("BundleName").cloned(),
                    source_directory: source.attributes.get("SourceDirectory").cloned(),
                    source_file_path: source.attributes.get("SourceFilePath").cloned(),
                    origin: source.attributes.get("Origin").cloned(),
                    is_outdated: source
                        .attributes
                        .get("IsOutdated")
                        .is_some_and(|value| value == "true"),
                    mod_io_id,
                    name: source.text.clone(),
                });
            }

            snapshot.merges.push(merge);
        }

        Ok(snapshot)
    }

    /// Read the inventory without modifying it. A missing file means an empty
    /// inventory; other read or XML errors are retained as `load_error`.
    pub fn read(path: impl AsRef<Path>) -> Self {
        match fs::read(path.as_ref()) {
            Ok(bytes) => match Self::from_xml(&bytes) {
                Ok(value) => value,
                Err(error) => Self {
                    load_error: Some(error.to_string()),
                    ..Self::default()
                },
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => Self {
                load_error: Some(error.to_string()),
                ..Self::default()
            },
        }
    }

    pub fn has_changed(&self) -> bool {
        self.change_flags.has_changed()
    }

    pub fn clear_change_tracking(&mut self) {
        self.change_flags = InventoryChangeFlags::default();
    }

    pub fn add_merge(&mut self, merge: InventoryMerge) {
        self.change_flags.include(merge.kind());
        self.merges.push(merge);
    }

    pub fn remove_merge(&mut self, index: usize) -> Option<InventoryMerge> {
        if index >= self.merges.len() {
            return None;
        }
        let merge = self.merges.remove(index);
        self.change_flags.include(merge.kind());
        Some(merge)
    }

    pub fn contains_mod_reference(&self, mod_name: &str) -> bool {
        self.merges.iter().any(|merge| {
            merge
                .mods
                .iter()
                .any(|source| source.name.eq_ignore_ascii_case(mod_name))
        })
    }

    /// Rename source references in memory. Like the C# implementation, this
    /// does not set collection-change flags because it mutates child records.
    pub fn rename_mod_references(&mut self, old_name: &str, new_name: &str) -> bool {
        let mut changed = false;
        for merge in &mut self.merges {
            for source in &mut merge.mods {
                if source.name.eq_ignore_ascii_case(old_name) {
                    source.name = new_name.to_owned();
                    changed = true;
                }
            }
        }
        changed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryXmlError {
    Xml(String),
    InvalidRoot(String),
    InvalidInteger { field: &'static str, value: String },
    MultipleRoots,
    UnclosedElement,
    InvalidCharacter(u32),
    InvalidBlobMergeState,
}

impl std::fmt::Display for InventoryXmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Xml(message) => write!(f, "Invalid merge inventory XML: {message}"),
            Self::InvalidRoot(name) => {
                write!(f, "Unexpected merge inventory root element: {name}")
            }
            Self::InvalidInteger { field, value } => {
                write!(f, "Invalid {field} value in merge inventory: {value}")
            }
            Self::MultipleRoots => f.write_str("Merge inventory XML contains multiple roots."),
            Self::UnclosedElement => {
                f.write_str("Merge inventory XML contains an unclosed element.")
            }
            Self::InvalidCharacter(value) => write!(f, "Invalid XML 1.0 character U+{value:04X}."),
            Self::InvalidBlobMergeState => {
                f.write_str("The preserved BlobMergeState XML is invalid.")
            }
        }
    }
}

impl std::error::Error for InventoryXmlError {}

#[derive(Debug, Clone, Default)]
struct XmlNode {
    name: String,
    attributes: BTreeMap<String, String>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|node| node.name == name)
    }

    fn child_text(&self, name: &str) -> Option<String> {
        let child = self.child(name)?;
        if child
            .attributes
            .get("nil")
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        {
            None
        } else {
            Some(child.text.clone())
        }
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> + 'a {
        self.children.iter().filter(move |node| node.name == name)
    }
}

pub(crate) fn local_name(bytes: &[u8]) -> String {
    let decoded = String::from_utf8_lossy(bytes);
    decoded.rsplit(':').next().unwrap_or_default().to_owned()
}

fn start_node(
    event: &BytesStart<'_>,
    reader: &Reader<&[u8]>,
) -> Result<XmlNode, InventoryXmlError> {
    let mut node = XmlNode {
        name: local_name(event.name().as_ref()),
        ..XmlNode::default()
    };

    for attribute in event.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
        let key = local_name(attribute.key.as_ref());
        let value = attribute
            .decode_and_unescape_value(reader.decoder())
            .map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
        node.attributes.insert(key, value.into_owned());
    }

    Ok(node)
}

fn attach_node(
    stack: &mut [XmlNode],
    root: &mut Option<XmlNode>,
    node: XmlNode,
) -> Result<(), InventoryXmlError> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err(InventoryXmlError::MultipleRoots);
    }
    Ok(())
}

fn parse_xml(bytes: &[u8]) -> Result<XmlNode, InventoryXmlError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => stack.push(start_node(&event, &reader)?),
            Ok(Event::Empty(event)) => {
                let node = start_node(&event, &reader)?;
                attach_node(&mut stack, &mut root, node)?;
            }
            Ok(Event::Text(event)) => {
                let text = event
                    .xml10_content()
                    .map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                if let Some(parent) = stack.last_mut() {
                    parent.text.push_str(&text);
                } else if !text.trim().is_empty() {
                    return Err(InventoryXmlError::Xml(
                        "Text appears outside the document element.".into(),
                    ));
                }
            }
            Ok(Event::CData(event)) => {
                let text = event
                    .xml10_content()
                    .map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                if let Some(parent) = stack.last_mut() {
                    parent.text.push_str(&text);
                } else {
                    return Err(InventoryXmlError::Xml(
                        "CDATA appears outside the document element.".into(),
                    ));
                }
            }
            Ok(Event::GeneralRef(event)) => {
                let name = event
                    .decode()
                    .map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                let reference = format!("&{name};");
                let text = quick_xml::escape::unescape(&reference)
                    .map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                if let Some(parent) = stack.last_mut() {
                    parent.text.push_str(&text);
                } else {
                    return Err(InventoryXmlError::Xml(
                        "Entity reference appears outside the document element.".into(),
                    ));
                }
            }
            Ok(Event::End(_)) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| InventoryXmlError::Xml("Unexpected closing element.".into()))?;
                attach_node(&mut stack, &mut root, node)?;
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(InventoryXmlError::Xml(error.to_string())),
        }
    }

    if !stack.is_empty() {
        return Err(InventoryXmlError::UnclosedElement);
    }

    root.ok_or_else(|| InventoryXmlError::Xml("Document has no root element.".into()))
}

/// Capture the original BlobMergeState element bytes so inventory rewrites do
/// not discard transaction recovery data. The element is a direct child of
/// MergeInventory; nested elements are included in the captured slice.
fn extract_blob_merge_state_xml(bytes: &[u8]) -> Result<Option<Vec<u8>>, InventoryXmlError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut depth = 0usize;
    let mut capture_start = None;
    let mut capture_depth = None;

    loop {
        let event_start = reader.buffer_position() as usize;
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                if depth == 1
                    && capture_start.is_none()
                    && local_name(event.name().as_ref()) == "BlobMergeState"
                {
                    capture_start = Some(event_start);
                    capture_depth = Some(depth + 1);
                }
                depth += 1;
            }
            Ok(Event::Empty(event)) => {
                if depth == 1 && local_name(event.name().as_ref()) == "BlobMergeState" {
                    let event_end = reader.buffer_position() as usize;
                    return Ok(Some(
                        bytes
                            .get(event_start..event_end)
                            .ok_or(InventoryXmlError::InvalidBlobMergeState)?
                            .to_vec(),
                    ));
                }
            }
            Ok(Event::End(_)) => {
                if capture_depth == Some(depth) {
                    let event_end = reader.buffer_position() as usize;
                    return Ok(Some(
                        bytes
                            .get(capture_start.unwrap_or(event_start)..event_end)
                            .ok_or(InventoryXmlError::InvalidBlobMergeState)?
                            .to_vec(),
                    ));
                }
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(InventoryXmlError::Xml(error.to_string())),
        }
    }

    Ok(None)
}

/// Preserve namespace declarations from the root because the opaque state
/// element may use prefixes declared there.
fn extract_root_xmlns(bytes: &[u8]) -> Result<Vec<(String, String)>, InventoryXmlError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) | Ok(Event::Empty(event)) => {
                let mut declarations = Vec::new();
                for attribute in event.attributes().with_checks(false) {
                    let attribute =
                        attribute.map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                    let name = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
                    if name == "xmlns" || name.starts_with("xmlns:") {
                        let value = attribute
                            .decode_and_unescape_value(reader.decoder())
                            .map_err(|error| InventoryXmlError::Xml(error.to_string()))?;
                        declarations.push((name, value.into_owned()));
                    }
                }
                return Ok(declarations);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(InventoryXmlError::Xml(error.to_string())),
        }
    }
    Err(InventoryXmlError::Xml(
        "Document has no root element.".into(),
    ))
}

/// Equivalent to C# `PathAbsence.IsConfirmed`: only a definite not-found
/// result confirms absence. Permission errors and other I/O failures are
/// deliberately treated as "not confirmed".
pub fn is_path_absence_confirmed(path: impl AsRef<Path>) -> bool {
    matches!(
        fs::symlink_metadata(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnregisteredMergeOutput {
    pub path: PathBuf,
    pub mod_root: PathBuf,
}

#[derive(Debug)]
pub enum UnregisteredOutputError {
    InventoryUnreadable(String),
    InvalidManagedPath(String),
    Io(io::Error),
}

impl std::fmt::Display for UnregisteredOutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InventoryUnreadable(message) => f.write_str(message),
            Self::InvalidManagedPath(message) => f.write_str(message),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for UnregisteredOutputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for UnregisteredOutputError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

fn map_managed_path_error(error: MergeBuildError) -> UnregisteredOutputError {
    match error {
        MergeBuildError::Io(error) => UnregisteredOutputError::Io(error),
        other => UnregisteredOutputError::InvalidManagedPath(other.to_string()),
    }
}

fn managed_path(root: &Path, relative: &str) -> Result<PathBuf, UnregisteredOutputError> {
    let normalized = relative.replace('\\', "/");
    safe_path(root, Path::new(&normalized)).map_err(map_managed_path_error)
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn valid_mod_directory_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.starts_with_ignore_ascii_case("mod")
        && !name.contains('/')
        && !name.contains('\\')
        && !name
            .chars()
            .any(|character| character.is_control() || "<>:\\\"|?*".contains(character))
        && Path::new(name)
            .file_name()
            .is_some_and(|file_name| file_name.to_string_lossy().as_ref() == name)
}

trait StartsWithIgnoreAsciiCase {
    fn starts_with_ignore_ascii_case(&self, prefix: &str) -> bool;
}

impl StartsWithIgnoreAsciiCase for str {
    fn starts_with_ignore_ascii_case(&self, prefix: &str) -> bool {
        self.get(..prefix.len())
            .is_some_and(|value| value.eq_ignore_ascii_case(prefix))
    }
}

fn add_name(names: &mut Vec<String>, seen: &mut HashSet<String>, value: &str) {
    let key = value.to_lowercase();
    if seen.insert(key) {
        names.push(value.to_owned());
    }
}

fn is_output(path: &Path) -> bool {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if file_name.eq_ignore_ascii_case("metadata.store") {
        return true;
    }

    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            ["ws", "xml", "bundle", "rsblob"]
                .iter()
                .any(|expected| extension.eq_ignore_ascii_case(expected))
        })
}

fn merge_output_relative_path(merge: &InventoryMerge) -> String {
    if merge.is_blob_merge() && merge.relative_path.ends_with_ignore_ascii_case(".rsblob") {
        format!("content/{}", merge.relative_path)
    } else if merge.relative_path.ends_with_ignore_ascii_case(".ws") {
        format!("content/scripts/{}", merge.relative_path)
    } else {
        merge.relative_path.clone()
    }
}

trait EndsWithIgnoreAsciiCase {
    fn ends_with_ignore_ascii_case(&self, suffix: &str) -> bool;
}

impl EndsWithIgnoreAsciiCase for str {
    fn ends_with_ignore_ascii_case(&self, suffix: &str) -> bool {
        self.get(self.len().saturating_sub(suffix.len())..)
            .is_some_and(|value| value.eq_ignore_ascii_case(suffix))
    }
}

fn enumerate_files_without_links(
    root: &Path,
    current: &Path,
    files: &mut Vec<PathBuf>,
) -> io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let file_type = entry.file_type()?;

        // C# EnumerationOptions skips ReparsePoint entries. Rust does not
        // follow symlinks here, including symlinked files.
        if file_type.is_symlink() {
            continue;
        }

        let path = entry.path();
        if file_type.is_dir() {
            enumerate_files_without_links(root, &path, files)?;
        } else if file_type.is_file() {
            // Keep every discovered path lexically beneath the approved mod
            // root; safe_path also rejects any link in an existing prefix.
            let relative = path.strip_prefix(root).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "Output escaped mod root.")
            })?;
            let checked = safe_path(root, relative).map_err(|error| match error {
                MergeBuildError::Io(error) => error,
                other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
            })?;
            files.push(checked);
        }
    }
    Ok(())
}

/// Find output files under directories the merger owns or is configured to
/// manage, excluding files already represented by the inventory.
///
/// This ports only the non-destructive `Find` operation. C# `Remove` moves
/// files, rebuilds bundle metadata and rolls back on failure; that transaction
/// is intentionally not approximated here.
pub fn find_unregistered_merge_outputs(
    mods_directory: impl AsRef<Path>,
    configured_name: &str,
    inventory: &MergeInventorySnapshot,
    managed_outputs: Option<&[PathBuf]>,
) -> Result<Vec<UnregisteredMergeOutput>, UnregisteredOutputError> {
    if let Some(error) = &inventory.load_error {
        return Err(UnregisteredOutputError::InventoryUnreadable(error.clone()));
    }

    let mods_directory = mods_directory.as_ref();
    if !mods_directory.is_dir() {
        return Ok(Vec::new());
    }

    let mut owned = HashSet::new();
    if let Some(outputs) = managed_outputs {
        owned.extend(outputs.iter().map(|path| path_key(path)));
    }

    // Build the exact set of mod roots whose output folders are managed.
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    add_name(&mut names, &mut seen, configured_name);
    add_name(&mut names, &mut seen, DEFAULT_LOOSE_NAME);
    add_name(&mut names, &mut seen, DEFAULT_COMPILED_NAME);

    for merge in &inventory.merges {
        add_name(&mut names, &mut seen, &merge.merged_mod_name);

        let mod_root = managed_path(mods_directory, &merge.merged_mod_name)?;
        if merge.is_bundle_content() {
            let bundle = managed_path(
                &mod_root,
                &format!(
                    "content/{}",
                    merge.bundle_name.as_deref().unwrap_or_default()
                ),
            )?;
            owned.insert(path_key(&bundle));
            if let Some(parent) = bundle.parent() {
                owned.insert(path_key(&parent.join("metadata.store")));
            }
        } else {
            let output = managed_path(&mod_root, &merge_output_relative_path(merge))?;
            owned.insert(path_key(&output));
        }
    }

    // C# also recognizes generated compiled-output folders left behind after
    // the configured compiled folder name changed.
    for entry in fs::read_dir(mods_directory)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let is_directory = file_type.is_dir() || (file_type.is_symlink() && entry.path().is_dir());
        if !is_directory {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with_ignore_ascii_case("mod")
            && name.to_ascii_lowercase().ends_with("smr_mergedcompiled")
        {
            add_name(&mut names, &mut seen, &name);
        }
    }

    let mut result = Vec::new();
    for name in names {
        if !valid_mod_directory_name(&name) {
            continue;
        }

        let mod_root = managed_path(mods_directory, &name)?;
        if !mod_root.is_dir() {
            continue;
        }

        let mut files = Vec::new();
        enumerate_files_without_links(&mod_root, &mod_root, &mut files)?;

        for path in files {
            if is_output(&path) && !owned.contains(&path_key(&path)) {
                result.push(UnregisteredMergeOutput {
                    path,
                    mod_root: mod_root.clone(),
                });
            }
        }
    }

    result.sort_by(|left, right| path_key(&left.path).cmp(&path_key(&right.path)));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("smr-inventory-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(root: &Path, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<MergeInventory xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <Merge>
    <RelativePath>scripts/owned.ws</RelativePath>
    <IncludedMod Hash="ABC" BundleName="scripts.bundle" SourceDirectory="external" SourceFilePath="C:\mods\source.ws" Origin="mod.io" ModIoId="42">SourceMod</IncludedMod>
    <MergedModName>modOwned</MergedModName>
    <BlobMergeId>blob-1</BlobMergeId>
  </Merge>
  <Merge>
    <RelativePath>archive.bundle</RelativePath>
    <BundleName>bundles/archive.bundle</BundleName>
    <MergedModName>modBundle</MergedModName>
  </Merge>
  <BlobMergeState><Manifest><Id>blob-1</Id></Manifest></BlobMergeState>
</MergeInventory>"#;

    #[test]
    fn parses_inventory_records_and_xml_serializer_attributes() {
        let inventory = MergeInventorySnapshot::from_xml(SAMPLE.as_bytes()).unwrap();
        assert_eq!(inventory.merges.len(), 2);
        assert!(inventory.blob_merge_state_present);

        let source = &inventory.merges[0].mods[0];
        assert_eq!(source.name, "SourceMod");
        assert_eq!(source.hash.as_deref(), Some("ABC"));
        assert_eq!(source.mod_io_id, 42);
        assert!(source.is_external());
        assert!(inventory.merges[0].is_blob_merge());
        assert!(inventory.merges[1].is_bundle_content());
    }

    #[test]
    fn parses_xml_character_references_in_mod_names() {
        let xml = r#"<MergeInventory><Merge><RelativePath>source.ws</RelativePath><MergedModName>modMerged</MergedModName><IncludedMod>Source&amp;Mod</IncludedMod></Merge></MergeInventory>"#;
        let inventory = MergeInventorySnapshot::from_xml(xml.as_bytes()).unwrap();
        assert_eq!(inventory.merges[0].mods[0].name, "Source&Mod");
    }

    #[test]
    fn missing_inventory_is_empty_but_malformed_inventory_retains_error() {
        let root = temp_dir("read");
        let missing = MergeInventorySnapshot::read(root.join("missing.xml"));
        assert!(missing.merges.is_empty());
        assert!(missing.load_error.is_none());

        let path = write(&root, "MergeInventory.xml", b"<MergeInventory><Merge>");
        let malformed = MergeInventorySnapshot::read(path);
        assert!(malformed.load_error.is_some());
        assert!(matches!(
            find_unregistered_merge_outputs(root.join("mods"), "modConfigured", &malformed, None),
            Err(UnregisteredOutputError::InventoryUnreadable(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovery_reports_only_unowned_managed_output_files() {
        let root = temp_dir("discovery");
        let mods = root.join("Mods");
        write(&mods, "modConfigured/content/scripts/owned.ws", b"owned");
        write(&mods, "modConfigured/content/scripts/orphan.ws", b"orphan");
        write(&mods, "modConfigured/content/extra.xml", b"xml");
        write(&mods, "modConfigured/content/readme.txt", b"ignore");
        write(
            &mods,
            "modzzSMR_MergedCompiled/content/precompiled.rsblob",
            b"blob",
        );
        write(&mods, "modUnrelated/content/not-scanned.ws", b"ignore");

        let inventory = MergeInventorySnapshot::from_xml(SAMPLE.as_bytes()).unwrap();
        let result =
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None).unwrap();

        let relative: Vec<String> = result
            .iter()
            .map(|output| {
                output
                    .path
                    .strip_prefix(&mods)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();

        assert_eq!(
            relative,
            vec![
                "modConfigured/content/extra.xml".to_owned(),
                "modConfigured/content/scripts/orphan.ws".to_owned(),
                // The SAMPLE script record belongs to modOwned and its blob merge
                // maps to content/scripts/scripts/owned.ws there (C# ModFilePath),
                // so this copy under modConfigured is genuinely unowned.
                "modConfigured/content/scripts/owned.ws".to_owned(),
                "modzzSMR_MergedCompiled/content/precompiled.rsblob".to_owned(),
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inventory_owned_blob_and_bundle_outputs_are_excluded() {
        let root = temp_dir("owned");
        let mods = root.join("Mods");
        write(&mods, "modOwned/content/scripts/scripts/owned.ws", b"loose");
        write(&mods, "modOwned/content/owned.rsblob", b"blob");
        write(&mods, "modBundle/content/bundles/archive.bundle", b"bundle");
        write(
            &mods,
            "modBundle/content/bundles/metadata.store",
            b"metadata",
        );
        write(&mods, "modBundle/content/bundles/orphan.xml", b"orphan");

        let xml = r#"<MergeInventory>
          <Merge><RelativePath>owned.rsblob</RelativePath><MergedModName>modOwned</MergedModName><BlobMergeId>id</BlobMergeId></Merge>
          <Merge><RelativePath>scripts/owned.ws</RelativePath><MergedModName>modOwned</MergedModName></Merge>
          <Merge><RelativePath>archive.bundle</RelativePath><BundleName>bundles/archive.bundle</BundleName><MergedModName>modBundle</MergedModName></Merge>
        </MergeInventory>"#;
        let inventory = MergeInventorySnapshot::from_xml(xml.as_bytes()).unwrap();
        let result =
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None).unwrap();
        assert_eq!(result.len(), 1);
        assert!(result[0].path.ends_with("orphan.xml"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bundle_metadata_is_owned_with_the_bundle() {
        let root = temp_dir("metadata");
        let mods = root.join("Mods");
        write(&mods, "modBundle/content/bundles/archive.bundle", b"bundle");
        write(
            &mods,
            "modBundle/content/bundles/metadata.store",
            b"metadata",
        );

        let xml = r#"<MergeInventory><Merge><RelativePath>archive.bundle</RelativePath><BundleName>bundles/archive.bundle</BundleName><MergedModName>modBundle</MergedModName></Merge></MergeInventory>"#;
        let inventory = MergeInventorySnapshot::from_xml(xml.as_bytes()).unwrap();
        let result =
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None).unwrap();
        assert!(result.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn traversal_in_inventory_is_rejected_before_discovery() {
        let root = temp_dir("traversal");
        let mods = root.join("Mods");
        fs::create_dir_all(&mods).unwrap();
        let xml = r#"<MergeInventory><Merge><RelativePath>../../../outside.ws</RelativePath><MergedModName>modOwned</MergedModName></Merge></MergeInventory>"#;
        let inventory = MergeInventorySnapshot::from_xml(xml.as_bytes()).unwrap();
        assert!(matches!(
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None),
            Err(UnregisteredOutputError::InvalidManagedPath(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn configured_managed_outputs_are_excluded_case_insensitively() {
        let root = temp_dir("managed");
        let mods = root.join("Mods");
        let output = write(&mods, "modConfigured/content/scripts/owned.ws", b"output");
        let inventory = MergeInventorySnapshot::default();
        let result = find_unregistered_merge_outputs(
            &mods,
            "modConfigured",
            &inventory,
            Some(&[output.clone()]),
        )
        .unwrap();
        assert!(result.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scans_only_known_roots_and_output_extensions() {
        let root = temp_dir("roots");
        let mods = root.join("Mods");
        write(&mods, "modConfigured/nested/file.bin", b"ignore");
        write(&mods, "modConfigured/nested/file.XML", b"report");
        write(&mods, "modOther/content/file.bundle", b"ignore");
        let inventory = MergeInventorySnapshot::default();
        let result =
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None).unwrap();
        assert_eq!(result.len(), 1);
        assert!(result[0].path.ends_with("file.XML"));
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn recursive_discovery_skips_symlinked_directories_and_files() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("symlinks");
        let mods = root.join("Mods");
        let outside = root.join("outside");
        fs::create_dir_all(&mods).unwrap();
        write(&outside, "external.ws", b"outside");
        fs::create_dir_all(mods.join("modConfigured")).unwrap();
        symlink(&outside, mods.join("modConfigured/linked-dir")).unwrap();
        symlink(
            outside.join("external.ws"),
            mods.join("modConfigured/linked.ws"),
        )
        .unwrap();

        let inventory = MergeInventorySnapshot::default();
        let result =
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None).unwrap();
        assert!(result.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_managed_mod_root_is_rejected() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("root-link");
        let mods = root.join("Mods");
        let outside = root.join("outside");
        fs::create_dir_all(&mods).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, mods.join("modConfigured")).unwrap();

        let inventory = MergeInventorySnapshot::default();
        assert!(matches!(
            find_unregistered_merge_outputs(&mods, "modConfigured", &inventory, None),
            Err(UnregisteredOutputError::InvalidManagedPath(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn absence_requires_a_definite_not_found_result() {
        let root = temp_dir("absence");
        let existing = write(&root, "present.ws", b"present");
        assert!(!is_path_absence_confirmed(existing));
        assert!(is_path_absence_confirmed(root.join("missing.ws")));
        assert!(is_path_absence_confirmed(
            root.join("missing-parent/file.ws")
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inventory_mod_reference_rename_is_case_insensitive() {
        let mut inventory = MergeInventorySnapshot::from_xml(SAMPLE.as_bytes()).unwrap();
        assert!(inventory.contains_mod_reference("sourcemod"));
        assert!(inventory.rename_mod_references("SOURCEMOD", "RenamedMod"));
        assert!(inventory.contains_mod_reference("renamedmod"));
        assert!(!inventory.contains_mod_reference("SourceMod"));
    }

    #[test]
    fn invalid_mod_folder_names_are_not_scanned() {
        let root = temp_dir("invalid-name");
        let mods = root.join("Mods");
        write(&mods, "modGood/file.ws", b"good");
        write(&mods, "modBad:name/file.ws", b"bad");
        let inventory = MergeInventorySnapshot::default();
        let result = find_unregistered_merge_outputs(&mods, "modGood", &inventory, None).unwrap();
        assert_eq!(result.len(), 1);
        assert!(result[0].path.ends_with("file.ws"));

        let invalid_root =
            find_unregistered_merge_outputs(&mods, "modBad:name", &inventory, None).unwrap();
        assert!(invalid_root.is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}

/// `UnregisteredMergeOutputs.Remove`: move confirmed unregistered outputs to
/// temporary names, rebuild bundle metadata when bundles remain, restore
/// unclaimed disabled originals and prune empty directories — rolling back
/// every completed step on failure.
///
/// The C# version detects the game process through the OS process list; the
/// Rust engine takes that decision from the caller (`game_running`), matching
/// the other workflow ports (a documented platform difference).
pub fn remove_unregistered_merge_outputs<F, G>(
    mods_directory: impl AsRef<Path>,
    outputs: &[UnregisteredMergeOutput],
    mut rebuild_metadata: F,
    game_running: G,
    disabled_originals: &[String],
) -> Result<bool, io::Error>
where
    F: FnMut(&Path) -> bool,
    G: Fn() -> bool,
{
    let mods = mods_directory.as_ref();
    let disabled_originals = disabled_originals.to_vec();

    if outputs.is_empty() && disabled_originals.is_empty() {
        return Ok(true);
    }

    if game_running() {
        return Err(io::Error::other(
            "Close The Witcher 3 before applying or restoring a merge.",
        ));
    }

    struct MovedFile {
        original: PathBuf,
        temporary: PathBuf,
    }
    struct RestoredFile {
        original: PathBuf,
        disabled: PathBuf,
    }

    let mut moved: Vec<MovedFile> = Vec::new();
    let mut restored: Vec<RestoredFile> = Vec::new();
    let mut metadata: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::new();
    let mut rebuilt: Vec<PathBuf> = Vec::new();
    let mut committed = false;

    let relative =
        |path: &Path| -> PathBuf { path.strip_prefix(mods).unwrap_or(path).to_path_buf() };

    let result = (|| -> Result<(), io::Error> {
        // Capture the metadata files of bundle directories before moving
        // anything so a failure can restore them.
        let mut bundle_directories: Vec<PathBuf> = Vec::new();
        for output in outputs {
            if output
                .path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("bundle"))
            {
                if let Some(directory) = output.path.parent() {
                    if !bundle_directories
                        .iter()
                        .any(|value| paths_equal_ignore_case(value, directory))
                    {
                        bundle_directories.push(directory.to_path_buf());
                    }
                }
            }
        }
        for directory in &bundle_directories {
            let path =
                crate::merge_build::safe_path(mods, relative(&directory.join("metadata.store")))
                    .map_err(|error| io::Error::other(error.to_string()))?;
            let bytes = if path.is_file() {
                Some(fs::read(&path)?)
            } else {
                None
            };
            metadata.insert(path, bytes);
        }

        // Move every confirmed output aside. The C# verifies the mod-root
        // containment through the resolved path; `safe_path` performs the
        // same lexical normalization here.
        for output in outputs {
            let path = crate::merge_build::safe_path(mods, relative(&output.path))
                .map_err(|error| io::Error::other(error.to_string()))?;

            if !path
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with(&format!(
                    "{}/",
                    output.mod_root.to_string_lossy().to_ascii_lowercase()
                ))
            {
                return Err(io::Error::other(
                    "Merged output is outside its mod directory.",
                ));
            }

            if !path.is_file() {
                continue;
            }

            let temporary = path.with_extension(format!(
                "{}.{}.tmp",
                path.extension()
                    .map(|extension| extension.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                crate::blob_merge_transaction::new_guid().replace('-', "")
            ));
            fs::rename(&path, &temporary)?;
            moved.push(MovedFile {
                original: path,
                temporary,
            });
        }

        // Bundles that remain in a cleared directory need their metadata
        // store rebuilt through the caller's tool.
        for (path, _) in &metadata {
            let directory = path
                .parent()
                .ok_or_else(|| io::Error::other("metadata.store without a parent directory"))?;
            let remaining: Vec<PathBuf> = fs::read_dir(directory)?
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|entry| {
                    entry.is_file()
                        && entry
                            .extension()
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("bundle"))
                })
                .collect();
            for bundle in &remaining {
                crate::merge_build::safe_path(mods, relative(bundle))
                    .map_err(|error| io::Error::other(error.to_string()))?;
            }

            if !remaining.is_empty() {
                rebuilt.push(path.clone());
                if !rebuild_metadata(directory) {
                    return Err(io::Error::other("The bundle metadata rebuild failed."));
                }
            }
        }

        // Restore unclaimed disabled originals only when the active script is
        // genuinely absent, so both versions never run at once.
        for disabled in &disabled_originals {
            let disabled_path = Path::new(disabled);
            let original = disabled_path.with_extension("");
            if original.exists() || original.is_dir() {
                return Err(io::Error::other(format!(
                    "An active script already exists. The unclaimed disabled copy was kept: {0}",
                    disabled
                )));
            }

            fs::rename(disabled_path, &original)?;
            restored.push(RestoredFile {
                original,
                disabled: disabled_path.to_path_buf(),
            });
        }

        if game_running() {
            return Err(io::Error::other(
                "Close The Witcher 3 before applying or restoring a merge.",
            ));
        }

        Ok(())
    })();

    if let Err(error) = result {
        // Roll the completed steps back in reverse order.
        for file in restored.iter().rev() {
            let _ = fs::rename(&file.original, &file.disabled);
        }
        for file in moved.iter().rev() {
            let _ = fs::rename(&file.temporary, &file.original);
        }
        for path in &rebuilt {
            match metadata.get(path) {
                Some(Some(bytes)) => {
                    let _ = fs::write(path, bytes);
                }
                _ => {
                    let _ = fs::remove_file(path);
                }
            }
        }
        return Err(error);
    }

    committed = true;
    let _ = committed;

    for file in &moved {
        let _ = fs::remove_file(&file.temporary);
    }

    // Prune the emptied directories up to each output's mod root.
    for output in outputs {
        let mut directory = output.path.parent().map(|value| value.to_path_buf());
        while let Some(current) = directory {
            let current_text = current.to_string_lossy().to_ascii_lowercase();
            let root_text = output.mod_root.to_string_lossy().to_ascii_lowercase();
            if current_text != root_text && !current_text.starts_with(&format!("{root_text}/")) {
                break;
            }
            if !current.is_dir()
                || fs::read_dir(&current)
                    .is_ok_and(|entries| entries.filter_map(|entry| entry.ok()).count() > 0)
            {
                break;
            }
            if fs::remove_dir(&current).is_err() {
                break;
            }
            directory = current.parent().map(|value| value.to_path_buf());
        }
    }

    Ok(true)
}

fn paths_equal_ignore_case(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}
