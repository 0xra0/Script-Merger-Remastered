//! Detection and reporting of compiled enum additions that reuse numeric values.
//!
//! This is the UI-independent counterpart of
//! `FileIndex/EnumConflictAnalysis.cs`. It accepts the enum metadata and
//! current load-order settings projected by the scanner.

use crate::blob_dependency_analysis::{
    BlobDependencyEnumDefinition, BlobDependencyEnumMember, BlobModLoadSetting,
};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// The C# enum-member record used by the compiled-blob reader.
pub type RsBlobEnumMember = BlobDependencyEnumMember;

/// The C# enum-definition record used by the compiled-blob reader.
pub type RsBlobEnumDefinition = BlobDependencyEnumDefinition;

/// A compiled enum member whose numeric value conflicts with another mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumAddition {
    pub name: String,
    pub compiled_value: i32,
}

/// A source projection of the `FileHash` fields read by enum conflict analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumConflictSource {
    pub name: String,
    pub has_precompiled_script_definition: bool,
    pub enum_additions: Option<Vec<EnumAddition>>,
}

/// One enum conflict entry from the mod file index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnumConflictFile {
    pub relative_path: String,
    pub mods: Vec<EnumConflictSource>,
    pub current_load_order: Option<Vec<BlobModLoadSetting>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumAdditionError {
    ValueSpaceExhausted,
}

impl fmt::Display for EnumAdditionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ValueSpaceExhausted => {
                f.write_str("No unused non-negative enum value remains for an automatic member.")
            }
        }
    }
}

impl std::error::Error for EnumAdditionError {}

/// Reproduce C# `EnumConflictAnalysis.AddedMembers`.
///
/// Explicit values are reserved while walking the declaration. Members with
/// the `i32::MAX` auto-value sentinel receive the smallest currently unused
/// non-negative integer and are returned as `EnumAddition` records.
pub fn added_members(
    definition: &RsBlobEnumDefinition,
    baseline: &HashMap<String, i32>,
) -> Result<Vec<EnumAddition>, EnumAdditionError> {
    let mut values = baseline.clone();
    let mut occupied: HashSet<i32> = values.values().copied().collect();
    let mut result = Vec::new();

    for member in &definition.members {
        if values.contains_key(&member.name) {
            continue;
        }

        let mut value = member.value;
        if value == i32::MAX {
            value = 0;
            while occupied.contains(&value) {
                value = value
                    .checked_add(1)
                    .ok_or(EnumAdditionError::ValueSpaceExhausted)?;
            }
            result.push(EnumAddition {
                name: member.name.clone(),
                compiled_value: value,
            });
        }

        values.insert(member.name.clone(), value);
        occupied.insert(value);
    }

    Ok(result)
}

/// Return indices of enabled compiled enum sources that collide with at least
/// one other source by assigning the same number to a differently named item.
///
/// An explicitly supplied settings slice overrides the file's current load
/// order. A setting disables a source only when `IsEnabled == false`, matching
/// the C# implementation (the `StateKnown` flag is intentionally not read).
pub fn enum_conflict_sources(
    file: &EnumConflictFile,
    settings: Option<&[BlobModLoadSetting]>,
) -> Vec<usize> {
    let settings = settings
        .or(file.current_load_order.as_deref())
        .unwrap_or(&[]);

    let enabled: Vec<usize> = file
        .mods
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            (source.has_precompiled_script_definition
                && source.enum_additions.is_some()
                && !settings.iter().any(|setting| {
                    ordinal_ignore_case_equal(&setting.mod_name, &source.name)
                        && setting.is_enabled == Some(false)
                }))
            .then_some(index)
        })
        .collect();

    enabled
        .iter()
        .copied()
        .filter(|left_index| {
            let left = &file.mods[*left_index];
            let left_additions = left.enum_additions.as_deref().unwrap_or_default();
            enabled.iter().any(|right_index| {
                if left_index == right_index {
                    return false;
                }
                let right = &file.mods[*right_index];
                if ordinal_ignore_case_equal(&left.name, &right.name) {
                    return false;
                }
                let right_additions = right.enum_additions.as_deref().unwrap_or_default();
                left_additions.iter().any(|left_member| {
                    right_additions.iter().any(|right_member| {
                        left_member.compiled_value == right_member.compiled_value
                            && left_member.name != right_member.name
                    })
                })
            })
        })
        .collect()
}

