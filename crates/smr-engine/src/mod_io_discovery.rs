//! Mod.io installation discovery and priority management.
//!
//! This is the Rust counterpart of `FileIndex/ModIoDiscovery.cs`. Mod.io
//! keeps installed package paths in `metadata/state.json` and enabled state
//! and priority in `modioModsConfig.json`. `set_priority` is the only
//! operation that writes to those files.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use serde::de::{MapAccess, Visitor};
use serde::Serialize;
use serde_json::Value;

/// `ModIoDiscovery.OriginName`.
pub const ORIGIN_NAME: &str = "Mod.io";

const WITCHER_GAME_ID: &str = "8254";

const TEMPORARY_SUFFIX: &str = ".script-merger-remastered-new";

/// One Mod.io payload folder inside an installed package.
///
/// A single package can contain several mod and DLC folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModIoInstalledMod {
    pub mod_id: i64,
    pub folder_name: String,
    pub title: Option<String>,
    pub source_directory: String,
    pub package_root_directory: String,
    pub dlc_directories: Vec<String>,
    pub is_enabled: Option<bool>,
    pub priority: Option<i32>,
}

impl ModIoInstalledMod {
    /// `ModIoInstalledMod.DisplayName`.
    pub fn display_name(&self) -> String {
        format!("{} [Mod.io #{}]", self.folder_name, self.mod_id)
    }
}

/// Errors raised by `set_priority`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModIoPriorityError {
    /// C# throws `FileNotFoundException`.
    ConfigurationMissing,
    /// C# throws `InvalidDataException` with a catalog message.
    InvalidConfiguration(String),
    /// The configuration could not be read or written.
    Io(String),
}

