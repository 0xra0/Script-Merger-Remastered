//! `LoadOrder/CustomLoadOrder.cs` — the settings-backed load order:
//! conflict resolution queries, top-priority selection, Mod.io integration
//! and the `mods.settings` persistence.
//!
//! The C# class owns a `FileSystemWatcher`, timers and host dialogs; the
//! Rust port exposes the pure operations over a `Vec<ModLoadSetting>` and a
//! save function (documented difference).

use crate::load_order::{compare_runtime_order, ModLoadSetting};
use std::path::Path;

pub const TOP_PRIORITY: i32 = 0;
pub const BOTTOM_PRIORITY: i32 = 9999;
/// `CustomLoadOrder.LoadOrderFileName`.
pub const LOAD_ORDER_FILE_NAME: &str = "mods.settings";

/// `CustomLoadOrder.HasKnownState`.
pub fn has_known_state(setting: &ModLoadSetting) -> bool {
    setting.state_known && setting.is_enabled.is_some()
}

/// `CustomLoadOrder.GetConflictSettings`.
pub fn get_conflict_settings<'a>(
    all_settings: &'a [ModLoadSetting],
    names: &[String],
) -> Vec<&'a ModLoadSetting> {
    all_settings
        .iter()
        .filter(|setting| {
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&setting.mod_name))
        })
        .collect()
}

/// `CustomLoadOrder.ModIoWinner`: the single active external mod with the
/// lowest priority, or `None` when the winner is ambiguous.
pub fn mod_io_winner(active: &[&ModLoadSetting]) -> Option<String> {
    if active.len() == 1 {
        return Some(active[0].mod_name.clone());
    }

    if active.iter().any(|setting| setting.priority.is_none()) {
        return None;
    }

    let priority = active.iter().filter_map(|setting| setting.priority).min()?;
    let candidates: Vec<&ModLoadSetting> = active
        .iter()
        .copied()
        .filter(|setting| setting.priority == Some(priority))
        .collect();

    if candidates.len() == 1 {
        Some(candidates[0].mod_name.clone())
    } else {
        None
    }
}

fn distinct_nonblank(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for name in names.filter(|name| !name.trim().is_empty()) {
        if !result
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&name))
        {
            result.push(name);
        }
    }

    result
}

/// `CustomLoadOrder.HasResolvedConflictForSettings`.
pub fn has_resolved_conflict_for_settings(
    all_settings: &[ModLoadSetting],
    mod_names: impl Iterator<Item = String>,
    mod_io_dominates_conventional: bool,
) -> bool {
    let names = distinct_nonblank(mod_names);
    let load_settings = get_conflict_settings(all_settings, &names);

    if load_settings.is_empty() {
        return false;
    }

    let has_external = load_settings.iter().any(|setting| setting.is_external);
    let has_conventional = names.iter().any(|name| {
        !load_settings
            .iter()
            .any(|setting| setting.is_external && setting.mod_name.eq_ignore_ascii_case(name))
    });

    if has_external {
        if has_conventional && !mod_io_dominates_conventional {
            return false;
        }

        if load_settings
            .iter()
            .any(|setting| setting.is_external && !has_known_state(setting))
        {
            return false;
        }

        let active: Vec<&ModLoadSetting> = load_settings
            .iter()
            .copied()
            .filter(|setting| setting.is_external && setting.is_enabled == Some(true))
            .collect();

        if !active.is_empty() {
            return mod_io_winner(&active).is_some();
        }
    }

    if load_settings.iter().any(|setting| {
        has_known_state(setting) && setting.is_enabled == Some(true) && setting.priority.is_some()
    }) {
        return true;
    }

    load_settings
        .iter()
        .filter(|setting| has_known_state(setting) && setting.is_enabled == Some(false))
        .count()
        >= names.len() - 1
}

