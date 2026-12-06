//! Load-order-aware analysis of compiled implementations and function wrappers.
//!
//! This is the UI-independent counterpart of
//! `FileIndex/PrecompiledConflictAnalysis.cs`. Scanner-owned `FileHash` values
//! are projected into the source flags needed by the analysis; load-order
//! settings remain explicit inputs so unknown state is never guessed.

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::script_symbols::ScriptSymbolKind;
use wscompiler_core::mod_order::{execution_order, ModOrderRelation, ModOrderSource};

/// The semantic fields read from one scanned `FileHash` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecompiledConflictSource {
    pub name: String,
    pub is_external: bool,
    pub loose_script_kinds: ScriptSymbolKind,
    pub precompiled_script_kinds: ScriptSymbolKind,
    pub is_loose_script_vanilla_equivalent: bool,
}

impl PrecompiledConflictSource {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_external: false,
            loose_script_kinds: ScriptSymbolKind::NONE,
            precompiled_script_kinds: ScriptSymbolKind::NONE,
            is_loose_script_vanilla_equivalent: false,
        }
    }

    pub const fn has_loose_script_definition(&self) -> bool {
        self.loose_script_kinds.bits() != 0
    }

    pub const fn has_precompiled_script_definition(&self) -> bool {
        self.precompiled_script_kinds.bits() != 0
    }

    pub const fn has_loose_priority_conflict_definition(&self) -> bool {
        self.loose_script_kinds.has_priority_definition()
    }

    pub const fn has_precompiled_priority_conflict_definition(&self) -> bool {
        self.precompiled_script_kinds.has_priority_definition()
    }
}

/// A resolved view of the source providers and wrapper relationships for one
/// semantic symbol. Source collections contain indices into `sources`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrecompiledConflictAnalysis {
    pub sources: Vec<PrecompiledConflictSource>,
    pub conflict_sources: Vec<usize>,
    pub enabled_sources: Vec<usize>,
    pub blocked_loose_wrappers: Vec<usize>,
    pub blocked_blob_wrappers: Vec<usize>,
    pub compatible_blob_wrappers: Vec<usize>,
    pub bypassed_loose_sources: Vec<usize>,
    pub body_sources: Vec<usize>,
    pub winning_body: Option<usize>,
}

impl PrecompiledConflictAnalysis {
    pub fn has_wrapper_conflict(&self) -> bool {
        !self.blocked_loose_wrappers.is_empty() || !self.blocked_blob_wrappers.is_empty()
    }

    pub fn has_multiple_compiled_sources(&self) -> bool {
        self.conflict_sources
            .iter()
            .filter(|index| {
                let source_index = **index;
                !self.compatible_blob_wrappers.contains(&source_index)
                    && (self.sources[source_index].has_precompiled_priority_conflict_definition()
                        || self.sources[source_index]
                            .precompiled_script_kinds
                            .contains_any(ScriptSymbolKind::WRAPPED_FUNCTION))
            })
            .count()
            > 1
    }

    /// C# fallback diagnostic for a wrapper conflict.
    pub fn describe(&self) -> String {
        if self.has_wrapper_conflict() {
            "Some changes to this function do not run.\nSee Diagnostics for the affected mods and available solutions.".to_owned()
        } else {
            String::new()
        }
    }

    /// Describe one source by its semantic role, or return `None` when the
    /// source has no special conflict explanation.
    pub fn describe_source(&self, source_index: usize) -> Option<String> {
        let source = self.sources.get(source_index)?;

        if self.bypassed_loose_sources.contains(&source_index) {
            return Some(
                "Loose script (.ws): changes to this function are bypassed.\nSee Diagnostics for details."
                    .to_owned(),
            );
        }

        if !source.has_precompiled_script_definition() {
            return None;
        }

        let kinds = source.precompiled_script_kinds;
        let implementation = kinds.has_function_implementation();
        let replacement = kinds.contains_any(
            ScriptSymbolKind::CLASS_REPLACEMENT | ScriptSymbolKind::GLOBAL_REPLACEMENT,
        );
        let wrapper = kinds.contains_any(ScriptSymbolKind::WRAPPED_FUNCTION);
        let role = match (replacement, implementation, wrapper) {
            (true, _, true) => Some("Compiled script (.rsblob): replaces and wraps this function."),
            (true, _, false) => Some("Compiled script (.rsblob): replaces this function."),
            (false, true, true) => Some(
                "Compiled script (.rsblob): supplies an implementation and wraps this function.",
            ),
            (false, true, false) => {
                Some("Compiled script (.rsblob): supplies this function's implementation.")
            }
            (false, false, true) => Some("Compiled script (.rsblob): wraps this function."),
            _ => None,
        };

        if !self.compatible_blob_wrappers.contains(&source_index)
            && (self.has_wrapper_conflict() || self.has_multiple_compiled_sources())
        {
            return Some(match role {
                Some(role) => format!(
                    "{role}\nSee Diagnostics for conflicts involving this function."
                ),
                None => {
                    "Compiled script (.rsblob).\nSee Diagnostics for conflicts involving this function."
                        .to_owned()
                }
            });
        }

        role.map(|role| {
            if implementation && !self.bypassed_loose_sources.is_empty() {
                format!(
                    "{role}\nIt overrides the overlapping loose-script changes, regardless of priority."
                )
            } else {
                role.to_owned()
            }
        })
    }
}

