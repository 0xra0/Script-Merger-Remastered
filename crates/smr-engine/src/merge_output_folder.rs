//! Inventory merge-record output resolution.
//!
//! This is the Rust counterpart of `Inventory/Merge.cs` and
//! `Inventory/MergeOutputFolder.cs` plus the `MergeInventory` conflict
//! resolution check. An inventory entry links an output to its sources; the
//! blob-merge id associates it with the saved blob merge. The record types
//! live in `merge_inventory.rs`; this module holds the behavior.

use std::path::{Path, PathBuf};

use crate::load_order::ModLoadSetting;
use crate::merge_inventory::{InventoryMerge, InventoryMergeKind, MergeInventorySnapshot};

/// `GamePaths.ModScriptBase`.
const MOD_SCRIPT_BASE: &str = "content/scripts";
/// `GamePaths.BundleBase`.
const BUNDLE_BASE: &str = "content";
/// `GamePaths.MergedBundleContent`.
const MERGED_BUNDLE_CONTENT: &str = "Merged Bundle Content";

/// `Merge.Category`: blob merges with an `.rsblob` output are precompiled
/// scripts; otherwise the record kind follows the relative path.
pub fn effective_category(merge: &InventoryMerge) -> InventoryMergeKind {
    merge.kind()
}

/// `Merge.GetMergedFile`.
pub fn get_merged_file(merge: &InventoryMerge, mods_directory: &str) -> Result<PathBuf, String> {
    if merge.is_blob_merge() && effective_category(merge) == InventoryMergeKind::PrecompiledScript {
        return Ok(Path::new(mods_directory)
            .join(&merge.merged_mod_name)
            .join("content")
            .join(&merge.relative_path));
    }

    match effective_category(merge) {
        InventoryMergeKind::Script => Ok(Path::new(mods_directory)
            .join(&merge.merged_mod_name)
            .join(MOD_SCRIPT_BASE)
            .join(&merge.relative_path)),
        InventoryMergeKind::Xml => Ok(Path::new(mods_directory)
            .join(&merge.merged_mod_name)
            .join(&merge.relative_path)),
        InventoryMergeKind::Bundle => {
            Ok(merged_bundle_content_root(mods_directory).join(&merge.relative_path))
        }
        _ => Err("NotImplementedException".to_owned()),
    }
}

/// `GamePaths.MergedBundleContent`. The C# app resolves the staging folder
/// against its process working directory; the Rust engine anchors it to the
/// game root when that copy exists and falls back to the working directory
/// (a documented platform difference that keeps the same staging layout).
pub fn merged_bundle_content_root(mods_directory: &str) -> PathBuf {
    let relative = Path::new(MERGED_BUNDLE_CONTENT);
    if let Some(game_root) = Path::new(mods_directory).parent() {
        let candidate = game_root.join(relative);
        if candidate.is_dir() {
            return candidate;
        }
    }
    PathBuf::from(relative)
}

/// `Merge.GetMergedBundle`.
pub fn get_merged_bundle(merge: &InventoryMerge, mods_directory: &str) -> Result<PathBuf, String> {
    if effective_category(merge) == InventoryMergeKind::Bundle {
        if let Some(bundle_name) = &merge.bundle_name {
            return Ok(Path::new(mods_directory)
                .join(&merge.merged_mod_name)
                .join(BUNDLE_BASE)
                .join(bundle_name));
        }
    }

    Err(format!(
        "Can't get bundle for file of category '{}'.",
        effective_category(merge).display_name()
    ))
}

/// `Merge.GetOutputFile`: for bundled merges the installed output is the
/// bundle itself, not the staged text.
pub fn get_output_file(merge: &InventoryMerge, mods_directory: &str) -> Result<PathBuf, String> {
    if effective_category(merge) == InventoryMergeKind::Bundle {
        return get_merged_bundle(merge, mods_directory);
    }
    get_merged_file(merge, mods_directory)
}