/// `CustomLoadOrder.GetTopPriorityEnabledModForSettings`.
pub fn get_top_priority_enabled_mod_for_settings(
    all_settings: &[ModLoadSetting],
    conflict_mods: impl Iterator<Item = String>,
    mod_io_dominates_conventional: bool,
) -> Option<String> {
    let names = distinct_nonblank(conflict_mods);
    let conflict_settings = get_conflict_settings(all_settings, &names);
    let has_external = conflict_settings.iter().any(|setting| setting.is_external);
    let has_conventional = names.iter().any(|name| {
        !conflict_settings
            .iter()
            .any(|setting| setting.is_external && setting.mod_name.eq_ignore_ascii_case(name))
    });

    if has_external {
        if has_conventional && !mod_io_dominates_conventional
            || conflict_settings
                .iter()
                .any(|setting| setting.is_external && !has_known_state(setting))
        {
            return None;
        }

        let active: Vec<&ModLoadSetting> = conflict_settings
            .iter()
            .copied()
            .filter(|setting| setting.is_external && setting.is_enabled == Some(true))
            .collect();

        if !active.is_empty() {
            return mod_io_winner(&active);
        }
    }

    let known: Vec<&&ModLoadSetting> = conflict_settings
        .iter()
        .filter(|setting| has_known_state(setting))
        .collect();
    let enabled: Vec<&&ModLoadSetting> = known
        .iter()
        .copied()
        .filter(|setting| setting.is_enabled == Some(true))
        .collect();

    if enabled.is_empty()
        && conflict_settings
            .iter()
            .any(|setting| !has_known_state(setting))
    {
        return None;
    }

    let mut candidates: Vec<String> = enabled
        .iter()
        .map(|setting| setting.mod_name.clone())
        .collect();
    for name in &names {
        if !conflict_settings
            .iter()
            .any(|setting| setting.mod_name.eq_ignore_ascii_case(name))
            && !candidates
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            candidates.push(name.clone());
        }
    }

    candidates.sort_by(|left, right| {
        let left_setting = conflict_settings
            .iter()
            .find(|setting| setting.mod_name.eq_ignore_ascii_case(left));
        let right_setting = conflict_settings
            .iter()
            .find(|setting| setting.mod_name.eq_ignore_ascii_case(right));
        let comparison =
            compare_runtime_order(left, left_setting.copied(), right, right_setting.copied());

        comparison.cmp(&0)
    });

    candidates.into_iter().next()
}

/// `CustomLoadOrder.UsesVerifiedModIoBundlePrecedence`.
pub fn uses_verified_mod_io_bundle_precedence(
    is_bundle_content: bool,
    relative_path: &str,
) -> bool {
    // Windows-style relative paths keep their file name after backslashes.
    let name = relative_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(relative_path);

    is_bundle_content && !name.eq_ignore_ascii_case("precompiled.rsblob")
}

/// `CustomLoadOrder.AppendExternalSettings`: conventional settings keep
/// their order; external Mod.io settings are appended.
pub fn append_external_settings(
    mods: &[ModLoadSetting],
    external: impl Iterator<Item = crate::mod_io_discovery::ModIoInstalledMod>,
) -> Vec<ModLoadSetting> {
    let mut conventional: Vec<ModLoadSetting> = mods
        .iter()
        .filter(|setting| !setting.is_external)
        .cloned()
        .collect();

    for module in external {
        conventional.push(ModLoadSetting {
            mod_name: module.display_name(),
            vk: None,
            is_enabled: module.is_enabled,
            priority: module.priority,
            is_external: true,
            state_known: module.is_enabled.is_some(),
            mod_io_id: module.mod_id,
            origin: Some(crate::mod_io_discovery::ORIGIN_NAME.to_owned()),
        });
    }

    conventional
}

/// `CustomLoadOrder.ParseFileToMods`: `Err` carries the first warning.
pub fn parse_file_to_mods(
    file_path: &Path,
    keep_vortex_key: bool,
) -> Result<Vec<ModLoadSetting>, String> {
    let text = std::fs::read_to_string(file_path).map_err(|error| error.to_string())?;
    let lines: Vec<String> = text.lines().map(|line| line.to_owned()).collect();
    let mut warnings: Vec<String> = Vec::new();

    match crate::load_order::parse_settings(&lines, keep_vortex_key, &mut |message| {
        warnings.push(message.to_owned())
    }) {
        Some(mods) => Ok(mods),
        None => Err(warnings.last().cloned().unwrap_or_default()),
    }
}