/// Analyze providers using the original C# source de-duplication, enablement,
/// execution-order and wrapper-blocking rules.
pub fn analyze_precompiled_conflicts(
    input_sources: &[PrecompiledConflictSource],
    settings: &[BlobModLoadSetting],
    order_known: bool,
) -> PrecompiledConflictAnalysis {
    let mut groups: Vec<Vec<&PrecompiledConflictSource>> = Vec::new();
    for source in input_sources {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| ordinal_ignore_case_equal(&group[0].name, &source.name))
        {
            group.push(source);
        } else {
            groups.push(vec![source]);
        }
    }

    let sources: Vec<PrecompiledConflictSource> = groups
        .into_iter()
        .filter_map(|group| {
            group
                .iter()
                .copied()
                .find(|source| source.has_precompiled_script_definition())
                .or_else(|| {
                    group
                        .iter()
                        .copied()
                        .find(|source| source.has_loose_script_definition())
                })
                .cloned()
        })
        .collect();

    let setting_for = |source: &PrecompiledConflictSource| {
        settings
            .iter()
            .find(|setting| ordinal_ignore_case_equal(&setting.mod_name, &source.name))
    };

    let is_enabled = |source: &PrecompiledConflictSource| {
        let setting = setting_for(source);
        if source.is_external && !setting.is_some_and(|value| value.is_external) {
            return false;
        }
        match setting {
            None => !source.is_external,
            Some(value) => value.state_known && value.is_enabled == Some(true),
        }
    };

    let is_disabled = |source: &PrecompiledConflictSource| {
        let setting = setting_for(source);
        order_known
            && setting.is_some_and(|value| {
                value.state_known
                    && value.is_enabled == Some(false)
                    && (!source.is_external || value.is_external)
            })
    };

    let enabled_sources: Vec<usize> = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| is_enabled(source).then_some(index))
        .collect();
    let conflict_sources: Vec<usize> = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| (!is_disabled(source)).then_some(index))
        .collect();
    let body_sources: Vec<usize> = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            (order_known
                && is_enabled(source)
                && source
                    .precompiled_script_kinds
                    .has_function_implementation())
            .then_some(index)
        })
        .collect();

    let winning_body = body_sources.iter().copied().find(|candidate| {
        body_sources.iter().all(|other| {
            candidate == other
                || compare_known_order(
                    &sources[*candidate],
                    setting_for(&sources[*candidate]),
                    &sources[*other],
                    setting_for(&sources[*other]),
                )
                .is_some_and(|comparison| comparison < 0)
        })
    });

    let blocked_loose_wrappers = if body_sources.is_empty() {
        Vec::new()
    } else {
        sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                (is_enabled(source)
                    && !source.has_precompiled_script_definition()
                    && source
                        .loose_script_kinds
                        .contains_any(ScriptSymbolKind::WRAPPED_FUNCTION))
                .then_some(index)
            })
            .collect()
    };

    let blocked_blob_wrappers = winning_body.map_or_else(Vec::new, |winner| {
        sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                (is_enabled(source)
                    && source
                        .precompiled_script_kinds
                        .contains_any(ScriptSymbolKind::WRAPPED_FUNCTION)
                    && index != winner
                    && compare_known_order(
                        &sources[winner],
                        setting_for(&sources[winner]),
                        source,
                        setting_for(source),
                    )
                    .is_some_and(|comparison| comparison < 0))
                .then_some(index)
            })
            .collect()
    });

    let compatible_blob_wrappers = winning_body.map_or_else(Vec::new, |winner| {
        sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                (is_enabled(source)
                    && !source.has_precompiled_priority_conflict_definition()
                    && source
                        .precompiled_script_kinds
                        .contains_any(ScriptSymbolKind::WRAPPED_FUNCTION)
                    && compare_known_order(
                        source,
                        setting_for(source),
                        &sources[winner],
                        setting_for(&sources[winner]),
                    )
                    .is_some_and(|comparison| comparison < 0))
                .then_some(index)
            })
            .collect()
    });

    let has_enabled_compiled_priority = enabled_sources
        .iter()
        .any(|index| sources[*index].has_precompiled_priority_conflict_definition());
    let bypassed_loose_sources = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            (is_enabled(source)
                && !source.has_precompiled_script_definition()
                && (blocked_loose_wrappers.contains(&index)
                    || source.has_loose_priority_conflict_definition()
                        && !source.is_loose_script_vanilla_equivalent
                        && has_enabled_compiled_priority))
                .then_some(index)
        })
        .collect();

    PrecompiledConflictAnalysis {
        sources,
        conflict_sources,
        enabled_sources,
        blocked_loose_wrappers,
        blocked_blob_wrappers,
        compatible_blob_wrappers,
        bypassed_loose_sources,
        body_sources,
        winning_body,
    }
}

