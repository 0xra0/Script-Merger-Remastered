//! Load-order-aware conflict aggregation for indexed ModFile records.
//!
//! This ports the semantic decision layer of `FileIndex/ModFile.cs`. It accepts
//! scanner-produced source projections and a captured load-order snapshot; it
//! does not perform filesystem scanning, XML policy resolution, or UI work.

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::enum_conflict_analysis::{
    enum_conflict_sources, EnumAddition, EnumConflictFile, EnumConflictSource,
};
use crate::mod_file_categories::CategoryId;
use crate::precompiled_conflict_analysis::{
    analyze_precompiled_conflicts, PrecompiledConflictSource,
};
use crate::scoped_script_member::{ScopedScriptMember, ScopedScriptMemberError};
use crate::script_symbols::ScriptSymbolKind;
use std::collections::HashSet;

/// The `FileHash` fields consumed by `ModFile` conflict aggregation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModFileConflictSource {
    pub name: String,
    pub hash: Option<String>,
    pub is_external: bool,
    pub loose_script_kinds: ScriptSymbolKind,
    pub precompiled_script_kinds: ScriptSymbolKind,
    pub is_loose_script_vanilla_equivalent: bool,
    pub scoped_member: Option<ScopedScriptMember>,
    pub scoped_member_type: Option<String>,
    pub enum_additions: Option<Vec<EnumAddition>>,
}

impl ModFileConflictSource {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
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

/// One indexed file and the captured state used to evaluate its conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModFileConflictInput {
    pub relative_path: String,
    pub category: CategoryId,
    pub mods: Vec<ModFileConflictSource>,
    /// `None` means no load-order object was available. In that case the C#
    /// implementation retains all sources for ordinary conflicts and treats
    /// conventional precompiled sources as enabled, while external sources
    /// remain unselected until their Mod.io state is known.
    pub load_order: Option<Vec<BlobModLoadSetting>>,
    /// `Some(false)` means a load-order object exists but its last read failed.
    /// `None` is deliberately distinct from `Some(false)` to match C# null
    /// semantics in `CurrentLoadOrder?.IsValid`.
    pub load_order_valid: Option<bool>,
    /// The caller resolves XML override policy and active variant pairs. These
    /// flags carry that result without coupling this module to XML/UI services.
    pub xml_override_policy_suppresses_conflict: bool,
    pub xml_has_no_active_variant_pair: bool,
}

/// Conflict decision and source selections. Every index refers to `input.mods`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModFileConflictAnalysis {
    pub participating_sources: Vec<usize>,
    pub normalized_sources: Vec<usize>,
    pub conflict_sources: Vec<usize>,
    pub enabled_sources: Vec<usize>,
    pub scoped_member_sources: Vec<usize>,
    pub enum_conflict_sources: Vec<usize>,
    pub blocked_loose_wrappers: Vec<usize>,
    pub blocked_blob_wrappers: Vec<usize>,
    pub compatible_blob_wrappers: Vec<usize>,
    pub bypassed_loose_sources: Vec<usize>,
    pub body_sources: Vec<usize>,
    pub winning_body: Option<usize>,
    pub display_sources: Vec<usize>,
    pub is_scoped_member: bool,
    pub scoped_member_conflict: bool,
    pub has_conflict: bool,
    pub has_precompiled_priority_conflict: bool,
    pub has_blob_loose_conflict: bool,
    pub has_blocked_loose_wrapper_conflict: bool,
    pub has_wrapper_conflict: bool,
    pub has_multiple_compiled_sources: bool,
}