/// `CustomLoadOrder.Save`: the `mods.settings` text format with a temp file
/// plus backup replacement.
pub fn save(mods: &[ModLoadSetting], load_order_directory: &str) -> Result<(), String> {
    let mut builder = String::new();
    let writable: Vec<&ModLoadSetting> =
        mods.iter().filter(|setting| !setting.is_external).collect();

    for (index, setting) in writable.iter().enumerate() {
        builder.push('[');
        builder.push_str(&setting.mod_name);
        builder.push_str("]\nEnabled=");
        builder.push_str(if setting.is_enabled == Some(true) {
            "1"
        } else {
            "0"
        });
        builder.push('\n');

        if let Some(priority) = setting.priority {
            builder.push_str(&format!("Priority={priority}\n"));
        }

        if let Some(vk) = setting.vk.as_deref().filter(|vk| !vk.is_empty()) {
            builder.push_str(&format!("VK={vk}\n"));
        }

        if index + 1 != writable.len() {
            builder.push('\n');
        }
    }

    let directory = Path::new(load_order_directory);
    if !directory.is_dir() {
        return Err(crate::ui_text::t(
            "CustomLoadOrder",
            "Game settings folder is unavailable. Select it in Menu > Options.",
        ));
    }

    let file_path = directory.join(LOAD_ORDER_FILE_NAME);
    let temp_path = directory.join(format!("{LOAD_ORDER_FILE_NAME}.tmp"));
    let backup_path = directory.join(format!("{LOAD_ORDER_FILE_NAME}.bak"));

    let result = (|| -> Result<(), String> {
        std::fs::write(&temp_path, builder.as_bytes()).map_err(|error| error.to_string())?;

        if file_path.is_file() {
            // `File.Replace` has no std equivalent: copy over the target and
            // drop the backup (documented platform difference).
            std::fs::copy(&temp_path, &file_path).map_err(|error| error.to_string())?;
        } else {
            std::fs::rename(&temp_path, &file_path).map_err(|error| error.to_string())?;
        }

        Ok(())
    })();

    let _ = std::fs::remove_file(&temp_path);
    let _ = std::fs::remove_file(&backup_path);

    result
}

/// `CustomLoadOrder.AddMergedModIfMissing` over a settings list; the caller
/// saves afterwards.
pub fn add_merged_mod_if_missing(mods: &mut Vec<ModLoadSetting>, merged_mod_name: &str) {
    if !mods
        .iter()
        .any(|setting| setting.mod_name.eq_ignore_ascii_case(merged_mod_name))
    {
        increment_leading_contiguous_priorities(
            mods,
            &ModLoadSetting {
                mod_name: merged_mod_name.to_owned(),
                vk: None,
                is_enabled: Some(true),
                priority: Some(TOP_PRIORITY),
                is_external: false,
                state_known: true,
                mod_io_id: 0,
                origin: None,
            },
        );
        mods.push(ModLoadSetting {
            mod_name: merged_mod_name.to_owned(),
            vk: None,
            is_enabled: Some(true),
            priority: Some(TOP_PRIORITY),
            is_external: false,
            state_known: true,
            mod_io_id: 0,
            origin: None,
        });
    }
}

/// `CustomLoadOrder.AddMod` over a settings list.
pub fn add_mod(mods: &mut Vec<ModLoadSetting>, setting: ModLoadSetting) {
    increment_leading_contiguous_priorities(mods, &setting);
    mods.push(setting);
}

