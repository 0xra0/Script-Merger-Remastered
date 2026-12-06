//! Blob merge storage locations and journal detection.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeStore.cs`. Blob
//! state lives in `MergeInventory.xml`; recovery journals sit beside it and
//! working files and caches live under the application's `Data` directory.

use std::path::{Path, PathBuf};

use crate::game_paths::INVENTORY_FILE;

/// Errors from the opaque state readers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMergeStateError {
    InvalidXml(String),
}

impl std::fmt::Display for BlobMergeStateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidXml(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for BlobMergeStateError {}

/// Blob merge storage rooted at one inventory path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeStore {
    inventory_path: String,
}

impl BlobMergeStore {
    /// The journal filenames use this exact path, so the caller's spelling
    /// is kept.
    pub fn new(inventory_path: impl Into<String>) -> Self {
        Self {
            inventory_path: inventory_path.into(),
        }
    }

    pub fn inventory_path(&self) -> &str {
        &self.inventory_path
    }

    /// `HasUpdateJournal`.
    pub fn has_update_journal(&self) -> bool {
        Path::new(&format!("{}.update", self.inventory_path)).is_file()
    }

    /// `HasPendingJournal`.
    pub fn has_pending_journal(&self) -> bool {
        Path::new(&format!("{}.pending", self.inventory_path)).is_file()
    }

    /// `HasInterruptedUpdate`.
    pub fn has_interrupted_update(&self) -> bool {
        self.has_pending_journal() || self.has_update_journal()
    }

    /// `ApplicationStorage`.
    pub fn application_storage() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|executable| executable.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Data")
            .join("Blob Merges")
    }

    /// `ForApplication`: the inventory follows the working directory; Data
    /// follows the executable's directory.
    pub fn for_application() -> Self {
        Self::new(INVENTORY_FILE)
    }

    /// `NewMergeWorkDirectory`.
    pub fn new_merge_work_directory() -> PathBuf {
        Self::application_storage().join("work").join(uuid_slug())
    }

    /// `NewRemovalWorkDirectory`.
    pub fn new_removal_work_directory(&self) -> PathBuf {
        Path::new(&self.inventory_path)
            .parent()
            .unwrap_or(Path::new("."))
            .join("work")
            .join(uuid_slug())
    }
}

/// A GUID-shaped slug without dashes, matching `Guid.NewGuid().ToString("N")`
/// in shape (32 lowercase hex digits).
fn uuid_slug() -> String {
    let bytes = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    let pid = std::process::id() as u128;
    // A simple xorshift-style mix keeps concurrent callers apart without a
    // dedicated UUID dependency; only uniqueness within a machine matters.
    let mut state = bytes ^ (pid << 64) ^ (bytes.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut slug = String::with_capacity(32);
    for _ in 0..4 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        slug.push_str(&format!("{:08x}", (state & 0xFFFF_FFFF) as u32));
    }
    slug
}

/// Reads the text of the element at `path`, relative to the root element of
/// `element_text` (the root itself is `path[0]`'s parent).
fn child_text(element_text: &[u8], path: &[&str]) -> Option<String> {
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_reader(element_text);
    reader.config_mut().trim_text(false);
    let mut depth_path: Vec<String> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                depth_path.push(name);
            }
            Ok(Event::Empty(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                if depth_path.len() == path.len()
                    && path.len() >= 1
                    && depth_path
                        .get(1..)
                        .is_some_and(|tail| tail == &path[..path.len() - 1])
                    && name.eq_ignore_ascii_case(path[path.len() - 1])
                {
                    // Empty elements carry no text.
                    return Some(String::new());
                }
            }
            Ok(Event::Text(text)) => {
                if depth_path.len() == path.len() + 1
                    && depth_path.get(1..).is_some_and(|tail| tail == path)
                {
                    return Some(
                        text.xml_content(quick_xml::XmlVersion::Explicit1_0)
                            .ok()
                            .map(|value| value.into_owned())
                            .unwrap_or_default(),
                    );
                }
            }
            Ok(Event::End(_)) => {
                depth_path.pop();
            }
            Ok(Event::Eof) => return None,
            Err(error) => return None,
            _ => {}
        }
    }
}