/// Compare two source providers by the C# `ModOrderFacts.ExecutionOrder` rule.
/// Negative means `first` loads ahead of `second`; `None` means uncertain.
pub fn compare_known_order(
    first: &PrecompiledConflictSource,
    first_setting: Option<&BlobModLoadSetting>,
    second: &PrecompiledConflictSource,
    second_setting: Option<&BlobModLoadSetting>,
) -> Option<i32> {
    let first_order = ModOrderSource {
        name: first.name.clone(),
        is_mod_io: is_mod_io_source(first, first_setting),
        priority: first_setting.and_then(|setting| setting.priority),
    };
    let second_order = ModOrderSource {
        name: second.name.clone(),
        is_mod_io: is_mod_io_source(second, second_setting),
        priority: second_setting.and_then(|setting| setting.priority),
    };

    match execution_order(&first_order, &second_order).relation {
        ModOrderRelation::FirstLoadsAhead => Some(-1),
        ModOrderRelation::SecondLoadsAhead => Some(1),
        ModOrderRelation::SameMod => Some(0),
        ModOrderRelation::Unknown => None,
    }
}

/// Match `LoadOrderComparer.IsModIo` and `PrecompiledConflictAnalysis`'s
/// external-source handling.
pub fn is_mod_io_source(
    source: &PrecompiledConflictSource,
    setting: Option<&BlobModLoadSetting>,
) -> bool {
    source.is_external
        || setting.is_some_and(|value| value.is_external)
        || source.name.to_lowercase().contains("[mod.io #")
}