/// `CustomLoadOrder.RemoveMod` over a settings list.
pub fn remove_mod(mods: &mut Vec<ModLoadSetting>, mod_name: &str) -> bool {
    let Some(position) = mods
        .iter()
        .position(|setting| setting.mod_name.eq_ignore_ascii_case(mod_name))
    else {
        return false;
    };

    if mods[position].is_external {
        return false;
    }

    mods.remove(position);
    true
}

/// `CustomLoadOrder.ToggleModByName` over a settings list.
pub fn toggle_mod_by_name(mods: &mut Vec<ModLoadSetting>, mod_name: &str) -> bool {
    let Some(setting) = mods
        .iter_mut()
        .find(|setting| setting.mod_name.eq_ignore_ascii_case(mod_name))
    else {
        return false;
    };

    if setting.is_external {
        return false;
    }

    setting.is_enabled = Some(!(setting.is_enabled == Some(true)));
    setting.state_known = true;

    true
}

/// `CustomLoadOrder.ContainsMod`.
pub fn contains_mod(mods: &[ModLoadSetting], mod_name: &str) -> bool {
    mods.iter()
        .any(|setting| setting.mod_name.eq_ignore_ascii_case(mod_name))
}

/// `CustomLoadOrder.GetModLoadSettingByName`.
pub fn get_mod_load_setting_by_name<'a>(
    mods: &'a [ModLoadSetting],
    mod_name: &str,
) -> Option<&'a ModLoadSetting> {
    mods.iter()
        .find(|setting| setting.mod_name.eq_ignore_ascii_case(mod_name))
}

/// `CustomLoadOrder.IsModDisabledByName`.
pub fn is_mod_disabled_by_name(mods: &[ModLoadSetting], mod_name: &str) -> bool {
    get_mod_load_setting_by_name(mods, mod_name)
        .map(|setting| setting.state_known && setting.is_enabled == Some(false))
        .unwrap_or(false)
}

/// `CustomLoadOrder.GetTopPriorityEnabledMod`: the earliest non-external
/// setting in runtime order.
pub fn get_top_priority_enabled_mod(mods: &[ModLoadSetting]) -> Option<String> {
    let mut candidates: Vec<&ModLoadSetting> =
        mods.iter().filter(|setting| !setting.is_external).collect();
    candidates.sort_by(|left, right| {
        compare_runtime_order(&left.mod_name, Some(left), &right.mod_name, Some(right)).cmp(&0)
    });

    candidates.first().map(|setting| setting.mod_name.clone())
}

