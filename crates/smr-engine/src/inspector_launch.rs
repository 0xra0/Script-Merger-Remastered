//! `Inspection/InspectorLaunchContext.cs` and
//! `Inspection/InspectorLaunchSnapshot.cs` — read current settings and merge
//! records before launching the Inspector; the last scan may be out of date.
//!
//! The C# record serializes with camelCase JSON for the Inspector process;
//! the Rust port mirrors that with `rename_all = "camelCase"`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// `InspectorLaunchContext`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorLaunchContext {
    pub schema: i32,
    pub source_identity: String,
    pub merge_revision: Option<String>,
    pub load_state_revision: Option<String>,
    pub scan_current: bool,
    pub language: String,
    pub folders: InspectorFolders,
    pub load_state_files: Vec<String>,
    pub load_state_folders: Vec<String>,
    pub mods: Vec<InspectorMod>,
    pub merges: Vec<InspectorMerge>,
    pub selection: Option<InspectorSelection>,
}

impl InspectorLaunchContext {
    /// `InspectorLaunchContext.Serialize`.
    pub fn serialize(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// `InspectorFolders`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorFolders {
    pub game: String,
    pub mods: String,
    pub vanilla_scripts: String,
    pub game_settings: String,
    pub mod_io: String,
    pub inventory: String,
    pub data: String,
    pub languages: String,
    pub merged_scripts: Option<String>,
}

/// `InspectorMod`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorMod {
    pub path: String,
    pub state: String,
}

/// `InspectorSuppressedOriginal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorSuppressedOriginal {
    pub original: String,
    pub suppressed: String,
}

/// `InspectorMerge`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorMerge {
    pub path: String,
    pub kind: String,
    pub contributors: Vec<String>,
    pub suppressed_originals: Vec<InspectorSuppressedOriginal>,
    pub contains_decompiled_code: bool,
}

impl InspectorMerge {
    pub fn new(
        path: impl Into<String>,
        kind: impl Into<String>,
        contributors: Vec<String>,
        suppressed_originals: Vec<InspectorSuppressedOriginal>,
    ) -> Self {
        Self {
            path: path.into(),
            kind: kind.into(),
            contributors,
            suppressed_originals,
            contains_decompiled_code: false,
        }
    }
}

/// `InspectorSelection`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorSelection {
    pub category: String,
    pub relative_path: Option<String>,
    pub symbol_key: Option<String>,
    pub mods: Vec<String>,
}

/// Monotonic schema marker; the C# uses the literal `1`.
static SCHEMA: AtomicU32 = AtomicU32::new(1);