/// Evaluate `ModFile.HasConflict` and `GetConflictDisplaySources` against one
/// immutable input snapshot. Fingerprint/type errors are returned rather than
/// silently treating malformed compiled metadata as a non-conflict.
pub fn analyze_mod_file_conflicts(
    input: &ModFileConflictInput,
) -> Result<ModFileConflictAnalysis, ScopedScriptMemberError> {
    let participating_sources = participating_sources(input);
    let is_scoped_member = is_scoped_member_path(&input.relative_path);
    let precompiled = build_precompiled_analysis(input);
    let normalized_sources = precompiled.source_indices.clone();
    let conflict_sources = map_source_indices(
        &precompiled.analysis.conflict_sources,
        &normalized_sources,
    );
    let enabled_sources = map_source_indices(
        &precompiled.analysis.enabled_sources,
        &normalized_sources,
    );
    let blocked_loose_wrappers = map_source_indices(
        &precompiled.analysis.blocked_loose_wrappers,
        &normalized_sources,
    );
    let blocked_blob_wrappers = map_source_indices(
        &precompiled.analysis.blocked_blob_wrappers,
        &normalized_sources,
    );
    let compatible_blob_wrappers = map_source_indices(
        &precompiled.analysis.compatible_blob_wrappers,
        &normalized_sources,
    );
    let bypassed_loose_sources = map_source_indices(
        &precompiled.analysis.bypassed_loose_sources,
        &normalized_sources,
    );
    let body_sources = map_source_indices(
        &precompiled.analysis.body_sources,
        &normalized_sources,
    );
    let winning_body = precompiled
        .analysis
        .winning_body
        .and_then(|index| normalized_sources.get(index).copied());

    let scoped_member_sources = enabled_sources
        .iter()
        .copied()
        .filter(|index| {
            let source = &input.mods[*index];
            source.has_precompiled_script_definition()
                || !source.is_loose_script_vanilla_equivalent
        })
        .collect::<Vec<_>>();

    let scoped_member_conflict =
        if is_scoped_member {
            scoped_member_conflict(input, &scoped_member_sources)?
        } else {
            false
        };

    let enum_sources = if input.category == CategoryId::PrecompiledScript
        && is_enum_path(&input.relative_path)
    {
        let enum_file = EnumConflictFile {
            relative_path: input.relative_path.clone(),
            mods: input
                .mods
                .iter()
                .map(|source| EnumConflictSource {
                    name: source.name.clone(),
                    has_precompiled_script_definition: source.has_precompiled_script_definition(),
                    enum_additions: source.enum_additions.clone(),
                })
                .collect(),
            current_load_order: input.load_order.clone(),
        };
        enum_conflict_sources(&enum_file, None)
    } else {
        Vec::new()
    };

    let has_precompiled_priority_conflict = if is_scoped_member {
        scoped_member_conflict
            && scoped_member_sources
                .iter()
                .filter(|index| {
                    input.mods[**index].has_precompiled_script_definition()
                })
                .count()
                > 1
    } else {
        conflict_sources
            .iter()
            .filter(|index| {
                input.mods[**index].has_precompiled_priority_conflict_definition()
            })
            .count()
            > 1
    };

    let has_blob_loose_conflict = if is_scoped_member {
        scoped_member_conflict
            && scoped_member_sources
                .iter()
                .any(|index| !input.mods[*index].has_precompiled_script_definition())
    } else {
        let has_compiled_priority = conflict_sources
            .iter()
            .any(|index| input.mods[*index].has_precompiled_priority_conflict_definition());
        let has_effective_loose_change = conflict_sources.iter().any(|index| {
            let source = &input.mods[*index];
            !source.has_precompiled_script_definition()
                && ((source.has_loose_priority_conflict_definition()
                    && !source.is_loose_script_vanilla_equivalent)
                    || blocked_loose_wrappers.contains(index))
        });
        has_compiled_priority && has_effective_loose_change
    };

    let has_blocked_loose_wrapper_conflict = !blocked_loose_wrappers.is_empty();
    let has_wrapper_conflict =
        has_blocked_loose_wrapper_conflict || !blocked_blob_wrappers.is_empty();
    let has_multiple_compiled_sources = precompiled.analysis.has_multiple_compiled_sources();

    let xml_override_suppressed = input.category == CategoryId::XmlDefinitionOverride
        && input.load_order_valid != Some(false)
        && (input.xml_override_policy_suppresses_conflict
            || input.xml_has_no_active_variant_pair);

    let has_conflict = if xml_override_suppressed {
        false
    } else if input.category != CategoryId::PrecompiledScript {
        input.mods.len() > 1 && participating_sources.len() > 1
    } else if input.mods.len() < 2 {
        false
    } else if is_scoped_member {
        scoped_member_conflict
    } else if is_enum_path(&input.relative_path) {
        enum_sources.len() > 1
    } else {
        has_precompiled_priority_conflict || has_blob_loose_conflict || has_wrapper_conflict
    };

    let display_sources = if input.category != CategoryId::PrecompiledScript {
        participating_sources.clone()
    } else if is_enum_path(&input.relative_path) {
        enum_sources.clone()
    } else if is_scoped_member {
        if scoped_member_conflict {
            scoped_member_sources.clone()
        } else {
            Vec::new()
        }
    } else {
        let include_loose = has_blob_loose_conflict;
        let include_precompiled = include_loose || has_precompiled_priority_conflict;
        let wrapper_conflict = precompiled.analysis.has_wrapper_conflict();
        conflict_sources
            .iter()
            .copied()
            .filter(|index| !compatible_blob_wrappers.contains(index))
            .filter(|index| {
                let source = &input.mods[*index];
                ((include_precompiled || wrapper_conflict)
                    && source.has_precompiled_priority_conflict_definition())
                    || ((include_precompiled || wrapper_conflict)
                        && source
                            .precompiled_script_kinds
                            .contains_any(ScriptSymbolKind::WRAPPED_FUNCTION))
                    || (include_loose
                        && !source.has_precompiled_script_definition()
                        && ((source.has_loose_priority_conflict_definition()
                            && !source.is_loose_script_vanilla_equivalent)
                            || blocked_loose_wrappers.contains(index)))
            })
            .collect()
    };

    Ok(ModFileConflictAnalysis {
        participating_sources,
        normalized_sources,
        conflict_sources,
        enabled_sources,
        scoped_member_sources,
        enum_conflict_sources: enum_sources,
        blocked_loose_wrappers,
        blocked_blob_wrappers,
        compatible_blob_wrappers,
        bypassed_loose_sources,
        body_sources,
        winning_body,
        display_sources,
        is_scoped_member,
        scoped_member_conflict,
        has_conflict,
        has_precompiled_priority_conflict,
        has_blob_loose_conflict,
        has_blocked_loose_wrapper_conflict,
        has_wrapper_conflict,
        has_multiple_compiled_sources,
    })
}