/// Whether this indexed file should appear in the enum-conflict report.
pub fn has_report(file: &EnumConflictFile) -> bool {
    is_enum_relative_path(&file.relative_path) && enum_conflict_sources(file, None).len() > 1
}

/// Build the C#-compatible enum conflict report for all qualifying files.
pub fn report(files: &[EnumConflictFile]) -> Vec<String> {
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    files
        .iter()
        .filter_map(|file| {
            if !is_enum_relative_path(&file.relative_path) {
                return None;
            }
            let sources = enum_conflict_sources(file, None);
            if sources.len() <= 1 {
                return None;
            }

            let relative_enum_path = &file.relative_path[6..];
            let mut ordered_sources = sources;
            ordered_sources.sort_by(|left, right| {
                ordinal_lower_cmp(
                    source_sort_name(&file.mods[*left]),
                    source_sort_name(&file.mods[*right]),
                )
            });

            let source_lines = ordered_sources
                .iter()
                .map(|source_index| {
                    let source = &file.mods[*source_index];
                    let additions = source.enum_additions.as_deref().unwrap_or_default();
                    let conflicting_names: Vec<&str> = additions
                        .iter()
                        .filter(|member| {
                            ordered_sources.iter().any(|other_index| {
                                if source_index == other_index {
                                    return false;
                                }
                                let other = &file.mods[*other_index];
                                other
                                    .enum_additions
                                    .as_deref()
                                    .unwrap_or_default()
                                    .iter()
                                    .any(|candidate| {
                                        candidate.compiled_value == member.compiled_value
                                            && candidate.name != member.name
                                    })
                            })
                        })
                        .map(|member| member.name.as_str())
                        .collect();
                    format!("    - {}: {}", source.name, conflicting_names.join(", "))
                })
                .collect::<Vec<_>>()
                .join(newline);

            let mut text =
                format!("Compiled enum additions — {relative_enum_path}{newline}{newline}");
            text.push_str(concat!(
                "These mods assign the same number to different options. ",
                "If they pass those options between mods, one option can be mistaken for another:",
            ));
            text.push_str(newline);
            text.push_str(&source_lines);
            text.push_str(newline);
            text.push_str(newline);
            text.push_str("Priority cannot resolve it. Use compatible versions of these mods.");
            Some(text)
        })
        .collect()
}

fn is_enum_relative_path(path: &str) -> bool {
    path.get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Enums\\"))
}

fn source_sort_name(source: &EnumConflictSource) -> &str {
    source.name.get(3..).unwrap_or(&source.name)
}