impl std::fmt::Display for ModIoPriorityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConfigurationMissing => {
                write!(formatter, "The Mod.io configuration file was not found.")
            }
            Self::InvalidConfiguration(message) => write!(formatter, "{message}"),
            Self::Io(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for ModIoPriorityError {}

struct InstalledRecord {
    path_on_disk: String,
    title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PriorityEntry {
    mod_id: i64,
    priority: i32,
    source_order: usize,
}

/// Discovers installed Mod.io mods and rewrites their priorities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModIoDiscovery {
    game_storage_directory: String,
    config_path: String,
}

impl ModIoDiscovery {
    /// `new ModIoDiscovery(storageRoot, configPath)`.
    ///
    /// A `None` storage root falls back to the Mod.io folder next to the
    /// public profile (`PUBLIC` environment variable). The C# also derives
    /// the fallback from the common-documents parent, which has no portable
    /// equivalent outside Windows; when `PUBLIC` is unset the root is empty
    /// and discovery returns no packages.
    pub fn new(storage_root: Option<&str>, config_path: &str) -> Self {
        let resolved_root = match storage_root {
            Some(root) if !root.trim().is_empty() => root.to_owned(),
            _ => {
                let public_profile = std::env::var("PUBLIC").unwrap_or_default();
                resolve_default_storage_root(Some(&public_profile))
            }
        };

        Self {
            game_storage_directory: resolve_game_storage_directory(&resolved_root),
            config_path: config_path.to_owned(),
        }
    }

    pub fn game_storage_directory(&self) -> &str {
        &self.game_storage_directory
    }

    pub fn config_path(&self) -> &str {
        &self.config_path
    }

    /// `Discover`: installed packages with their configuration state.
    ///
    /// Read failures return an empty list so scans continue without Mod.io
    /// sources, matching the C# exception filters.
    pub fn discover(&self) -> Vec<ModIoInstalledMod> {
        let configuration = self.read_configuration().unwrap_or_default();
        let installed = self.read_installed_records().unwrap_or_default();

        let mut result = Vec::new();

        // `installed.Values.OrderBy(ModId)`.
        let mut records: Vec<(i64, &InstalledRecord)> =
            installed.iter().map(|(id, record)| (*id, record)).collect();
        records.sort_by_key(|(id, _)| *id);

        for (mod_id, record) in records {
            let payload_parent = Path::new(&record.path_on_disk).join("mods");

            if !payload_parent.is_dir() {
                continue;
            }

            let dlc_parent = Path::new(&record.path_on_disk).join("dlc");
            let mut dlc_directories: Vec<String> = Vec::new();

            if dlc_parent.is_dir() {
                let mut directories = collect_directories(&dlc_parent);
                directories.sort_by(|left, right| {
                    left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase())
                });
                dlc_directories = directories
                    .into_iter()
                    .map(|path| full_path_text(Path::new(&path)))
                    .collect();
            }

            let settings = configuration.get(&mod_id).copied();

            let mut payload_directories = collect_directories(&payload_parent);
            payload_directories
                .sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));

            for payload_directory in payload_directories {
                if !Path::new(&payload_directory).join("content").is_dir() {
                    continue;
                }

                result.push(ModIoInstalledMod {
                    mod_id,
                    folder_name: Path::new(&payload_directory)
                        .file_name()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    title: record.title.clone(),
                    source_directory: full_path_text(Path::new(&payload_directory)),
                    package_root_directory: full_path_text(Path::new(&record.path_on_disk)),
                    dlc_directories: dlc_directories.clone(),
                    is_enabled: settings.and_then(|value| value.0),
                    priority: settings.and_then(|value| value.1),
                });
            }
        }

        result
    }

    /// `SetPriority`: moves one mod to the requested priority slot.
    ///
    /// Moving one mod renumbers the surrounding entries, so malformed
    /// configuration is refused rather than rewritten.
    pub fn set_priority(
        &self,
        mod_id: i64,
        requested_priority: i32,
    ) -> Result<bool, ModIoPriorityError> {
        if !Path::new(&self.config_path).is_file() {
            return Err(ModIoPriorityError::ConfigurationMissing);
        }

        let text = std::fs::read_to_string(&self.config_path)
            .map_err(|error| ModIoPriorityError::Io(error.to_string()))?;
        let entries = parse_object_entries(&text).map_err(|error| {
            // C# surfaces a non-object root as InvalidDataException and lets
            // malformed JSON propagate as a JSON error; both become typed
            // configuration errors here.
            ModIoPriorityError::InvalidConfiguration(error.to_string())
        })?;

        let priority_entries = read_priority_entries(&entries)?;
        if priority_entries.iter().all(|entry| entry.mod_id != mod_id) {
            return Err(ModIoPriorityError::InvalidConfiguration(format!(
                "Mod.io mod {mod_id} is not present in the configuration file."
            )));
        }

        let mut ordered = priority_entries.clone();
        ordered.sort_by_key(|entry| (entry.priority, entry.source_order));
        let position = ordered
            .iter()
            .position(|entry| entry.mod_id == mod_id)
            .expect("selected mod is present");
        let selected = ordered.remove(position);

        let target_index = requested_priority.clamp(0, ordered.len() as i32) as usize;
        ordered.insert(target_index, selected);

        let mut updated_priorities: BTreeMap<i64, i32> = BTreeMap::new();
        for (index, entry) in ordered.iter().enumerate() {
            updated_priorities.insert(entry.mod_id, index as i32);
        }

        let changed = priority_entries
            .iter()
            .any(|entry| updated_priorities[&entry.mod_id] != entry.priority);

        if !changed {
            return Ok(false);
        }

        self.write_priorities(&entries, &updated_priorities)?;

        Ok(true)
    }

    /// `WritePriorities`: keeps unknown JSON fields and repeated properties
    /// so the game can still use them. The temporary file is flushed to disk
    /// before the atomic rename.
    fn write_priorities(
        &self,
        entries: &[(String, Value)],
        priorities: &BTreeMap<i64, i32>,
    ) -> Result<(), ModIoPriorityError> {
        let temporary_path = format!("{}{}", self.config_path, TEMPORARY_SUFFIX);
        let write = || -> Result<(), ModIoPriorityError> {
            let mut updated: Vec<(String, Value)> = Vec::with_capacity(entries.len());

            for (name, value) in entries {
                let mod_id = name
                    .eq_ignore_ascii_case("mod")
                    .then(|| try_get_i64(value, "modID"))
                    .flatten()
                    .filter(|mod_id| priorities.contains_key(mod_id));

                if let Some(mod_id) = mod_id {
                    let Some(object) = value.as_object() else {
                        updated.push((name.clone(), value.clone()));
                        continue;
                    };

                    let mut rewritten: Vec<(String, Value)> = Vec::with_capacity(object.len());

                    for (mod_name, mod_value) in object {
                        if mod_name.eq_ignore_ascii_case("priority") {
                            rewritten.push((
                                mod_name.clone(),
                                Value::Number(serde_json::Number::from(priorities[&mod_id])),
                            ));
                        } else {
                            rewritten.push((mod_name.clone(), mod_value.clone()));
                        }
                    }

                    updated.push((
                        name.clone(),
                        Value::Object(entries_to_map(rewritten.iter().cloned())),
                    ));
                } else {
                    updated.push((name.clone(), value.clone()));
                }
            }

            let mut buffer: Vec<u8> = Vec::new();
            let mut serializer = serde_json::Serializer::pretty(&mut buffer);
            ObjectEntriesRef(&updated)
                .serialize(&mut serializer)
                .map_err(|error| ModIoPriorityError::Io(error.to_string()))?;
            buffer.push(b'\n');

            let mut output = std::fs::File::create(&temporary_path)
                .map_err(|error| ModIoPriorityError::Io(error.to_string()))?;
            output
                .write_all(&buffer)
                .and_then(|_| output.flush())
                .and_then(|_| output.sync_all())
                .map_err(|error| ModIoPriorityError::Io(error.to_string()))?;

            std::fs::rename(&temporary_path, &self.config_path)
                .map_err(|error| ModIoPriorityError::Io(error.to_string()))
        };

        match write() {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&temporary_path);
                Err(error)
            }
        }
    }

    fn read_installed_records(&self) -> Result<BTreeMap<i64, InstalledRecord>, std::io::Error> {
        let mut records = BTreeMap::new();

        if self.game_storage_directory.trim().is_empty() {
            return Ok(records);
        }

        let state_path = Path::new(&self.game_storage_directory)
            .join("metadata")
            .join("state.json");

        if !state_path.is_file() {
            return Ok(records);
        }

        let text = std::fs::read_to_string(&state_path)?;
        let document: Value = serde_json::from_str(&text)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;

        let Some(mods) = document.get("Mods").and_then(Value::as_array) else {
            return Ok(records);
        };

        for mod_entry in mods {
            let Some(mod_id) = try_get_i64(mod_entry, "ID") else {
                continue;
            };

            let Some(path) = try_get_string(mod_entry, "PathOnDisk") else {
                continue;
            };

            if path.trim().is_empty() {
                continue;
            }

            let title = mod_entry
                .get("Profile")
                .filter(|profile| profile.is_object())
                .and_then(|profile| try_get_string(profile, "name"));

            records.insert(
                mod_id,
                InstalledRecord {
                    path_on_disk: path,
                    title,
                },
            );
        }

        Ok(records)
    }

    fn read_configuration(
        &self,
    ) -> Result<BTreeMap<i64, (Option<bool>, Option<i32>)>, std::io::Error> {
        let mut result = BTreeMap::new();

        if !Path::new(&self.config_path).is_file() {
            return Ok(result);
        }

        // A malformed configuration is ignored for scanning; only priority
        // edits need the stricter read.
        let Ok(text) = std::fs::read_to_string(&self.config_path) else {
            return Ok(result);
        };
        let Ok(entries) = parse_object_entries(&text) else {
            return Ok(result);
        };

        // The file can contain repeated mod properties. Enumerate them so
        // none are lost; the last entry for a mod wins, as in the C# map
        // assignment.
        for (name, value) in &entries {
            if !name.eq_ignore_ascii_case("mod") || !value.is_object() {
                continue;
            }

            let Some(mod_id) = try_get_i64(value, "modID") else {
                continue;
            };

            let is_enabled = value.get("isEnabled").and_then(Value::as_bool);
            let priority = value
                .get("priority")
                .and_then(Value::as_i64)
                .and_then(|parsed| i32::try_from(parsed).ok());

            result.insert(mod_id, (is_enabled, priority));
        }

        Ok(result)
    }
}