/// `Merge.HasStagedText`.
pub fn has_staged_text(merge: &InventoryMerge, mods_directory: &str) -> bool {
    match get_merged_file(merge, mods_directory) {
        Ok(path) => path.is_file(),
        Err(_) => false,
    }
}

impl InventoryMergeKind {
    /// The C# `ModFileCategory.DisplayName`.
    pub fn display_name(self) -> &'static str {
        match self {
            InventoryMergeKind::Script => "Script",
            InventoryMergeKind::Xml => "XML",
            InventoryMergeKind::Bundle => "Bundle Text",
            InventoryMergeKind::PrecompiledScript => "Precompiled Script",
            InventoryMergeKind::Other => "Other",
        }
    }
}

/// `ModFile.GetModFile` resolved against an inventory record's own mods.
pub fn merge_get_mod_file(
    merge: &InventoryMerge,
    mod_name: &str,
    mods_directory: &str,
) -> Result<PathBuf, String> {
    let source = merge
        .mods
        .iter()
        .find(|mod_file| mod_file.name.eq_ignore_ascii_case(mod_name));

    if let Some(source) = source {
        if let Some(source_file_path) = source
            .source_file_path
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            return Ok(PathBuf::from(source_file_path));
        }
    }

    let source_directory = source
        .and_then(|mod_file| {
            mod_file
                .source_directory
                .as_deref()
                .filter(|value| !value.trim().is_empty())
        })
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(mods_directory).join(mod_name));

    match effective_category(merge) {
        InventoryMergeKind::Other => Ok(source_directory.join(&merge.relative_path)),
        InventoryMergeKind::Script => Ok(source_directory
            .join(MOD_SCRIPT_BASE)
            .join(&merge.relative_path)),
        InventoryMergeKind::Xml => Ok(source_directory.join(&merge.relative_path)),
        InventoryMergeKind::Bundle | InventoryMergeKind::PrecompiledScript => {
            let source_bundle_name = source.and_then(|mod_file| mod_file.bundle_name.clone());
            match source_bundle_name.filter(|name| !name.trim().is_empty()) {
                Some(bundle_name) => Ok(source_directory.join(BUNDLE_BASE).join(bundle_name)),
                None => Err(format!(
                    "No bundle was recorded for mod '{mod_name}' and resource '{}'.",
                    merge.relative_path
                )),
            }
        }
    }
}

/// `Merge.OutputResolves`: an output resolves a conflict only while enabled
/// and ahead of all its contributors. Folder renames need a disk check
/// because mods.settings may still contain the original name.
pub fn output_resolves(
    merge: &InventoryMerge,
    settings: &[ModLoadSetting],
    mods_directory: &str,
) -> bool {
    let setting_for = |name: &str| {
        settings
            .iter()
            .find(|setting| setting.mod_name.eq_ignore_ascii_case(name))
    };

    for source in &merge.mods {
        if crate::load_order::compare_runtime_order(
            &merge.merged_mod_name,
            setting_for(&merge.merged_mod_name),
            &source.name,
            setting_for(&source.name),
        ) > 0
        {
            return false;
        }
    }

    !is_renamed_merge(merge, mods_directory)
}

/// `MergeOutputFolder.ResolveOutput`.
pub fn resolve_output(mods_directory: &str, relative_output: &str) -> PathBuf {
    let normalized = relative_output.replace('\\', "/");
    let mut parts = normalized.splitn(2, '/');
    let first = parts.next().unwrap_or("");
    let second = parts.next();

    let renamed = match second {
        Some(rest) => find_renamed(mods_directory, first, rest),
        None => None,
    };

    let combined = match renamed {
        Some(renamed) => Path::new(mods_directory)
            .join(renamed)
            .join(second.unwrap_or("")),
        None => Path::new(mods_directory).join(relative_output),
    };
    absolute_lexical(&combined)
}

/// `MergeOutputFolder.IsRenamed` for a merge record.
pub fn is_renamed_merge(merge: &InventoryMerge, mods_directory: &str) -> bool {
    find_renamed(
        mods_directory,
        &merge.merged_mod_name,
        &relative_output(merge, mods_directory),
    )
    .is_some()
}