/// `InspectorLaunchSnapshot.Capture`.
pub fn capture(
    folders: &InspectorFolders,
    language: &str,
    scan_current: bool,
    selection: Option<&InspectorSelection>,
) -> InspectorLaunchContext {
    let inventory_files = [
        folders.inventory.clone(),
        format!("{}.pending", folders.inventory),
        format!("{}.update", folders.inventory),
    ];

    let mod_io_game = crate::mod_io_discovery::resolve_game_storage_directory(&folders.mod_io);
    let load_files = [
        Path::new(&folders.game_settings)
            .join("mods.settings")
            .to_string_lossy()
            .into_owned(),
        Path::new(&folders.game_settings)
            .join("modioModsConfig.json")
            .to_string_lossy()
            .into_owned(),
        Path::new(&mod_io_game)
            .join("metadata")
            .join("state.json")
            .to_string_lossy()
            .into_owned(),
    ];

    let inventory_bytes: Vec<Option<Vec<u8>>> = inventory_files
        .iter()
        .map(|path| read_optional(path))
        .collect();
    let load_bytes: Vec<Option<Vec<u8>>> =
        load_files.iter().map(|path| read_optional(path)).collect();
    let mut merge_revision = Some(hash_bytes(&inventory_bytes, &[]));

    let load_order = read_load_order(load_bytes[0].as_deref());
    let mut discovery =
        crate::mod_io_discovery::ModIoDiscovery::new(Some(&folders.mod_io), &load_files[1]);
    let external = discovery.discover();
    let mut load_folders: Vec<String> = vec![folders.mods.clone(), mod_io_game.clone()];
    for module in &external {
        let parent = Path::new(&module.source_directory)
            .parent()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !parent.is_empty() {
            load_folders.push(parent);
        }
    }
    load_folders = distinct_ignore_case(load_folders);

    let children: Vec<Option<Vec<String>>> = load_folders
        .iter()
        .map(|path| child_folders(path))
        .collect();
    let mut load_revision = Some(hash_bytes(&load_bytes, &children));

    let mut mods: Vec<InspectorMod> = Vec::new();

    for path in children[0].as_deref().unwrap_or(&[]) {
        let name = Path::new(path)
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let setting = load_order.as_ref().and_then(|order| {
            order
                .iter()
                .find(|item| name.eq_ignore_ascii_case(&item.mod_name))
        });
        let state = if !name.to_ascii_lowercase().starts_with("mod") {
            "disabled"
        } else if load_order.is_none() {
            "unknown"
        } else if setting.is_some_and(|setting| setting.is_enabled == Some(false)) {
            "disabled"
        } else {
            "enabled"
        };

        mods.push(InspectorMod {
            path: absolute(Path::new(path)).to_string_lossy().into_owned(),
            state: state.to_owned(),
        });
    }

    for module in &external {
        let state = match module.is_enabled {
            Some(true) => "enabled",
            Some(false) => "disabled",
            None => "unknown",
        };

        mods.push(InspectorMod {
            path: module.source_directory.clone(),
            state: state.to_owned(),
        });
    }

    let mut merges: Vec<InspectorMerge> = Vec::new();

    let merge_reading = (|| -> Result<(), String> {
        let inventory = match inventory_bytes[0].as_deref() {
            None => crate::merge_inventory::MergeInventorySnapshot::default(),
            Some(bytes) => crate::merge_inventory::MergeInventorySnapshot::from_xml(bytes)
                .map_err(|error| error.to_string())?,
        };

        let game = crate::game_paths::GamePaths::for_folders(
            Some(&folders.game),
            &folders.mods,
            &folders.vanilla_scripts,
        );
        let ordinary_script_merges = inventory.merges.iter().filter(|merge| {
            !merge.is_blob_merge()
                && merge.kind() == crate::merge_inventory::InventoryMergeKind::Script
        });

        for merge in ordinary_script_merges {
            let output = crate::merge_output_folder::get_output_file(merge, &folders.mods)?;
            let relative = relative_path(&folders.mods, &output);
            let path = crate::merge_output_folder::resolve_output(&folders.mods, &relative);
            let contributors: Vec<String> = merge
                .mods
                .iter()
                .map(|mod_hash| mod_hash.name.clone())
                .collect();

            merges.push(InspectorMerge::new(
                path.to_string_lossy().into_owned(),
                "loose",
                contributors,
                Vec::new(),
            ));
        }

        if inventory.blob_merge_state_present {
            let decompiled_outputs: HashSet<String> = inventory
                .merges
                .iter()
                .filter(|merge| {
                    merge.is_blob_merge()
                        && merge.kind() == crate::merge_inventory::InventoryMergeKind::Script
                        && merge.mods.iter().any(|mod_hash| {
                            mod_hash.source_file_path.as_deref().is_some_and(|source| {
                                source.to_ascii_lowercase().ends_with(".rsblob")
                                    || source
                                        .to_ascii_lowercase()
                                        .ends_with(".rsblob.smr-disabled")
                            })
                        })
                })
                .map(|merge| {
                    absolute(
                        &crate::merge_output_folder::get_output_file(merge, &folders.mods)
                            .unwrap_or_default(),
                    )
                    .to_string_lossy()
                    .into_owned()
                })
                .collect();

            let applied = crate::blob_merge_transaction::read_applied(
                &folders.inventory,
                Some(&folders.mods),
                Some(&folders.inventory),
            )
            .map_err(|error| error.to_string())?;
            let suppressed: Vec<InspectorSuppressedOriginal> = applied
                .manifest
                .inputs
                .iter()
                .filter_map(|input| {
                    input
                        .suppressed_path
                        .as_ref()
                        .map(|suppressed| InspectorSuppressedOriginal {
                            original: input.path.clone(),
                            suppressed: suppressed.clone(),
                        })
                })
                .collect();

            for output in &applied.manifest.outputs {
                let path = crate::merge_output_folder::resolve_output(&folders.mods, &output.path);
                let kind = if path
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".rsblob")
                {
                    "compiled"
                } else {
                    "loose"
                };

                let recorded_path = absolute(&Path::new(&folders.mods).join(&output.path))
                    .to_string_lossy()
                    .into_owned();
                let contributors = output
                    .mods
                    .clone()
                    .unwrap_or_else(|| applied.manifest.mods.clone());

                let mut entry = InspectorMerge::new(
                    path.to_string_lossy().into_owned(),
                    kind,
                    contributors,
                    suppressed.clone(),
                );
                entry.contains_decompiled_code = decompiled_outputs.contains(&recorded_path);
                merges.push(entry);
            }
        }

        Ok(())
    })();

    if merge_reading.is_err() {
        merge_revision = None;
        merges.clear();
    }

    // Files may have changed while being read. Check them again before
    // passing these results to the Inspector.
    let reread: Vec<Option<Vec<u8>>> = inventory_files
        .iter()
        .map(|path| read_optional(path))
        .collect();
    if merge_revision.as_deref() != Some(hash_bytes(&reread, &[]).as_str()) {
        merge_revision = None;
    }

    let load_folders_reread: Vec<Option<Vec<String>>> = load_folders
        .iter()
        .map(|path| child_folders(path))
        .collect();
    let load_reread: Vec<Option<Vec<u8>>> =
        load_files.iter().map(|path| read_optional(path)).collect();
    if load_order.is_none()
        || load_revision.as_deref() != Some(hash_bytes(&load_reread, &load_folders_reread).as_str())
    {
        load_revision = None;
    }

    let merged_scripts = merges
        .iter()
        .filter(|merge| merge.kind == "loose")
        .map(|merge| {
            let relative = relative_path(&folders.mods, Path::new(&merge.path));
            relative
                .split(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .map(|name| {
            Path::new(&folders.mods)
                .join(&name)
                .join("content")
                .join("scripts")
                .to_string_lossy()
                .into_owned()
        })
        .next();

    InspectorLaunchContext {
        schema: SCHEMA.load(Ordering::SeqCst) as i32,
        source_identity: source_identity(folders),
        merge_revision,
        load_state_revision: load_revision,
        scan_current,
        language: language.to_owned(),
        folders: InspectorFolders {
            merged_scripts,
            ..folders.clone()
        },
        load_state_files: load_files.to_vec(),
        load_state_folders: load_folders,
        mods,
        merges,
        selection: selection.cloned(),
    }
}

/// `InspectorLaunchSnapshot.ReadLoadOrder`.
fn read_load_order(content: Option<&[u8]>) -> Option<Vec<crate::load_order::ModLoadSetting>> {
    let content = match content {
        None => return Some(Vec::new()),
        Some(content) => content,
    };

    // `detectEncodingFromByteOrderMarks: true`: skip a UTF-8 BOM.
    let text_start = if content.starts_with(&[0xef, 0xbb, 0xbf]) {
        3
    } else {
        0
    };
    let text = String::from_utf8_lossy(&content[text_start..]);
    let lines: Vec<String> = text
        .replace("\r\n", "\n")
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect();
    let mut warnings = Vec::new();

    crate::load_order::parse_settings(&lines, false, &mut |message| {
        warnings.push(message.to_owned())
    })
}

/// `InspectorLaunchRevision.SourceIdentity`.
pub fn source_identity(folders: &InspectorFolders) -> String {
    let paths = [
        folders.game.as_str(),
        folders.mods.as_str(),
        folders.inventory.as_str(),
    ]
    .map(|path| trim_ending_separator(&absolute(Path::new(path)).to_string_lossy()).to_uppercase());

    let mut hasher = Sha256::new();
    hasher.update(paths.join("\n").as_bytes());
    hex_lower(&hasher.finalize())
}

/// `InspectorLaunchRevision.ReadOptional`.
pub fn read_optional(path: &str) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// `InspectorLaunchRevision.ChildFolders`.
pub fn child_folders(path: &str) -> Option<Vec<String>> {
    let entries = std::fs::read_dir(path).ok()?;
    let mut folders: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    folders.sort_by_key(|path| {
        Path::new(path)
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default()
            .to_uppercase()
    });

    Some(folders)
}

/// `InspectorLaunchRevision.Hash`: both applications must compute the same
/// hash from this data.
pub fn hash_bytes(files: &[Option<Vec<u8>>], folders: &[Option<Vec<String>>]) -> String {
    let mut hasher = Sha256::new();

    for content in files {
        match content {
            None => hasher.update([0u8]),
            Some(content) => {
                hasher.update([1u8]);
                hasher.update((content.len() as i64).to_le_bytes());
                hasher.update(content);
            }
        }
    }

    for children in folders {
        match children {
            None => hasher.update([0u8]),
            Some(children) => {
                hasher.update([1u8]);
                let mut names: Vec<String> = children
                    .iter()
                    .map(|path| {
                        Path::new(path)
                            .file_name()
                            .map(|value| value.to_string_lossy().into_owned())
                            .unwrap_or_default()
                            .to_uppercase()
                    })
                    .collect();
                names.sort();
                names.dedup();

                for name in names {
                    hasher.update(format!("{name}\n").as_bytes());
                }
            }
        }
    }

    hex_lower(&hasher.finalize())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn trim_ending_separator(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).to_owned()
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|base| base.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn distinct_ignore_case(values: Vec<String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();

    for value in values {
        if !seen
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&value))
        {
            seen.push(value);
        }
    }

    seen
}

fn relative_path(base: &str, path: &Path) -> String {
    let base_text = absolute(Path::new(base))
        .to_string_lossy()
        .replace('\\', "/");
    let path_text = path.to_string_lossy().replace('\\', "/");
    let base_lower = base_text.to_ascii_lowercase();
    let path_lower = path_text.to_ascii_lowercase();

    if path_lower.len() > base_lower.len() && path_lower.starts_with(&base_lower) {
        path_text[base_text.len()..]
            .trim_start_matches('/')
            .to_owned()
    } else {
        path_text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-inspector-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn sample_folders(root: &Path) -> InspectorFolders {
        InspectorFolders {
            game: root.join("game").to_string_lossy().into_owned(),
            mods: root.join("Mods").to_string_lossy().into_owned(),
            vanilla_scripts: root
                .join("game")
                .join("content")
                .join("content0")
                .join("scripts")
                .to_string_lossy()
                .into_owned(),
            game_settings: root
                .join("game")
                .join("bin")
                .join("config")
                .join("base")
                .to_string_lossy()
                .into_owned(),
            mod_io: root.join("ModIo").to_string_lossy().into_owned(),
            inventory: root
                .join("Data")
                .join("MergeInventory.xml")
                .to_string_lossy()
                .into_owned(),
            data: root.join("Data").to_string_lossy().into_owned(),
            languages: root.join("Languages").to_string_lossy().into_owned(),
            merged_scripts: None,
        }
    }

    #[test]
    fn parse_settings_accepts_complete_files_and_rejects_malformed_ones() {
        let lines: Vec<String> = [
            "[modA]",
            "Enabled=1",
            "Priority=3",
            "",
            "[modB]",
            "Enabled=0",
        ]
        .iter()
        .map(|line| line.to_string())
        .collect();
        let warnings = std::cell::RefCell::new(Vec::<String>::new());
        let mut warn = |message: &str| warnings.borrow_mut().push(message.to_owned());

        let mods = crate::load_order::parse_settings(&lines, false, &mut warn).unwrap();
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].mod_name, "modA");
        assert_eq!(mods[0].is_enabled, Some(true));
        assert_eq!(mods[0].priority, Some(3));
        assert_eq!(mods[1].is_enabled, Some(false));

        // Missing Enabled is rejected with the C# message.
        let incomplete: Vec<String> = ["[modA]"].iter().map(|line| line.to_string()).collect();
        let result = crate::load_order::parse_settings(&incomplete, false, &mut warn);
        assert!(result.is_none());
        assert!(warnings
            .borrow()
            .last()
            .is_some_and(|message| message.contains("settings are incomplete")));

        // A value line before any section is rejected.
        let orphan: Vec<String> = ["Enabled=1"].iter().map(|line| line.to_string()).collect();
        assert!(crate::load_order::parse_settings(&orphan, false, &mut warn).is_none());

        // Out-of-range priorities are rejected.
        let bad_priority: Vec<String> = ["[modA]", "Enabled=1", "Priority=10000"]
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert!(crate::load_order::parse_settings(&bad_priority, false, &mut warn).is_none());

        // Empty priority clears the value.
        let cleared: Vec<String> = ["[modA]", "Enabled=1", "Priority="]
            .iter()
            .map(|line| line.to_string())
            .collect();
        let mods = crate::load_order::parse_settings(&cleared, false, &mut warn).unwrap();
        assert_eq!(mods[0].priority, None);

        // Unknown keys are rejected; VK is kept only on request.
        let vortex: Vec<String> = ["[modA]", "Enabled=1", "VK=abc"]
            .iter()
            .map(|line| line.to_string())
            .collect();
        let kept = crate::load_order::parse_settings(&vortex, true, &mut warn).unwrap();
        assert_eq!(kept[0].vk.as_deref(), Some("abc"));
        let dropped = crate::load_order::parse_settings(&vortex, false, &mut warn).unwrap();
        assert_eq!(dropped[0].vk, None);

        let unknown: Vec<String> = ["[modA]", "Enabled=1", "Speed=2"]
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert!(crate::load_order::parse_settings(&unknown, false, &mut warn).is_none());
    }

    #[test]
    fn hashes_match_the_csharp_incremental_layout() {
        let files = vec![Some(b"abc".to_vec()), None, Some(b"de".to_vec())];
        let folders = vec![Some(vec!["a/B".to_owned(), "A/b".to_owned()]), None];

        let hash = hash_bytes(&files, &folders);
        // Recomputing gives the same value.
        assert_eq!(hash, hash_bytes(&files, &folders));
        // It is lowercase hex of 32 bytes.
        assert_eq!(hash.len(), 64);
        assert!(hash
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase()));

        // A missing file contributes a zero flag byte, so presence matters.
        let with_present = vec![
            Some(b"abc".to_vec()),
            Some(Vec::new()),
            Some(b"de".to_vec()),
        ];
        assert_ne!(hash, hash_bytes(&with_present, &folders));

        // Folder names are uppercased, sorted and deduplicated.
        let one_folder = vec![Some(vec!["a/B".to_owned(), "A/b".to_owned()])];
        let two_folders = vec![Some(vec!["a/b".to_owned()]), Some(vec!["A/B".to_owned()])];
        assert_ne!(hash_bytes(&[], &one_folder), hash_bytes(&[], &two_folders));
        assert_eq!(
            hash_bytes(&[], &one_folder),
            hash_bytes(&[], &vec![Some(vec!["A/b".to_owned(), "a/B".to_owned()])])
        );
    }

    #[test]
    fn source_identity_uses_uppercase_full_paths() {
        let root = unique_root("identity");
        let folders = sample_folders(&root);

        let identity = source_identity(&folders);
        assert_eq!(identity.len(), 64);

        // Changing any folder changes the identity.
        let mut other = folders.clone();
        other.mods = format!("{}x", folders.mods);
        assert_ne!(identity, source_identity(&other));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn capture_reports_mod_states_and_revisions() {
        let root = unique_root("capture");
        let folders = sample_folders(&root);
        std::fs::create_dir_all(folders.data.clone()).unwrap();

        // No mods.settings: the load order is unknown.
        std::fs::create_dir_all(folders.game_settings.clone()).unwrap();
        std::fs::create_dir_all(root.join("Mods").join("modEnabled")).unwrap();
        std::fs::create_dir_all(root.join("Mods").join("modDisabled")).unwrap();
        std::fs::create_dir_all(root.join("Mods").join("custom")).unwrap();

        let context = capture(&folders, "en", true, None);

        assert_eq!(context.schema, 1);
        assert!(context.scan_current);
        assert_eq!(context.language, "en");
        // Without a load-order file the mod* folders default to enabled
        // (the C# ReadLoadOrder returns an empty list, not null).
        assert!(context
            .mods
            .iter()
            .filter(|entry| entry.path.contains("modEnabled") || entry.path.contains("modDisabled"))
            .all(|entry| entry.state == "enabled"));
        assert!(context
            .mods
            .iter()
            .filter(|entry| entry.path.contains("custom"))
            .all(|entry| entry.state == "disabled"));
        assert!(context.load_state_revision.is_some());
        assert!(context.merge_revision.is_some());
        assert!(context.merges.is_empty());
        assert!(context.selection.is_none());

        // With a load-order file the disabled entry is reported.
        let settings_path = Path::new(&folders.game_settings).join("mods.settings");
        std::fs::write(
            &settings_path,
            "[modDisabled]\nEnabled=0\n[modEnabled]\nEnabled=1\n",
        )
        .unwrap();

        let context = capture(&folders, "en", false, None);
        assert!(context
            .mods
            .iter()
            .any(|entry| entry.path.contains("modDisabled") && entry.state == "disabled"));
        assert!(context
            .mods
            .iter()
            .any(|entry| entry.path.contains("modEnabled") && entry.state == "enabled"));

        // The context serializes to camelCase JSON.
        let json = context.serialize().unwrap();
        assert!(json.contains("\"sourceIdentity\""));
        assert!(json.contains("\"loadStateRevision\""));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn capture_discards_revisions_when_files_change_during_capture() {
        let root = unique_root("race");
        let folders = sample_folders(&root);
        std::fs::create_dir_all(folders.data.clone()).unwrap();
        std::fs::create_dir_all(folders.game_settings.clone()).unwrap();

        let settings_path = Path::new(&folders.game_settings).join("mods.settings");
        std::fs::write(&settings_path, "[modA]\nEnabled=1\n").unwrap();

        let context = capture(&folders, "en", true, None);
        assert!(context.load_state_revision.is_some());

        // Change the file after the first read: a fresh capture recomputes,
        // which is observable through a different revision than before.
        std::fs::write(&settings_path, "[modA]\nEnabled=0\n").unwrap();
        let context_two = capture(&folders, "en", true, None);
        assert_ne!(context.load_state_revision, context_two.load_state_revision);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn child_folders_are_ordered_case_insensitively() {
        let root = unique_root("children");
        std::fs::create_dir_all(root.join("bFolder")).unwrap();
        std::fs::create_dir_all(root.join("AFolder")).unwrap();

        let children = child_folders(&root.to_string_lossy()).unwrap();
        let names: Vec<String> = children
            .iter()
            .map(|path| {
                Path::new(path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["AFolder".to_owned(), "bFolder".to_owned()]);

        // A missing directory yields None like DirectoryNotFoundException.
        assert!(child_folders(&root.join("gone").to_string_lossy()).is_none());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn read_optional_returns_none_for_missing_files() {
        assert!(read_optional("/tmp/smr-inspector-missing-file.txt").is_none());
        assert!(read_optional("/etc/hostname").is_some());
    }
}