/// Shifts consecutive priorities to make room without giving two mods the
/// same number (`IncrementLeadingContiguousPriorities`).
fn increment_leading_contiguous_priorities(mods: &mut [ModLoadSetting], incoming: &ModLoadSetting) {
    let Some(starting_priority) = incoming.priority else {
        return;
    };

    let next_priority = starting_priority + 1;
    let same_name =
        |setting: &ModLoadSetting| setting.mod_name.eq_ignore_ascii_case(&incoming.mod_name);
    let to_increment: Vec<usize> = mods
        .iter()
        .enumerate()
        .filter(|(_, setting)| {
            !setting.is_external
                && setting.priority == Some(starting_priority)
                && !same_name(setting)
        })
        .map(|(index, _)| index)
        .collect();
    let displaced = mods.iter().any(|setting| {
        !setting.is_external && setting.priority == Some(next_priority) && !same_name(setting)
    });

    if to_increment.is_empty() {
        return;
    }

    if displaced && next_priority < BOTTOM_PRIORITY {
        // Recurse on the displaced slot by shifting that priority level.
        increment_leading_contiguous_priorities(
            mods,
            &ModLoadSetting {
                mod_name: incoming.mod_name.clone(),
                vk: None,
                is_enabled: None,
                priority: Some(next_priority),
                is_external: false,
                state_known: false,
                mod_io_id: 0,
                origin: None,
            },
        );
    }

    for index in to_increment {
        mods[index].priority = Some(mods[index].priority.unwrap_or(0) + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(name: &str, priority: Option<i32>, enabled: Option<bool>) -> ModLoadSetting {
        ModLoadSetting {
            mod_name: name.to_owned(),
            vk: None,
            is_enabled: enabled,
            priority,
            is_external: false,
            state_known: enabled.is_some(),
            mod_io_id: 0,
            origin: None,
        }
    }

    fn external(
        name: &str,
        priority: Option<i32>,
        enabled: Option<bool>,
        id: i64,
    ) -> ModLoadSetting {
        ModLoadSetting {
            is_external: true,
            state_known: enabled.is_some(),
            mod_io_id: id,
            origin: Some(crate::mod_io_discovery::ORIGIN_NAME.to_owned()),
            ..setting(name, priority, enabled)
        }
    }

    #[test]
    fn conflict_resolution_tracks_enabled_and_disabled_states() {
        let mods = vec![
            setting("modA", Some(0), Some(true)),
            setting("modB", Some(1), Some(true)),
            setting("modC", None, None),
        ];

        // Two known enabled mods resolve.
        assert!(has_resolved_conflict_for_settings(
            &mods,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            false
        ));

        // One enabled plus one disabled also resolves.
        let mut single = vec![
            setting("modA", Some(0), Some(true)),
            setting("modB", None, Some(false)),
        ];
        single[1].state_known = true;
        assert!(has_resolved_conflict_for_settings(
            &single,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            false
        ));

        // Two disabled mods still count as resolved: nothing loads, so no
        // conflict remains (the C# counts disabled settings against
        // names.Length - 1).
        let disabled = vec![
            setting("modA", Some(0), Some(false)),
            setting("modB", Some(1), Some(false)),
        ];
        assert!(has_resolved_conflict_for_settings(
            &disabled,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            false
        ));

        // An enabled mod with a priority resolves even when a sibling's
        // state is unknown (the C# only blocks on external sources).
        let unknown = vec![
            setting("modA", Some(0), Some(true)),
            setting("modC", None, None),
        ];
        assert!(has_resolved_conflict_for_settings(
            &unknown,
            ["modA".to_owned(), "modC".to_owned()].into_iter(),
            false
        ));

        // Mods outside the settings are unresolved.
        assert!(!has_resolved_conflict_for_settings(
            &mods,
            ["modX".to_owned(), "modY".to_owned()].into_iter(),
            false
        ));
    }

    #[test]
    fn external_conflicts_need_a_single_lowest_priority_winner() {
        let mods = vec![
            external("modA", Some(2), Some(true), 1),
            external("modB", Some(1), Some(true), 2),
        ];

        // Mod.io dominates: the lowest priority wins.
        assert!(has_resolved_conflict_for_settings(
            &mods,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            true
        ));

        // Without dominance, mixing external and conventional sources fails.
        let mixed = vec![
            external("modA", Some(1), Some(true), 1),
            setting("modB", Some(0), Some(true)),
        ];
        assert!(!has_resolved_conflict_for_settings(
            &mixed,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            false
        ));
        assert!(has_resolved_conflict_for_settings(
            &mixed,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            true
        ));

        // Tied priorities have no winner.
        let tied = vec![
            external("modA", Some(1), Some(true), 1),
            external("modB", Some(1), Some(true), 2),
        ];
        assert!(!has_resolved_conflict_for_settings(
            &tied,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            true
        ));

        // Missing external priorities have no winner.
        let unprioritized = vec![
            external("modA", None, Some(true), 1),
            external("modB", Some(1), Some(true), 2),
        ];
        assert!(!has_resolved_conflict_for_settings(
            &unprioritized,
            ["modA".to_owned(), "modB".to_owned()].into_iter(),
            true
        ));
    }

    #[test]
    fn top_priority_selection_prefers_the_runtime_order_winner() {
        let mods = vec![
            setting("modB", Some(1), Some(true)),
            setting("modA", Some(0), Some(true)),
            external("mod.io:1", Some(0), Some(true), 1),
        ];

        // Over the whole list, external mods are skipped.
        assert_eq!(get_top_priority_enabled_mod(&mods).as_deref(), Some("modA"));

        // Among conflict mods, the runtime order decides.
        assert_eq!(
            get_top_priority_enabled_mod_for_settings(
                &mods,
                ["modB".to_owned(), "modA".to_owned()].into_iter(),
                false
            )
            .as_deref(),
            Some("modA")
        );

        // Unknown state only blocks the answer when nothing is enabled.
        let with_unknown = vec![
            setting("modA", Some(0), Some(true)),
            setting("modC", None, None),
        ];
        assert_eq!(
            get_top_priority_enabled_mod_for_settings(
                &with_unknown,
                ["modA".to_owned(), "modC".to_owned()].into_iter(),
                false
            )
            .as_deref(),
            Some("modA")
        );
        let all_unknown = vec![setting("modC", None, None)];
        assert_eq!(
            get_top_priority_enabled_mod_for_settings(
                &all_unknown,
                ["modA".to_owned(), "modC".to_owned()].into_iter(),
                false
            ),
            None
        );

        // Mods missing from the settings are still candidates.
        assert_eq!(
            get_top_priority_enabled_mod_for_settings(
                &mods,
                ["modZ".to_owned(), "modA".to_owned()].into_iter(),
                false
            )
            .as_deref(),
            Some("modA")
        );
    }

    #[test]
    fn bundle_precedence_only_applies_to_non_default_bundles() {
        assert!(uses_verified_mod_io_bundle_precedence(
            true,
            r"mods\modA\content\packed.bundle"
        ));
        assert!(!uses_verified_mod_io_bundle_precedence(
            true,
            r"mods\modA\content\precompiled.rsblob"
        ));
        assert!(!uses_verified_mod_io_bundle_precedence(
            false,
            r"mods\modA\content\packed.bundle"
        ));
    }

    #[test]
    fn external_settings_are_appended_after_conventional_ones() {
        let mods = vec![
            setting("modB", Some(1), Some(true)),
            external("modA", None, None, 7),
        ];
        let discovered = vec![
            crate::mod_io_discovery::ModIoInstalledMod {
                mod_id: 1,
                folder_name: "folder1".to_owned(),
                title: Some("Mod One".to_owned()),
                source_directory: String::new(),
                package_root_directory: String::new(),
                dlc_directories: Vec::new(),
                is_enabled: Some(true),
                priority: Some(0),
            },
            crate::mod_io_discovery::ModIoInstalledMod {
                mod_id: 2,
                folder_name: "folder2".to_owned(),
                title: None,
                source_directory: String::new(),
                package_root_directory: String::new(),
                dlc_directories: Vec::new(),
                is_enabled: None,
                priority: None,
            },
        ];

        let appended = append_external_settings(&mods, discovered.into_iter());

        // Conventional settings stay first, in order.
        assert_eq!(appended[0].mod_name, "modB");
        assert!(!appended[0].is_external);
        // External settings use the folder display name and carry the
        // Mod.io origin.
        assert_eq!(appended[1].mod_name, "folder1 [Mod.io #1]");
        assert!(appended[1].is_external);
        assert_eq!(appended[1].mod_io_id, 1);
        assert!(appended[1].state_known);
        assert_eq!(appended[2].mod_name, "folder2 [Mod.io #2]");
        assert!(!appended[2].state_known);
        // The previous external settings were dropped.
        assert!(!appended
            .iter()
            .any(|entry| entry.mod_name == "modA" && entry.is_external));
    }

    #[test]
    fn save_writes_the_settings_text_and_parse_reads_it_back() {
        let root = std::env::temp_dir().join(format!("smr-clo-{}-save", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let mods = vec![
            setting("modB", Some(2), Some(true)),
            setting("modA", Some(0), Some(false)),
            external("mod.io:1", Some(1), Some(true), 1),
        ];

        save(&mods, &root.to_string_lossy()).unwrap();

        let text = std::fs::read_to_string(root.join(LOAD_ORDER_FILE_NAME)).unwrap();
        assert!(text.contains("[modB]\nEnabled=1\nPriority=2"));
        assert!(text.contains("[modA]\nEnabled=0"));
        // External settings are not written.
        assert!(!text.contains("mod.io"));
        // Sections are separated by a blank line.
        assert!(text.contains("\n\n["));

        let parsed = parse_file_to_mods(&root.join(LOAD_ORDER_FILE_NAME), false).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].mod_name, "modB");
        assert_eq!(parsed[0].priority, Some(2));
        assert_eq!(parsed[1].is_enabled, Some(false));

        // An unavailable folder fails with the C# message.
        let error = save(&mods, &root.join("gone").to_string_lossy()).unwrap_err();
        assert!(error.contains("Game settings folder is unavailable"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn add_remove_toggle_and_lookup_edit_the_settings_list() {
        let mut mods = vec![setting("modB", Some(0), Some(true))];

        // Adding the merged mod appends it (like the C# AddMod) and shifts
        // the occupied priority.
        add_merged_mod_if_missing(&mut mods, "mod0000_MergedFiles");
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[1].mod_name, "mod0000_MergedFiles");
        assert_eq!(mods[1].priority, Some(0));
        assert_eq!(mods[0].mod_name, "modB");
        assert_eq!(mods[0].priority, Some(1), "modB was shifted down");

        // Adding again is a no-op.
        add_merged_mod_if_missing(&mut mods, "mod0000_MergedFiles");
        assert_eq!(mods.len(), 2);

        // Adding at an occupied priority shifts the chain; the list order
        // keeps modB first because the C# appends.
        add_mod(&mut mods, setting("modC", Some(1), Some(true)));
        assert_eq!(mods[2].mod_name, "modC");
        assert_eq!(mods[0].mod_name, "modB");
        assert_eq!(mods[0].priority, Some(2));

        assert!(contains_mod(&mods, "MODB"));
        assert!(!contains_mod(&mods, "modX"));
        assert_eq!(
            get_mod_load_setting_by_name(&mods, "modC").map(|setting| setting.priority),
            Some(Some(1))
        );
        assert!(!is_mod_disabled_by_name(&mods, "modC"));

        // Toggling flips the known enabled state.
        assert!(toggle_mod_by_name(&mut mods, "modC"));
        assert!(is_mod_disabled_by_name(&mods, "modC"));

        // External mods never toggle and never remove.
        mods.push(external("mod.io:1", Some(9), Some(true), 1));
        assert!(!toggle_mod_by_name(&mut mods, "mod.io:1"));
        assert!(!remove_mod(&mut mods, "mod.io:1"));

        // Removing a conventional mod works.
        assert!(remove_mod(&mut mods, "modC"));
        assert!(!contains_mod(&mods, "modC"));

        // The top-priority non-external mod.
        assert_eq!(
            get_top_priority_enabled_mod(&mods).as_deref(),
            Some("mod0000_MergedFiles")
        );
    }

    #[test]
    fn priority_chains_shift_recursively() {
        let mut mods = vec![
            setting("modA", Some(0), Some(true)),
            setting("modB", Some(1), Some(true)),
            setting("modC", Some(2), Some(true)),
        ];

        // Inserting at priority 1 shifts modB and modC down the chain.
        add_mod(&mut mods, setting("modD", Some(1), Some(true)));
        let priority_of = |name: &str| {
            mods.iter()
                .find(|setting| setting.mod_name == name)
                .and_then(|setting| setting.priority)
        };
        assert_eq!(priority_of("modD"), Some(1));
        assert_eq!(priority_of("modB"), Some(2));
        assert_eq!(priority_of("modC"), Some(3));

        // An insertion at the bottom priority does not run off the end.
        add_mod(
            &mut mods,
            setting("modE", Some(BOTTOM_PRIORITY), Some(true)),
        );
        let bottom = mods
            .iter()
            .find(|entry| entry.mod_name == "modE")
            .and_then(|entry| entry.priority);
        assert_eq!(bottom, Some(BOTTOM_PRIORITY));
    }
}