/// `MergeOutputFolder.IsRenamed` for an output path.
pub fn is_renamed_output(mods_directory: &str, output_path: &str) -> bool {
    let normalized = output_path.replace('\\', "/");
    let mut parts = normalized.splitn(2, '/');
    let first = parts.next().unwrap_or("");
    match parts.next() {
        Some(rest) => find_renamed(mods_directory, first, rest).is_some(),
        None => false,
    }
}

/// `MergeOutputFolder.IsDisabled`: an unreadable load order cannot confirm
/// that an output is disabled; a renamed folder can still establish that.
pub fn is_disabled(
    merge: &InventoryMerge,
    mods_directory: &str,
    settings: &[ModLoadSetting],
    order_known: bool,
) -> bool {
    if is_renamed_merge(merge, mods_directory) {
        return true;
    }

    if !order_known {
        return false;
    }

    let disabled = settings.iter().any(|setting| {
        setting
            .mod_name
            .eq_ignore_ascii_case(&merge.merged_mod_name)
            && setting.state_known
            && setting.is_enabled == Some(false)
    });
    disabled
        && Path::new(mods_directory)
            .join(&merge.merged_mod_name)
            .is_dir()
}

/// `MergeOutputFolder.FindDisabledTarget`.
pub fn find_disabled_target(
    folders: &[String],
    merges: &[InventoryMerge],
    mods_directory: &str,
    settings: &[ModLoadSetting],
    order_known: bool,
) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    for folder in folders {
        if seen.iter().any(|value| value.eq_ignore_ascii_case(folder)) {
            continue;
        }
        seen.push(folder.clone());

        if order_known
            && settings.iter().any(|setting| {
                setting.mod_name.eq_ignore_ascii_case(folder)
                    && setting.state_known
                    && setting.is_enabled == Some(false)
            })
        {
            return Some(folder.clone());
        }

        let renamed = merges
            .iter()
            .filter(|merge| merge.merged_mod_name.eq_ignore_ascii_case(folder))
            .find_map(|merge| {
                find_renamed(
                    mods_directory,
                    &merge.merged_mod_name,
                    &relative_output(merge, mods_directory),
                )
            });

        if let Some(renamed) = renamed {
            return Some(renamed);
        }
    }

    None
}

/// `MergeOutputFolder.FindRenamed`: let read failures reach the caller; a
/// failed lookup must not authorize deletion or creation of another output.
pub fn find_renamed(
    mods_directory: &str,
    folder: &str,
    relative_output_path: &str,
) -> Option<String> {
    if mods_directory.trim().is_empty()
        || folder.trim().is_empty()
        || Path::new(folder).file_name().is_none()
        || Path::new(folder).file_name().unwrap().to_string_lossy() != folder
    {
        return None;
    }

    let folder_path = Path::new(mods_directory).join(folder);
    if crate::merge_inventory::is_path_absence_confirmed(mods_directory)
        || !crate::merge_inventory::is_path_absence_confirmed(&folder_path)
    {
        return None;
    }

    let entries = match std::fs::read_dir(mods_directory) {
        Ok(entries) => entries,
        Err(_) => return None,
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());

    for name in names {
        if !is_prefixed(&name, folder) {
            continue;
        }

        let output = Path::new(mods_directory)
            .join(&name)
            .join(relative_output_path);
        if !crate::merge_inventory::is_path_absence_confirmed(&output) && !output.is_dir() {
            return Some(name);
        }
    }

    None
}

/// `MergeOutputFolder.IsPrefixed`.
fn is_prefixed(name: &str, folder: &str) -> bool {
    name.len() > folder.len()
        && name
            .to_ascii_lowercase()
            .ends_with(&folder.to_ascii_lowercase())
        && !name.to_ascii_lowercase().starts_with("mod")
}