fn map_source_indices(indices: &[usize], normalized_sources: &[usize]) -> Vec<usize> {
    indices
        .iter()
        .filter_map(|index| normalized_sources.get(*index).copied())
        .collect()
}

fn participating_sources(input: &ModFileConflictInput) -> Vec<usize> {
    if input.load_order_valid != Some(true) {
        return (0..input.mods.len()).collect();
    }

    let settings = input.load_order.as_deref().unwrap_or_default();
    input
        .mods
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            let setting = settings
                .iter()
                .find(|setting| ordinal_ignore_case_equal(&setting.mod_name, &source.name));
            let disabled = setting.is_some_and(|setting| {
                setting.state_known
                    && setting.is_enabled == Some(false)
                    && (!source.is_external || setting.is_external)
            });
            (!disabled).then_some(index)
        })
        .collect()
}

fn scoped_member_conflict(
    input: &ModFileConflictInput,
    source_indices: &[usize],
) -> Result<bool, ScopedScriptMemberError> {
    if !source_indices
        .iter()
        .any(|index| input.mods[*index].has_precompiled_script_definition())
        || source_indices.len() <= 1
    {
        return Ok(false);
    }

    if source_indices.iter().any(|index| {
        input.mods[*index]
            .scoped_member
            .as_ref()
            .is_some_and(|member| member.is_annotation)
    }) {
        return Ok(true);
    }

    let mut fingerprints = HashSet::new();
    for index in source_indices {
        let source = &input.mods[*index];
        let fingerprint = match &source.scoped_member {
            Some(member) => member.fingerprint(source.scoped_member_type.as_deref())?,
            None => source.hash.clone().unwrap_or_else(|| source.name.clone()),
        };
        fingerprints.insert(fingerprint);
    }
    Ok(fingerprints.len() > 1)
}

struct BuiltPrecompiledAnalysis {
    source_indices: Vec<usize>,
    analysis: crate::precompiled_conflict_analysis::PrecompiledConflictAnalysis,
}

fn build_precompiled_analysis(input: &ModFileConflictInput) -> BuiltPrecompiledAnalysis {
    let source_indices = normalized_source_indices(&input.mods);
    let sources = source_indices
        .iter()
        .map(|index| {
            let source = &input.mods[*index];
            PrecompiledConflictSource {
                name: source.name.clone(),
                is_external: source.is_external,
                loose_script_kinds: source.loose_script_kinds,
                precompiled_script_kinds: source.precompiled_script_kinds,
                is_loose_script_vanilla_equivalent: source.is_loose_script_vanilla_equivalent,
            }
        })
        .collect::<Vec<_>>();
    let settings = input.load_order.as_deref().unwrap_or_default();
    let order_known = input.load_order_valid != Some(false);
    let analysis = analyze_precompiled_conflicts(&sources, settings, order_known);
    BuiltPrecompiledAnalysis {
        source_indices,
        analysis,
    }
}