/// Serialize a JSON object whose entries are given explicitly, so repeated
/// property names survive a read/write round trip.
struct ObjectEntriesRef<'a>(&'a [(String, Value)]);

impl Serialize for ObjectEntriesRef<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in self.0 {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

fn entries_to_map(
    entries: impl Iterator<Item = (String, Value)>,
) -> serde_json::Map<String, Value> {
    entries.collect()
}

/// Parse a JSON object into its property list, preserving document order and
/// repeated property names.
fn parse_object_entries(text: &str) -> Result<Vec<(String, Value)>, serde_json::Error> {
    struct EntriesVisitor;

    impl<'de> Visitor<'de> for EntriesVisitor {
        type Value = Vec<(String, Value)>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut entries = Vec::new();

            while let Some((name, value)) = access.next_entry::<String, Value>()? {
                entries.push((name, value));
            }

            Ok(entries)
        }
    }

    let mut deserializer = serde_json::Deserializer::from_str(text);
    let entries = serde::Deserializer::deserialize_any(&mut deserializer, EntriesVisitor)?;
    deserializer.end()?;
    Ok(entries)
}

/// `ResolveDefaultStorageRoot`.
pub fn resolve_default_storage_root(public_profile: Option<&str>) -> String {
    match public_profile {
        Some(profile) if !profile.trim().is_empty() => Path::new(profile)
            .join("mod.io")
            .to_string_lossy()
            .into_owned(),
        _ => String::new(),
    }
}