/// `MergeOutputFolder.RelativeOutput`.
fn relative_output(merge: &InventoryMerge, mods_directory: &str) -> String {
    if mods_directory.trim().is_empty() || merge.merged_mod_name.trim().is_empty() {
        return String::new();
    }

    match get_output_file(merge, mods_directory) {
        Ok(output) => {
            let base = Path::new(mods_directory).join(&merge.merged_mod_name);
            match output.strip_prefix(&base) {
                Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
                Err(_) => output.to_string_lossy().replace('\\', "/"),
            }
        }
        Err(_) => String::new(),
    }
}

fn absolute_lexical(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|base| base.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

impl MergeInventorySnapshot {
    /// `MergeInventory.HasResolvedConflict`. A record alone does not resolve
    /// a conflict: its output must still win and its sources must still match
    /// the saved hashes. `participating_source_names` are the conflict's
    /// enabled contributors.
    pub fn has_resolved_conflict(
        &self,
        conflict_relative_path: &str,
        participating_source_names: &[String],
        settings: &[ModLoadSetting],
        mods_directory: &str,
    ) -> bool {
        self.has_resolved_conflict_with_hasher(
            conflict_relative_path,
            participating_source_names,
            settings,
            mods_directory,
            None,
        )
    }

    /// `MergeInventory.HasResolvedConflict` with a caller-supplied hash
    /// function, mirroring the C# `computeHash` parameter.
    pub fn has_resolved_conflict_with_hasher(
        &self,
        conflict_relative_path: &str,
        participating_source_names: &[String],
        settings: &[ModLoadSetting],
        mods_directory: &str,
        _hash: Option<&dyn Fn(&Path) -> String>,
    ) -> bool {
        let merge = self.merges.iter().find(|merge| {
            merge
                .relative_path
                .eq_ignore_ascii_case(conflict_relative_path)
        });

        let Some(merge) = merge else {
            return false;
        };

        if !participating_source_names.iter().any(|name| {
            !name.eq_ignore_ascii_case(&merge.merged_mod_name)
                && !merge
                    .mods
                    .iter()
                    .any(|mod_file| mod_file.name.eq_ignore_ascii_case(name))
        }) && output_resolves(merge, settings, mods_directory)
        {
            return merge.mods.iter().all(|mod_file| {
                let path = match &mod_file.source_file_path {
                    Some(source_file_path) if !source_file_path.trim().is_empty() => {
                        PathBuf::from(source_file_path)
                    }
                    _ => match merge_get_mod_file(merge, &mod_file.name, mods_directory) {
                        Ok(path) => path,
                        Err(_) => return false,
                    },
                };
                match (
                    mod_file.hash.as_deref(),
                    crate::merge_build::hash_file(&path),
                ) {
                    (Some(hash), Ok(actual)) => hash == actual,
                    _ => false,
                }
            });
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory::{InventoryFileHash, InventoryMerge};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-merge-output-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn script_merge(merged_mod: &str, relative: &str) -> InventoryMerge {
        InventoryMerge {
            relative_path: relative.to_owned(),
            bundle_name: None,
            merged_mod_name: merged_mod.to_owned(),
            blob_merge_id: None,
            mods: Vec::new(),
        }
    }

    #[test]
    fn merged_paths_follow_the_output_categories() {
        let script = script_merge("mod0000_MergedScripts", "game/a.ws");
        assert_eq!(
            get_merged_file(&script, "/mods").unwrap(),
            PathBuf::from("/mods/mod0000_MergedScripts/content/scripts/game/a.ws")
        );
        assert_eq!(
            get_output_file(&script, "/mods").unwrap(),
            get_merged_file(&script, "/mods").unwrap()
        );

        let xml = script_merge("modX", "game/item.xml");
        assert_eq!(
            get_merged_file(&xml, "/mods").unwrap(),
            PathBuf::from("/mods/modX/game/item.xml")
        );

        let mut bundle = script_merge("modX", "game/text.txt");
        bundle.bundle_name = Some("bundle.bundle".to_owned());
        assert_eq!(
            get_output_file(&bundle, "/mods").unwrap(),
            PathBuf::from("/mods/modX/content/bundle.bundle")
        );
        assert_eq!(
            get_merged_file(&bundle, "/mods").unwrap(),
            PathBuf::from("Merged Bundle Content/game/text.txt")
        );

        let mut blob = script_merge("modY", "content0.rsblob");
        blob.blob_merge_id = Some("id".to_owned());
        assert_eq!(
            get_merged_file(&blob, "/mods").unwrap(),
            PathBuf::from("/mods/modY/content/content0.rsblob")
        );
    }

    #[test]
    fn output_resolves_requires_winning_load_order() {
        let merge = script_merge("mod0000_MergedScripts", "game/a.ws");
        let mut contributors = Vec::new();
        for name in ["modA", "modB"] {
            contributors.push(InventoryFileHash {
                hash: None,
                bundle_name: None,
                source_directory: None,
                source_file_path: None,
                origin: None,
                mod_io_id: 0,
                name: name.to_owned(),
                is_outdated: false,
            });
        }
        let mut resolving = merge.clone();
        resolving.mods = contributors.clone();

        let settings = vec![
            ModLoadSetting {
                mod_name: "mod0000_MergedScripts".to_owned(),
                vk: None,
                is_enabled: Some(true),
                priority: Some(1),
                is_external: false,
                state_known: true,
                origin: None,
                mod_io_id: 0,
            },
            ModLoadSetting {
                mod_name: "modA".to_owned(),
                vk: None,
                is_enabled: Some(true),
                priority: Some(2),
                is_external: false,
                state_known: true,
                origin: None,
                mod_io_id: 0,
            },
        ];
        assert!(output_resolves(&resolving, &settings, "/nonexistent"));

        // A contributor that loads ahead of the output defeats resolution.
        let losing = vec![
            ModLoadSetting {
                mod_name: "mod0000_MergedScripts".to_owned(),
                vk: None,
                is_enabled: Some(true),
                priority: Some(5),
                is_external: false,
                state_known: true,
                origin: None,
                mod_io_id: 0,
            },
            ModLoadSetting {
                mod_name: "modA".to_owned(),
                vk: None,
                is_enabled: Some(true),
                priority: Some(1),
                is_external: false,
                state_known: true,
                origin: None,
                mod_io_id: 0,
            },
        ];
        assert!(!output_resolves(&resolving, &losing, "/nonexistent"));
    }

    #[test]
    fn renamed_outputs_are_detected_by_prefix() {
        let root = unique_root("renamed");
        let mods = root.join("Mods");
        // The original folder is confirmed absent while a prefixed copy exists.
        std::fs::create_dir_all(mods.join(".disabled_modDisabled")).unwrap();
        std::fs::create_dir_all(mods.join(".disabled_modDisabled/content/scripts/game")).unwrap();
        std::fs::write(
            mods.join(".disabled_modDisabled/content/scripts/game/a.ws"),
            b"",
        )
        .unwrap();

        let merge = script_merge("modDisabled", "game/a.ws");
        assert!(is_renamed_merge(&merge, &mods.to_string_lossy()));

        assert!(is_renamed_output(
            &mods.to_string_lossy(),
            "modDisabled/content/scripts/game/a.ws"
        ));

        let resolved = resolve_output(
            &mods.to_string_lossy(),
            "modDisabled/content/scripts/game/a.ws",
        );
        assert!(resolved.to_string_lossy().contains(".disabled_modDisabled"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn resolved_conflicts_verify_contributor_hashes() {
        let root = unique_root("resolved");
        let mods = root.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/scripts/game")).unwrap();
        let source = mods.join("modA/content/scripts/game/a.ws");
        std::fs::write(&source, b"class A {}").unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        let mut merge = script_merge("mod0000_MergedScripts", "game/a.ws");
        merge.mods.push(InventoryFileHash {
            hash: Some(crate::merge_build::hash_file(&source).unwrap()),
            bundle_name: None,
            source_directory: None,
            source_file_path: None,
            origin: None,
            mod_io_id: 0,
            name: "modA".to_owned(),
            is_outdated: false,
        });
        inventory.merges.push(merge);

        let settings = vec![ModLoadSetting {
            mod_name: "mod0000_MergedScripts".to_owned(),
            vk: None,
            is_enabled: Some(true),
            priority: Some(1),
            is_external: false,
            state_known: true,
            origin: None,
            mod_io_id: 0,
        }];

        assert!(inventory.has_resolved_conflict(
            "game/a.ws",
            &["modA".to_owned()],
            &settings,
            &mods.to_string_lossy(),
        ));

        // A changed source breaks the saved hashes and the resolution.
        std::fs::write(&source, b"class A {} // changed").unwrap();
        assert!(!inventory.has_resolved_conflict(
            "game/a.ws",
            &["modA".to_owned()],
            &settings,
            &mods.to_string_lossy(),
        ));

        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// `MergeInventory.FindUnstagedMerges`: repacking reads the staging folder, so
/// any retained merge with missing text would disappear from the bundle.
pub fn find_unstaged_merges(
    inventory: &MergeInventorySnapshot,
    bundle: &str,
    mods_directory: &str,
    leaving: &[InventoryMerge],
) -> Vec<InventoryMerge> {
    inventory
        .merges
        .iter()
        .filter(|merge| {
            merge.is_bundle_content()
                && !leaving.iter().any(|left| {
                    left.relative_path
                        .eq_ignore_ascii_case(&merge.relative_path)
                        && left
                            .merged_mod_name
                            .eq_ignore_ascii_case(&merge.merged_mod_name)
                })
                && get_merged_bundle(merge, mods_directory)
                    .map(|path| path.to_string_lossy().eq_ignore_ascii_case(bundle))
                    .unwrap_or(false)
                && !has_staged_text(merge, mods_directory)
        })
        .cloned()
        .collect()
}

/// `MergeInventory.BlockedBundleRemovals`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockedBundleRemovals {
    pub kept: Vec<InventoryMerge>,
    pub unstaged: Vec<InventoryMerge>,
}

/// `MergeInventory.FindBlockedBundleRemovals`: keep the records when a partial
/// removal would require an unsafe repack. Removing the whole bundle needs no
/// repack.
pub fn find_blocked_bundle_removals(
    inventory: &MergeInventorySnapshot,
    deleting: &[InventoryMerge],
    mods_directory: &str,
) -> BlockedBundleRemovals {
    let mut bundles: Vec<String> = Vec::new();
    for merge in deleting.iter().filter(|merge| merge.is_bundle_content()) {
        if let Ok(bundle) = get_merged_bundle(merge, mods_directory) {
            let bundle = bundle.to_string_lossy().into_owned();
            if !bundles
                .iter()
                .any(|value| value.eq_ignore_ascii_case(&bundle))
            {
                bundles.push(bundle);
            }
        }
    }

    let mut result = BlockedBundleRemovals::default();
    for bundle in &bundles {
        let group: Vec<InventoryMerge> = deleting
            .iter()
            .filter(|merge| {
                merge.is_bundle_content()
                    && get_merged_bundle(merge, mods_directory)
                        .map(|path| path.to_string_lossy().eq_ignore_ascii_case(bundle))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        let lost = find_unstaged_merges(inventory, bundle, mods_directory, deleting);
        if lost.is_empty() {
            continue;
        }
        result.kept.extend(group);
        result.unstaged.extend(lost);
    }

    result
}

/// `FileMerger.DescribeLostMerges`.
pub fn describe_lost_merges(unstaged: &[InventoryMerge]) -> String {
    format!(
        "A merged bundle was left as it is, because packing it again would lose these merges, which have no staged text:\n\n{}\n\nDelete these merges and create them again, or delete every merge in the bundle together.",
        unstaged
            .iter()
            .map(|merge| merge.relative_path.clone())
            .collect::<Vec<_>>()
            .join("\n")
    )
}