/// Match `PrecompiledConflictAnalysis`'s GroupBy(Name, OrdinalIgnoreCase):
/// preserve group order and prefer the first compiled record over loose ones.
fn normalized_source_indices(mods: &[ModFileConflictSource]) -> Vec<usize> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, source) in mods.iter().enumerate() {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| ordinal_ignore_case_equal(&mods[group[0]].name, &source.name))
        {
            group.push(index);
        } else {
            groups.push(vec![index]);
        }
    }

    groups
        .into_iter()
        .filter_map(|group| {
            group
                .iter()
                .copied()
                .find(|index| mods[*index].has_precompiled_script_definition())
                .or_else(|| {
                    group
                        .iter()
                        .copied()
                        .find(|index| mods[*index].has_loose_script_definition())
                })
        })
        .collect()
}

fn is_scoped_member_path(path: &str) -> bool {
    path.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Fields\\"))
        || path
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Defaults\\"))
}

fn is_enum_path(path: &str) -> bool {
    path.get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Enums\\"))
}

fn ordinal_ignore_case_equal(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str) -> ModFileConflictSource {
        ModFileConflictSource::new(name)
    }

    fn setting(
        name: &str,
        enabled: Option<bool>,
        priority: Option<i32>,
        state_known: bool,
    ) -> BlobModLoadSetting {
        BlobModLoadSetting {
            mod_name: name.to_owned(),
            is_enabled: enabled,
            priority,
            is_external: false,
            state_known,
        }
    }

    fn file(
        path: &str,
        category: CategoryId,
        mods: Vec<ModFileConflictSource>,
    ) -> ModFileConflictInput {
        ModFileConflictInput {
            relative_path: path.to_owned(),
            category,
            mods,
            load_order: None,
            load_order_valid: None,
            xml_override_policy_suppresses_conflict: false,
            xml_has_no_active_variant_pair: false,
        }
    }

    fn member(flags: u32, annotation: bool) -> ScopedScriptMember {
        ScopedScriptMember {
            owner: "CActor".to_owned(),
            name: "health".to_owned(),
            type_name: "int".to_owned(),
            flags,
            binding: String::new(),
            value: String::new(),
            is_default: false,
            is_annotation: annotation,
        }
    }

    #[test]
    fn ordinary_conflicts_filter_only_known_disabled_sources() {
        let mut input = file(
            "player.ws",
            CategoryId::Script,
            vec![source("modA"), source("modB")],
        );
        input.load_order_valid = Some(true);
        input.load_order = Some(vec![
            setting("modA", Some(true), Some(1), true),
            setting("modB", Some(false), Some(2), true),
        ]);
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(!result.has_conflict);
        assert_eq!(result.participating_sources, vec![0]);
        assert_eq!(result.display_sources, vec![0]);
    }

    #[test]
    fn invalid_or_missing_load_order_retains_all_ordinary_sources() {
        let mut input = file(
            "player.ws",
            CategoryId::Script,
            vec![source("modA"), source("modB")],
        );
        input.load_order_valid = Some(false);
        input.load_order = Some(vec![setting("modB", Some(false), Some(2), true)]);
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.has_conflict);
        assert_eq!(result.participating_sources, vec![0, 1]);

        input.load_order_valid = None;
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.has_conflict);
        assert_eq!(result.participating_sources, vec![0, 1]);
    }

    #[test]
    fn unknown_disabled_state_does_not_remove_a_source() {
        let mut input = file(
            "player.ws",
            CategoryId::Script,
            vec![source("modA"), source("modB")],
        );
        input.load_order_valid = Some(true);
        input.load_order = Some(vec![setting("modB", Some(false), Some(2), false)]);
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.has_conflict);
        assert_eq!(result.participating_sources, vec![0, 1]);
    }

    #[test]
    fn conventional_disabled_setting_does_not_disable_external_source() {
        let mut external = source("modExternal");
        external.is_external = true;
        let mut input = file(
            "resource.bin",
            CategoryId::FlatNotMergeable,
            vec![external, source("modLocal")],
        );
        input.load_order_valid = Some(true);
        input.load_order = Some(vec![setting("modExternal", Some(false), Some(1), true)]);
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.has_conflict);
        assert_eq!(result.participating_sources, vec![0, 1]);
    }

    #[test]
    fn duplicate_mod_records_prefer_compiled_semantic_source() {
        let mut loose = source("modA");
        loose.loose_script_kinds = ScriptSymbolKind::GLOBAL_FUNCTION;
        let mut compiled = source("MODA");
        compiled.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        let mut other = source("modB");
        other.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        let input = file(
            "Functions\\CActor\\Tick",
            CategoryId::PrecompiledScript,
            vec![loose, compiled, other],
        );
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert_eq!(result.normalized_sources, vec![1, 2]);
        assert_eq!(result.conflict_sources, vec![1, 2]);
        assert!(result.has_precompiled_priority_conflict);
        assert!(result.has_conflict);
    }

    #[test]
    fn compiled_body_and_wrapper_conflicts_select_exact_display_sources() {
        let mut body = source("modBody");
        body.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        let mut loose_wrapper = source("modLoose");
        loose_wrapper.loose_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
        let mut blob_wrapper = source("modBlobWrapper");
        blob_wrapper.precompiled_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
        let mut compatible_wrapper = source("modCompatibleWrapper");
        compatible_wrapper.precompiled_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
        let mut loose_definition = source("modLooseDefinition");
        loose_definition.loose_script_kinds = ScriptSymbolKind::GLOBAL_FUNCTION;

        let mut input = file(
            "Functions\\CActor\\Tick",
            CategoryId::PrecompiledScript,
            vec![body, loose_wrapper, blob_wrapper, compatible_wrapper, loose_definition],
        );
        input.load_order_valid = Some(true);
        input.load_order = Some(vec![
            setting("modBody", Some(true), Some(1), true),
            setting("modLoose", Some(true), Some(2), true),
            setting("modBlobWrapper", Some(true), Some(3), true),
            setting("modCompatibleWrapper", Some(true), Some(0), true),
            setting("modLooseDefinition", Some(true), Some(4), true),
        ]);
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.has_conflict);
        assert!(!result.scoped_member_conflict);
        assert!(result.has_blob_loose_conflict);
        assert!(result.has_wrapper_conflict);
        assert_eq!(result.blocked_loose_wrappers, vec![1]);
        assert_eq!(result.blocked_blob_wrappers, vec![2]);
        assert_eq!(result.compatible_blob_wrappers, vec![3]);
        assert_eq!(result.display_sources, vec![0, 1, 2, 4]);
    }

    #[test]
    fn scoped_member_conflict_uses_typed_fingerprints_and_ignores_vanilla_loose_source() {
        let mut compiled = source("modCompiled");
        compiled.precompiled_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        compiled.scoped_member = Some(member(0x40000, false));
        compiled.scoped_member_type = Some("int".to_owned());
        let mut loose = source("modLoose");
        loose.loose_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        // Equal typed fingerprint with the compiled source: the masked field
        // flags and binding match, so this is not a conflict (C# Fingerprint).
        loose.scoped_member = Some(member(0x40000, false));
        loose.scoped_member_type = Some("int".to_owned());
        let mut vanilla = source("modVanillaEquivalent");
        vanilla.loose_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        vanilla.is_loose_script_vanilla_equivalent = true;
        // A differing fingerprint that must stay out of the comparison because
        // the vanilla-equivalent loose source is excluded from the sources.
        vanilla.scoped_member = Some(member(0x40001, false));
        vanilla.scoped_member_type = Some("int".to_owned());

        let input = file(
            "Fields\\CActor\\health",
            CategoryId::PrecompiledScript,
            vec![compiled, loose, vanilla],
        );
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.is_scoped_member);
        assert!(!result.scoped_member_conflict);
        assert!(!result.has_blob_loose_conflict);
        assert!(!result.has_precompiled_priority_conflict);
        // C# HasConflict defers to ScopedMemberConflict for scoped members.
        assert!(!result.has_conflict);
        assert_eq!(result.scoped_member_sources, vec![0, 1]);
        // C# GetConflictDisplaySources returns no display sources without a
        // scoped-member conflict.
        assert!(result.display_sources.is_empty());
    }

    #[test]
    fn scoped_added_field_annotation_is_a_conflict_even_with_equal_fingerprint() {
        let mut compiled = source("modCompiled");
        compiled.precompiled_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        compiled.scoped_member = Some(member(0x40000, false));
        compiled.scoped_member_type = Some("int".to_owned());
        let mut annotated = source("modAnnotated");
        annotated.loose_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        annotated.scoped_member = Some(member(0x40000, true));
        annotated.scoped_member_type = Some("int".to_owned());
        let input = file(
            "Fields\\CActor\\health",
            CategoryId::PrecompiledScript,
            vec![compiled, annotated],
        );
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.scoped_member_conflict);
        assert_eq!(result.display_sources, vec![0, 1]);
    }

    #[test]
    fn enum_conflict_uses_numeric_name_collisions_and_enabled_settings() {
        let mut first = source("modA");
        first.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
        first.enum_additions = Some(vec![EnumAddition { name: "Light".into(), compiled_value: 1 }]);
        let mut second = source("modB");
        second.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
        second.enum_additions = Some(vec![EnumAddition {
            name: "Heavy".into(),
            compiled_value: 1,
        }]);
        let mut disabled = source("modDisabled");
        disabled.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
        disabled.enum_additions = Some(vec![EnumAddition {
            name: "Other".into(),
            compiled_value: 1,
        }]);
        let mut input = file(
            "Enums\\EArmorStyle",
            CategoryId::PrecompiledScript,
            vec![first, second, disabled],
        );
        input.load_order_valid = Some(true);
        input.load_order = Some(vec![setting("modDisabled", Some(false), None, false)]);
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(result.has_conflict);
        assert!(!result.scoped_member_conflict);
        assert_eq!(result.enum_conflict_sources, vec![0, 1]);
        assert_eq!(result.display_sources, vec![0, 1]);
    }

    #[test]
    fn enum_members_with_different_values_do_not_conflict() {
        let mut first = source("modA");
        first.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
        first.enum_additions = Some(vec![EnumAddition { name: "Light".into(), compiled_value: 1 }]);
        let mut second = source("modB");
        second.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
        second.enum_additions = Some(vec![EnumAddition {
            name: "Heavy".into(),
            compiled_value: 2,
        }]);
        let input = file(
            "Enums\\EArmorStyle",
            CategoryId::PrecompiledScript,
            vec![first, second],
        );
        let result = analyze_mod_file_conflicts(&input).unwrap();
        assert!(!result.has_conflict);
        assert!(result.display_sources.is_empty());
    }

    #[test]
    fn xml_override_suppression_is_ignored_when_load_order_is_invalid() {
        let mut input = file(
            "items.xml",
            CategoryId::XmlDefinitionOverride,
            vec![source("modA"), source("modB")],
        );
        input.xml_override_policy_suppresses_conflict = true;
        input.load_order_valid = Some(false);
        assert!(analyze_mod_file_conflicts(&input).unwrap().has_conflict);
        input.load_order_valid = Some(true);
        assert!(!analyze_mod_file_conflicts(&input).unwrap().has_conflict);

        input.xml_override_policy_suppresses_conflict = false;
        input.xml_has_no_active_variant_pair = true;
        assert!(!analyze_mod_file_conflicts(&input).unwrap().has_conflict);
    }

    #[test]
    fn malformed_scoped_member_type_is_not_silently_treated_as_equal() {
        let mut first = source("modCompiled");
        first.precompiled_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        let mut malformed = member(0x40000, false);
        // C# uses the member's own type when it is non-empty; the inherited
        // per-source type is only a fallback.
        malformed.type_name = "map:2,1,Int32,String".to_owned();
        first.scoped_member = Some(malformed);
        first.scoped_member_type = Some("map:2,1,Int32,String".to_owned());
        let mut second = source("modLoose");
        second.loose_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
        second.scoped_member = Some(member(0x40001, false));
        second.scoped_member_type = Some("int".to_owned());
        let input = file(
            "Fields\\CActor\\health",
            CategoryId::PrecompiledScript,
            vec![first, second],
        );
        assert!(analyze_mod_file_conflicts(&input).is_err());
    }
}