fn ordinal_ignore_case_equal(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn ordinal_lower_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase()
        .encode_utf16()
        .cmp(right.to_lowercase().encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addition(name: &str, value: i32) -> EnumAddition {
        EnumAddition {
            name: name.to_owned(),
            compiled_value: value,
        }
    }

    fn source(name: &str, additions: Option<Vec<EnumAddition>>) -> EnumConflictSource {
        EnumConflictSource {
            name: name.to_owned(),
            has_precompiled_script_definition: true,
            enum_additions: additions,
        }
    }

    fn setting(name: &str, enabled: Option<bool>, state_known: bool) -> BlobModLoadSetting {
        BlobModLoadSetting {
            mod_name: name.to_owned(),
            is_enabled: enabled,
            priority: None,
            is_external: false,
            state_known,
        }
    }

    fn file(path: &str, mods: Vec<EnumConflictSource>) -> EnumConflictFile {
        EnumConflictFile {
            relative_path: path.to_owned(),
            mods,
            current_load_order: None,
        }
    }

    #[test]
    fn automatic_values_use_the_smallest_unoccupied_non_negative_number() {
        let definition = RsBlobEnumDefinition {
            name: "EExample".to_owned(),
            members: vec![
                RsBlobEnumMember {
                    name: "Existing".to_owned(),
                    value: 1,
                },
                RsBlobEnumMember {
                    name: "Explicit".to_owned(),
                    value: 4,
                },
                RsBlobEnumMember {
                    name: "AutoA".to_owned(),
                    value: i32::MAX,
                },
                RsBlobEnumMember {
                    name: "AutoB".to_owned(),
                    value: i32::MAX,
                },
            ],
        };
        let baseline = HashMap::from([
            ("Zero".to_owned(), 0),
            ("Existing".to_owned(), 1),
            ("Two".to_owned(), 2),
        ]);
        let result = added_members(&definition, &baseline).unwrap();
        assert_eq!(result, vec![addition("AutoA", 3), addition("AutoB", 5)]);
    }

    #[test]
    fn explicit_values_reserve_numbers_for_later_automatic_members() {
        let definition = RsBlobEnumDefinition {
            name: "EExample".to_owned(),
            members: vec![
                RsBlobEnumMember {
                    name: "Explicit".to_owned(),
                    value: 0,
                },
                RsBlobEnumMember {
                    name: "Automatic".to_owned(),
                    value: i32::MAX,
                },
            ],
        };
        let result = added_members(&definition, &HashMap::new()).unwrap();
        assert_eq!(result, vec![addition("Automatic", 1)]);
    }

    #[test]
    fn baseline_names_are_case_sensitive() {
        let definition = RsBlobEnumDefinition {
            name: "EExample".to_owned(),
            members: vec![RsBlobEnumMember {
                name: "existing".to_owned(),
                value: i32::MAX,
            }],
        };
        let baseline = HashMap::from([("Existing".to_owned(), 0)]);
        assert_eq!(
            added_members(&definition, &baseline).unwrap(),
            vec![addition("existing", 1)]
        );
    }

    #[test]
    fn repeated_enum_member_names_are_ignored_after_first_occurrence() {
        let definition = RsBlobEnumDefinition {
            name: "EExample".to_owned(),
            members: vec![
                RsBlobEnumMember {
                    name: "Auto".to_owned(),
                    value: i32::MAX,
                },
                RsBlobEnumMember {
                    name: "Auto".to_owned(),
                    value: i32::MAX,
                },
            ],
        };
        assert_eq!(
            added_members(&definition, &HashMap::new()).unwrap(),
            vec![addition("Auto", 0)]
        );
    }

    #[test]
    fn explicit_members_are_not_returned_as_additions() {
        let definition = RsBlobEnumDefinition {
            name: "EExample".to_owned(),
            members: vec![RsBlobEnumMember {
                name: "Explicit".to_owned(),
                value: 12,
            }],
        };
        assert!(added_members(&definition, &HashMap::new())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn only_compiled_sources_with_enum_metadata_are_candidates() {
        let mut no_blob = source("modNoBlob", Some(vec![addition("A", 1)]));
        no_blob.has_precompiled_script_definition = false;
        let file = file(
            "Enums\\EExample",
            vec![
                no_blob,
                source("modNoMetadata", None),
                source("modValid", Some(vec![addition("A", 1)])),
            ],
        );
        assert!(enum_conflict_sources(&file, None).is_empty());
    }

    #[test]
    fn equal_values_with_different_names_are_conflicts() {
        let file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        assert_eq!(enum_conflict_sources(&file, None), vec![0, 1]);
    }

    #[test]
    fn equal_values_with_the_same_name_are_not_conflicts() {
        let file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Light", 1)])),
            ],
        );
        assert!(enum_conflict_sources(&file, None).is_empty());
    }

    #[test]
    fn different_values_do_not_conflict() {
        let file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 2)])),
            ],
        );
        assert!(enum_conflict_sources(&file, None).is_empty());
    }

    #[test]
    fn a_source_is_included_when_any_of_its_members_collides() {
        let file = file(
            "Enums\\EExample",
            vec![
                source(
                    "modA",
                    Some(vec![addition("Light", 1), addition("Heavy", 2)]),
                ),
                source("modB", Some(vec![addition("Bright", 1)])),
                source("modC", Some(vec![addition("Dark", 3)])),
            ],
        );
        assert_eq!(enum_conflict_sources(&file, None), vec![0, 1]);
    }

    #[test]
    fn disabled_setting_removes_source_case_insensitively() {
        let file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        let settings = [setting("MODB", Some(false), true)];
        assert!(enum_conflict_sources(&file, Some(&settings)).is_empty());
    }

    #[test]
    fn unknown_state_does_not_override_an_explicit_disabled_value() {
        let file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        let settings = [setting("modB", Some(false), false)];
        assert!(enum_conflict_sources(&file, Some(&settings)).is_empty());
    }

    #[test]
    fn unspecified_enabled_state_keeps_source() {
        let file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        let settings = [setting("modB", None, true)];
        assert_eq!(enum_conflict_sources(&file, Some(&settings)), vec![0, 1]);
    }

    #[test]
    fn explicit_settings_override_the_file_current_load_order() {
        let mut file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        file.current_load_order = Some(vec![setting("modB", Some(false), true)]);
        let explicit = [setting("modB", Some(true), true)];
        assert_eq!(enum_conflict_sources(&file, Some(&explicit)), vec![0, 1]);
    }

    #[test]
    fn file_current_load_order_is_used_when_settings_are_omitted() {
        let mut file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        file.current_load_order = Some(vec![setting("modB", Some(false), true)]);
        assert!(enum_conflict_sources(&file, None).is_empty());
    }

    #[test]
    fn has_report_requires_an_enum_path_and_multiple_conflict_sources() {
        let enum_file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        let other_file = file(
            "Types\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        assert!(has_report(&enum_file));
        assert!(!has_report(&other_file));
    }

    #[test]
    fn enum_path_prefix_is_case_insensitive() {
        let file = file(
            "enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        assert!(has_report(&file));
    }

    #[test]
    fn report_sorts_sources_and_lists_only_conflicting_members() {
        let file = file(
            "Enums\\EArmorStyle",
            vec![
                source("modC", Some(vec![addition("Dark", 3)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
                source(
                    "modA",
                    Some(vec![addition("Light", 1), addition("Medium", 2)]),
                ),
                source("modD", Some(vec![addition("Light", 9)])),
            ],
        );
        let reports = report(&[file]);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains("Compiled enum additions — EArmorStyle"));
        assert!(reports[0].contains("    - modA: Light"));
        assert!(reports[0].contains("    - modB: Heavy"));
        assert!(!reports[0].contains("modC: Dark"));
    }

    #[test]
    fn report_uses_current_load_order_and_omits_non_conflicting_files() {
        let mut enum_file = file(
            "Enums\\EExample",
            vec![
                source("modA", Some(vec![addition("Light", 1)])),
                source("modB", Some(vec![addition("Heavy", 1)])),
            ],
        );
        enum_file.current_load_order = Some(vec![setting("modB", Some(false), true)]);
        let other_file = file(
            "Enums\\EOther",
            vec![source("modA", Some(vec![addition("Light", 1)]))],
        );
        assert!(report(&[enum_file, other_file]).is_empty());
    }

    #[test]
    fn added_member_allocation_handles_empty_baseline() {
        let definition = RsBlobEnumDefinition {
            name: "EExample".to_owned(),
            members: vec![RsBlobEnumMember {
                name: "Auto".to_owned(),
                value: i32::MAX,
            }],
        };
        assert_eq!(
            added_members(&definition, &HashMap::new()).unwrap(),
            vec![addition("Auto", 0)]
        );
    }
}