fn ordinal_ignore_case_equal(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(
        name: &str,
        loose: ScriptSymbolKind,
        precompiled: ScriptSymbolKind,
        vanilla_equivalent: bool,
    ) -> PrecompiledConflictSource {
        PrecompiledConflictSource {
            name: name.to_owned(),
            is_external: false,
            loose_script_kinds: loose,
            precompiled_script_kinds: precompiled,
            is_loose_script_vanilla_equivalent: vanilla_equivalent,
        }
    }

    fn setting(
        name: &str,
        enabled: Option<bool>,
        priority: Option<i32>,
        external: bool,
        state_known: bool,
    ) -> BlobModLoadSetting {
        BlobModLoadSetting {
            mod_name: name.to_owned(),
            is_enabled: enabled,
            priority,
            is_external: external,
            state_known,
        }
    }

    #[test]
    fn source_group_prefers_compiled_definition_over_loose_definition() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modA",
                    ScriptSymbolKind::GLOBAL_FUNCTION,
                    ScriptSymbolKind::NONE,
                    false,
                ),
                source(
                    "moda",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
            ],
            &[],
            true,
        );
        assert_eq!(result.sources.len(), 1);
        assert!(result.sources[0].has_precompiled_script_definition());
    }

    #[test]
    fn source_group_falls_back_to_first_loose_definition() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modA",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::NONE,
                    false,
                ),
                source(
                    "modA",
                    ScriptSymbolKind::GLOBAL_FUNCTION,
                    ScriptSymbolKind::NONE,
                    false,
                ),
            ],
            &[],
            true,
        );
        assert_eq!(result.sources.len(), 1);
        assert!(result.sources[0].has_loose_script_definition());
    }

    #[test]
    fn source_groups_without_any_script_definition_are_ignored() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::NONE,
                ScriptSymbolKind::NONE,
                false,
            )],
            &[],
            true,
        );
        assert!(result.sources.is_empty());
    }

    #[test]
    fn enabled_sources_require_known_enabled_state_when_a_setting_exists() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::GLOBAL_FUNCTION,
                ScriptSymbolKind::NONE,
                false,
            )],
            &[setting("modA", None, Some(1), false, true)],
            true,
        );
        assert!(result.enabled_sources.is_empty());
        assert_eq!(result.conflict_sources, vec![0]);
    }

    #[test]
    fn unknown_disabled_state_does_not_remove_conflict_source() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::GLOBAL_FUNCTION,
                ScriptSymbolKind::NONE,
                false,
            )],
            &[setting("modA", Some(false), Some(1), false, false)],
            true,
        );
        assert!(result.enabled_sources.is_empty());
        assert_eq!(result.conflict_sources, vec![0]);
    }

    #[test]
    fn known_disabled_source_is_removed_from_conflict_sources_when_order_is_known() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::GLOBAL_FUNCTION,
                ScriptSymbolKind::NONE,
                false,
            )],
            &[setting("modA", Some(false), Some(1), false, true)],
            true,
        );
        assert!(result.conflict_sources.is_empty());
    }

    #[test]
    fn unknown_order_keeps_disabled_sources_in_conflict_projection() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::CLASS_FUNCTION,
                ScriptSymbolKind::CLASS_FUNCTION,
                false,
            )],
            &[setting("modA", Some(false), Some(1), false, true)],
            false,
        );
        assert_eq!(result.conflict_sources, vec![0]);
        assert!(result.body_sources.is_empty());
        assert_eq!(result.winning_body, None);
    }

    #[test]
    fn conventional_source_without_setting_is_enabled() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::GLOBAL_FUNCTION,
                ScriptSymbolKind::NONE,
                false,
            )],
            &[],
            true,
        );
        assert_eq!(result.enabled_sources, vec![0]);
    }

    #[test]
    fn external_source_without_external_setting_is_not_enabled() {
        let mut external = source(
            "mod.io",
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::CLASS_FUNCTION,
            false,
        );
        external.is_external = true;
        let result = analyze_precompiled_conflicts(&[external], &[], true);
        assert!(result.enabled_sources.is_empty());
        assert_eq!(result.conflict_sources, vec![0]);
    }

    #[test]
    fn external_source_requires_external_setting_even_when_enabled() {
        let mut external = source(
            "mod.io",
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::CLASS_FUNCTION,
            false,
        );
        external.is_external = true;
        let result = analyze_precompiled_conflicts(
            &[external],
            &[setting("mod.io", Some(true), Some(1), false, true)],
            true,
        );
        assert!(result.enabled_sources.is_empty());
    }

    #[test]
    fn external_source_is_enabled_with_known_external_setting() {
        let mut external = source(
            "mod.io",
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::CLASS_FUNCTION,
            false,
        );
        external.is_external = true;
        let result = analyze_precompiled_conflicts(
            &[external],
            &[setting("mod.io", Some(true), Some(1), true, true)],
            true,
        );
        assert_eq!(result.enabled_sources, vec![0]);
    }

    #[test]
    fn first_duplicate_setting_remains_authoritative() {
        let result = analyze_precompiled_conflicts(
            &[source(
                "modA",
                ScriptSymbolKind::GLOBAL_FUNCTION,
                ScriptSymbolKind::NONE,
                false,
            )],
            &[
                setting("modA", Some(false), Some(1), false, true),
                setting("modA", Some(true), Some(2), false, true),
            ],
            true,
        );
        assert!(result.enabled_sources.is_empty());
        assert!(result.conflict_sources.is_empty());
    }

    #[test]
    fn smallest_priority_wins_when_execution_order_is_known() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modA",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modB",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::GLOBAL_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modA", Some(true), Some(2), false, true),
                setting("modB", Some(true), Some(1), false, true),
            ],
            true,
        );
        assert_eq!(result.body_sources, vec![0, 1]);
        assert_eq!(result.winning_body, Some(1));
    }

    #[test]
    fn tied_priorities_do_not_select_a_winning_body() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modA",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modB",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modA", Some(true), Some(1), false, true),
                setting("modB", Some(true), Some(1), false, true),
            ],
            true,
        );
        assert_eq!(result.winning_body, None);
    }

    #[test]
    fn non_ascii_names_without_priority_do_not_select_a_winning_body() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modÉ",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modê",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
            ],
            &[],
            true,
        );
        assert_eq!(result.winning_body, None);
    }

    #[test]
    fn loose_wrapper_is_blocked_when_a_compiled_body_exists() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modBody",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modLoose",
                    ScriptSymbolKind::WRAPPED_FUNCTION,
                    ScriptSymbolKind::NONE,
                    false,
                ),
            ],
            &[
                setting("modBody", Some(true), Some(1), false, true),
                setting("modLoose", Some(true), Some(2), false, true),
            ],
            true,
        );
        assert_eq!(result.blocked_loose_wrappers, vec![1]);
        assert_eq!(result.bypassed_loose_sources, vec![1]);
        assert!(result.has_wrapper_conflict());
    }

    #[test]
    fn compiled_wrapper_behind_winning_body_is_blocked() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modBody",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modWrapper",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::WRAPPED_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modBody", Some(true), Some(1), false, true),
                setting("modWrapper", Some(true), Some(2), false, true),
            ],
            true,
        );
        assert_eq!(result.blocked_blob_wrappers, vec![1]);
        assert!(result.has_wrapper_conflict());
    }

    #[test]
    fn compiled_wrapper_ahead_of_winning_body_remains_compatible() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modWrapper",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::WRAPPED_FUNCTION,
                    false,
                ),
                source(
                    "modBody",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modWrapper", Some(true), Some(1), false, true),
                setting("modBody", Some(true), Some(2), false, true),
            ],
            true,
        );
        assert_eq!(result.compatible_blob_wrappers, vec![0]);
        assert!(result.blocked_blob_wrappers.is_empty());
        assert!(!result.has_wrapper_conflict());
    }

    #[test]
    fn loose_priority_definition_is_bypassed_by_enabled_compiled_priority_definition() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modLoose",
                    ScriptSymbolKind::GLOBAL_FUNCTION,
                    ScriptSymbolKind::NONE,
                    false,
                ),
                source(
                    "modBlob",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modLoose", Some(true), Some(2), false, true),
                setting("modBlob", Some(true), Some(1), false, true),
            ],
            true,
        );
        assert_eq!(result.bypassed_loose_sources, vec![0]);
    }

    #[test]
    fn vanilla_equivalent_loose_definition_is_not_marked_bypassed() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modLoose",
                    ScriptSymbolKind::GLOBAL_FUNCTION,
                    ScriptSymbolKind::NONE,
                    true,
                ),
                source(
                    "modBlob",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modLoose", Some(true), Some(2), false, true),
                setting("modBlob", Some(true), Some(1), false, true),
            ],
            true,
        );
        assert!(result.bypassed_loose_sources.is_empty());
    }

    #[test]
    fn multiple_compiled_priority_or_wrapper_sources_are_reported() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modA",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modB",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::WRAPPED_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modA", Some(true), Some(1), false, true),
                setting("modB", Some(true), Some(2), false, true),
            ],
            true,
        );
        assert!(result.has_multiple_compiled_sources());
    }

    #[test]
    fn mod_io_name_and_external_flag_are_recognized() {
        let named = source(
            "Workshop [Mod.io #123]",
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::CLASS_FUNCTION,
            false,
        );
        assert!(is_mod_io_source(&named, None));
        let mut external = named.clone();
        external.name = "external".to_owned();
        external.is_external = true;
        assert!(is_mod_io_source(&external, None));
    }

    #[test]
    fn known_order_comparison_returns_unknown_for_tied_priorities() {
        let first = source(
            "modA",
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::CLASS_FUNCTION,
            false,
        );
        let second = source(
            "modB",
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::CLASS_FUNCTION,
            false,
        );
        let first_setting = setting("modA", Some(true), Some(1), false, true);
        let second_setting = setting("modB", Some(true), Some(1), false, true);
        assert_eq!(
            compare_known_order(&first, Some(&first_setting), &second, Some(&second_setting)),
            None
        );
    }

    #[test]
    fn descriptions_match_compiled_and_bypassed_source_roles() {
        let result = analyze_precompiled_conflicts(
            &[
                source(
                    "modBody",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::CLASS_FUNCTION,
                    false,
                ),
                source(
                    "modLoose",
                    ScriptSymbolKind::WRAPPED_FUNCTION,
                    ScriptSymbolKind::NONE,
                    false,
                ),
                source(
                    "modBlobWrapper",
                    ScriptSymbolKind::NONE,
                    ScriptSymbolKind::WRAPPED_FUNCTION,
                    false,
                ),
            ],
            &[
                setting("modBody", Some(true), Some(1), false, true),
                setting("modLoose", Some(true), Some(2), false, true),
                setting("modBlobWrapper", Some(true), Some(3), false, true),
            ],
            true,
        );
        assert!(result
            .describe()
            .contains("Some changes to this function do not run."));
        assert!(result
            .describe_source(0)
            .unwrap()
            .contains("supplies this function's implementation"));
        assert!(result
            .describe_source(1)
            .unwrap()
            .contains("changes to this function are bypassed"));
        assert!(result
            .describe_source(2)
            .unwrap()
            .contains("wraps this function"));
    }
}