/// `ResolveGameStorageDirectory`.
///
/// Accepts either the Mod.io root or the game-specific folder so a saved
/// path is not nested twice.
pub fn resolve_game_storage_directory(storage_root: &str) -> String {
    if storage_root.trim().is_empty() {
        return String::new();
    }

    let full_root = full_path_text(Path::new(storage_root));
    let last = Path::new(&full_root)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();

    if last.eq_ignore_ascii_case(WITCHER_GAME_ID) {
        full_root
    } else {
        Path::new(&full_root)
            .join(WITCHER_GAME_ID)
            .to_string_lossy()
            .into_owned()
    }
}

fn collect_directories(parent: &Path) -> Vec<String> {
    let mut directories = Vec::new();

    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                directories.push(entry.path().to_string_lossy().into_owned());
            }
        }
    }

    directories
}

fn full_path_text(path: &Path) -> String {
    std::fs::canonicalize(path)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn try_get_string(element: &Value, property_name: &str) -> Option<String> {
    element
        .get(property_name)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn try_get_i64(element: &Value, property_name: &str) -> Option<i64> {
    element.get(property_name).and_then(Value::as_i64)
}

/// `ReadPriorityEntries`: the stricter read used before a write.
fn read_priority_entries(
    entries: &[(String, Value)],
) -> Result<Vec<PriorityEntry>, ModIoPriorityError> {
    let mut result = Vec::new();
    let mut mod_ids: Vec<i64> = Vec::new();
    let mut source_order = 0usize;

    for (name, value) in entries {
        if !name.eq_ignore_ascii_case("mod") {
            continue;
        }

        let Some(mod_id) = try_get_i64(value, "modID") else {
            return Err(ModIoPriorityError::InvalidConfiguration(
                "Each Mod.io entry must contain integer modID and priority values.".to_owned(),
            ));
        };
        let Some(priority) = value
            .get("priority")
            .and_then(Value::as_i64)
            .and_then(|parsed| i32::try_from(parsed).ok())
        else {
            return Err(ModIoPriorityError::InvalidConfiguration(
                "Each Mod.io entry must contain integer modID and priority values.".to_owned(),
            ));
        };

        if mod_ids.contains(&mod_id) {
            return Err(ModIoPriorityError::InvalidConfiguration(format!(
                "The Mod.io configuration contains duplicate entries for mod {mod_id}."
            )));
        }

        mod_ids.push(mod_id);
        result.push(PriorityEntry {
            mod_id,
            priority,
            source_order,
        });
        source_order += 1;
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Fixture {
        root: PathBuf,
        config_path: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let root = std::env::temp_dir().join(format!("smr-modio-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let storage = root.join("storage");
            let game_storage = storage.join("8254");
            std::fs::create_dir_all(game_storage.join("metadata")).unwrap();
            let config_path = root.join("modioModsConfig.json");
            Self { root, config_path }
        }

        fn discovery(&self) -> ModIoDiscovery {
            ModIoDiscovery::new(
                self.root.join("storage").to_str(),
                self.config_path.to_str().unwrap(),
            )
        }

        fn package(&self, name: &str) -> PathBuf {
            let package = self.root.join(name);
            std::fs::create_dir_all(&package).unwrap();
            package
        }

        fn write_state(&self, packages: &[(&str, i64, Option<&str>)]) {
            let mut mods = String::from("[");
            for (index, (path, id, title)) in packages.iter().enumerate() {
                if index > 0 {
                    mods.push(',');
                }
                let package_path = self.package(path);
                let title_text = title
                    .map(|value| format!(r#","Profile":{{"name":"{value}"}}"#))
                    .unwrap_or_default();
                mods.push_str(&format!(
                    r#"{{"ID":{id},"PathOnDisk":"{}"{title_text}}}"#,
                    package_path.to_string_lossy().replace('\\', "\\\\")
                ));
            }
            mods.push(']');

            let state = format!(r#"{{"Mods":{mods}}}"#);
            std::fs::write(self.root.join("storage/8254/metadata/state.json"), state).unwrap();
        }

        fn write_config(&self, text: &str) {
            std::fs::write(&self.config_path, text).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn storage_roots_nest_the_game_id_once() {
        assert_eq!(resolve_game_storage_directory(""), "");
        assert_eq!(
            resolve_default_storage_root(Some(r"C:\Users\Public\Documents")).replace('\\', "/"),
            r"C:/Users/Public/Documents/mod.io"
        );
        assert_eq!(resolve_default_storage_root(Some(" ")), "");
    }

    #[test]
    fn discover_orders_packages_and_requires_content_folders() {
        let fixture = Fixture::new();
        fixture.write_state(&[("pkg-a", 42, Some("Title A")), ("pkg-b", 7, None)]);

        // pkg-a: two payload folders (beta2 sorts before alpha? No: alpha
        // first), one without content. pkg-b: payload without content.
        std::fs::create_dir_all(fixture.root.join("pkg-a/mods/alpha/content")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-a/mods/beta2/content")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-a/mods/empty")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-b/mods/one/content")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-b/mods/none")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-a/dlc/dlc2")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-a/dlc/dlc1")).unwrap();

        fixture.write_config(
            r#"{"mod":{"modID":42,"isEnabled":true,"priority":3},"unrelated":{"keep":1}}"#,
        );

        let discovered = fixture.discovery().discover();

        assert_eq!(discovered.len(), 3);
        // Ordered by mod id, not by package name.
        assert_eq!(discovered[0].mod_id, 7);
        assert_eq!(discovered[1].mod_id, 42);
        assert_eq!(discovered[1].title.as_deref(), Some("Title A"));
        assert_eq!(discovered[1].folder_name, "alpha");
        assert_eq!(discovered[1].is_enabled, Some(true));
        assert_eq!(discovered[1].priority, Some(3));
        assert_eq!(discovered[0].is_enabled, None);
        assert_eq!(discovered[0].priority, None);
        assert!(discovered[1]
            .dlc_directories
            .iter()
            .any(|path| path.replace('\\', "/").ends_with("dlc/dlc1")));
        assert_eq!(discovered[1].display_name(), "alpha [Mod.io #42]");
    }

    #[test]
    fn repeated_mod_configuration_entries_are_all_read() {
        let fixture = Fixture::new();
        fixture.write_state(&[("pkg-a", 42, None)]);
        std::fs::create_dir_all(fixture.root.join("pkg-a/mods/m1/content")).unwrap();
        std::fs::create_dir_all(fixture.root.join("pkg-a/mods/m2/content")).unwrap();
        fixture.write_config(
            r#"{"mod":{"modID":42,"isEnabled":false},"mod":{"modID":42,"isEnabled":true,"priority":1}}"#,
        );

        let discovered = fixture.discovery().discover();
        // The last entry for a mod wins, as in the C# map assignment.
        assert_eq!(discovered[0].is_enabled, Some(true));
        assert_eq!(discovered[0].priority, Some(1));
    }

    #[test]
    fn unreadable_state_returns_no_packages() {
        let fixture = Fixture::new();
        std::fs::write(
            fixture.root.join("storage/8254/metadata/state.json"),
            "not json",
        )
        .unwrap();
        assert!(fixture.discovery().discover().is_empty());

        let missing = ModIoDiscovery::new(
            fixture.root.join("missing").to_str(),
            fixture.config_path.to_str().unwrap(),
        );
        assert!(missing.discover().is_empty());
    }

    #[test]
    fn set_priority_moves_one_mod_and_renumbers_the_rest() {
        let fixture = Fixture::new();
        fixture.write_config(
            r#"{"mod":{"modID":1,"priority":0},"mod":{"modID":2,"priority":1},"mod":{"modID":3,"priority":2},"extra":true}"#,
        );
        let discovery = fixture.discovery();

        assert!(discovery.set_priority(3, 0).unwrap());

        let text = std::fs::read_to_string(&fixture.config_path).unwrap();
        assert!(text.contains("\"priority\": 2")); // mod 1 moved to the end
        assert!(text.contains("\"priority\": 0")); // mod 3 moved to the front
        assert!(text.contains("\"extra\": true"));
        assert!(text.ends_with('\n'));

        // Renumbering the same layout again reports no change.
        assert!(!discovery.set_priority(3, 0).unwrap());
    }

    #[test]
    fn set_priority_rejects_malformed_configuration() {
        let fixture = Fixture::new();
        let discovery = fixture.discovery();

        assert_eq!(
            discovery.set_priority(1, 0),
            Err(ModIoPriorityError::ConfigurationMissing)
        );

        fixture.write_config(r#"{"mod":{"modID":1}}"#);
        assert!(matches!(
            discovery.set_priority(1, 0),
            Err(ModIoPriorityError::InvalidConfiguration(_))
        ));

        fixture.write_config(r#"{"mod":{"modID":1,"priority":0},"mod":{"modID":1,"priority":1}}"#);
        assert!(matches!(
            discovery.set_priority(1, 0),
            Err(ModIoPriorityError::InvalidConfiguration(message))
                if message.contains("duplicate entries for mod 1")
        ));

        fixture.write_config(r#"{"mod":{"modID":2,"priority":0}}"#);
        assert!(matches!(
            discovery.set_priority(1, 0),
            Err(ModIoPriorityError::InvalidConfiguration(message))
                if message.contains("mod 1 is not present")
        ));
    }

    fn priority_of_entry(document: &[(String, serde_json::Value)], mod_id: i64) -> Option<i64> {
        document
            .iter()
            .filter(|(name, _)| name == "mod")
            .find_map(|(_, value)| {
                (value.get("modID").and_then(serde_json::Value::as_i64) == Some(mod_id))
                    .then(|| value.get("priority").and_then(serde_json::Value::as_i64))
                    .flatten()
            })
    }

    #[test]
    fn set_priority_clamps_the_requested_slot() {
        let fixture = Fixture::new();
        fixture.write_config(r#"{"mod":{"modID":1,"priority":0},"mod":{"modID":2,"priority":1}}"#);

        // Requesting slot 99 clamps to the last slot; the document order of
        // the properties never changes, only the priorities.
        assert!(fixture.discovery().set_priority(1, 99).unwrap());
        let document =
            super::parse_object_entries(&std::fs::read_to_string(&fixture.config_path).unwrap())
                .unwrap();
        let priority_of = |mod_id: i64| {
            document
                .iter()
                .find(|(name, _)| name == "mod")
                .and_then(|(_, value)| value.get("modID"))
                .zip(document.iter().find(|(name, _)| name == "mod"))
                .and_then(|(id, entry)| {
                    (id.as_i64() == Some(mod_id))
                        .then(|| entry.1.get("priority").and_then(serde_json::Value::as_i64))
                        .flatten()
                })
                .unwrap()
        };
        assert_eq!(
            (
                priority_of_entry(&document, 1),
                priority_of_entry(&document, 2)
            ),
            (Some(1), Some(0))
        );
    }
}