fn element_texts(element_text: &[u8], container: &str, child: &str) -> Vec<String> {
    use quick_xml::events::Event;

    let mut texts = Vec::new();
    let mut reader = quick_xml::Reader::from_reader(element_text);
    reader.config_mut().trim_text(false);
    let mut inside_container = false;
    let mut inside_child = false;
    let mut current = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                if !inside_container && name.eq_ignore_ascii_case(container) {
                    inside_container = true;
                } else if inside_container && name.eq_ignore_ascii_case(child) {
                    inside_child = true;
                    current.clear();
                }
            }
            Ok(Event::Text(text)) => {
                if inside_child {
                    if let Ok(value) = text.xml_content(quick_xml::XmlVersion::Explicit1_0) {
                        current.push_str(&value);
                    }
                }
            }
            Ok(Event::End(end)) => {
                let name = String::from_utf8_lossy(end.name().as_ref()).into_owned();
                if inside_child && name.eq_ignore_ascii_case(child) {
                    texts.push(current.clone());
                    inside_child = false;
                } else if inside_container && name.eq_ignore_ascii_case(container) {
                    break;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }

    texts
}

/// `RestoredOutputPaths`: outputs that belonged to ordinary merges before the
/// blob merge took them over and must be restored on removal.
pub fn restored_output_paths(state: Option<&[u8]>) -> Result<Vec<String>, BlobMergeStateError> {
    let Some(state) = state else {
        return Ok(Vec::new());
    };

    if !contains_element(state, "RestoredOutputs") {
        return Ok(Vec::new());
    }

    Ok(element_texts(state, "RestoredOutputs", "Path")
        .into_iter()
        .map(|path| path.replace('\\', "/"))
        .collect())
}

fn contains_element(state: &[u8], name: &str) -> bool {
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_reader(state);
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) | Ok(Event::Empty(start)) => {
                if String::from_utf8_lossy(start.name().as_ref()).eq_ignore_ascii_case(name) {
                    return true;
                }
            }
            Ok(Event::Eof) => return false,
            Err(_) => return false,
            _ => {}
        }
    }
}

/// `ManifestId`.
pub fn manifest_id(state: &[u8]) -> Option<String> {
    child_text(state, &["Manifest", "Id"])
}

/// `PreviousInventory`.
pub fn previous_inventory(state: &[u8]) -> Option<String> {
    child_text(state, &["Inventory", "Previous"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journals_are_detected_beside_the_inventory() {
        let base = std::env::temp_dir().join(format!("smr-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let inventory = base.join("MergeInventory.xml");
        std::fs::write(&inventory, b"<Merge />").unwrap();

        let store = BlobMergeStore::new(inventory.to_string_lossy().into_owned());
        assert!(!store.has_interrupted_update());

        std::fs::write(base.join("MergeInventory.xml.pending"), b"").unwrap();
        assert!(store.has_pending_journal());
        assert!(store.has_interrupted_update());

        std::fs::remove_file(base.join("MergeInventory.xml.pending")).unwrap();
        std::fs::write(base.join("MergeInventory.xml.update"), b"").unwrap();
        assert!(store.has_update_journal());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn work_directories_are_unique_and_nested() {
        let first = BlobMergeStore::new_merge_work_directory();
        let second = BlobMergeStore::new_merge_work_directory();
        assert_ne!(first, second);
        assert!(first.to_string_lossy().contains("work"));

        let store = BlobMergeStore::new("/game/MergeInventory.xml");
        let removal = store.new_removal_work_directory();
        assert!(removal.starts_with("/game"));
    }

    #[test]
    fn opaque_state_readers_extract_the_preserved_subtree() {
        let state = br#"<BlobMergeState><RestoredOutputs><Entry><Path>content\scripts\a.ws</Path></Entry><Entry><Path>content/scripts/b.ws</Path></Entry></RestoredOutputs><Manifest><Id>merge-1</Id></Manifest><Inventory><Previous>prev.xml</Previous></Inventory></BlobMergeState>"#;

        let restored = restored_output_paths(Some(state)).unwrap();
        assert_eq!(
            restored,
            vec![
                "content/scripts/a.ws".to_owned(),
                "content/scripts/b.ws".to_owned()
            ]
        );
        assert_eq!(manifest_id(state).as_deref(), Some("merge-1"));
        assert_eq!(previous_inventory(state).as_deref(), Some("prev.xml"));
        assert!(restored_output_paths(None).unwrap().is_empty());
    }
}
