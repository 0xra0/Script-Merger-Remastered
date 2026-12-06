//! XML override winner and pairwise equipment-rule resolution.
//!
//! This module ports the settings-based policy methods from
//! `LoadOrder/CustomLoadOrder.cs`: `ResolveXmlOverridePolicyForSettings`,
//! `ResolveXmlVariantCompetitionsForSettings`,
//! `CompareXmlOverrideSourcesForSettings`, and their item-policy helpers.
//! It operates on the source projection produced by the XML analyzer; XML
//! parsing and filesystem discovery remain separate concerns.

use crate::mod_file_categories::CategoryId;
use crate::xml_definition_order_diagnostics::{
    compare_xml_sources, enabled_sources, find_setting, has_known_state,
    resolve_item_parameter_policies, resolve_single_source, source_is_external,
    XmlDefinitionOrderInput, XmlDefinitionOrderLoadSetting, XmlDefinitionOrderOutcome,
    XmlDefinitionOrderResolution, XmlDefinitionOrderSource,
};
use std::cmp::Ordering;

/// The kind of relationship between two competing XML variant records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XmlVariantInteraction {
    EquipmentRules,
    ItemLists,
    ExtensionOverItem,
}

/// A pair of variant sources whose rules may interact.
///
/// `conditions_known` is retained because it is part of the C# analyzer's
/// record contract. The C# load-order resolver currently does not branch on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlVariantCompetition {
    pub left_mod: String,
    pub right_mod: String,
    pub conditions_known: bool,
    pub interaction: XmlVariantInteraction,
}

/// The load-order result for one variant competition pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlVariantResolution {
    pub left: String,
    pub right: String,
    pub winner: Option<String>,
    pub fixed_order: bool,
    pub interaction: XmlVariantInteraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VariantPairIndices {
    left: usize,
    right: usize,
    winner: Option<usize>,
    fixed_order: bool,
    interaction: XmlVariantInteraction,
}

/// Resolve a whole XML conflict using the captured load-order settings.
///
/// `None` represents the C# null-conflict case and returns `Unresolved`.
/// Ordinary XML files use runtime order. XML definition overrides additionally
/// apply item `default`/`extend` policies and pairwise equipment-variant rules.
pub fn resolve_xml_override_policy(
    input: Option<&XmlDefinitionOrderInput>,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> XmlDefinitionOrderResolution {
    let Some(input) = input else {
        return XmlDefinitionOrderResolution::unresolved();
    };

    let enabled = match enabled_sources(input, settings) {
        Some(values) => values,
        None => return XmlDefinitionOrderResolution::unresolved(),
    };

    match enabled.len() {
        0 => {
            return XmlDefinitionOrderResolution::new(
                true,
                None,
                XmlDefinitionOrderOutcome::NoEnabledSource,
                None,
                None,
            );
        }
        1 => return resolve_single_source(input, enabled[0]),
        _ => {}
    }

    let is_definition = input.category == CategoryId::XmlDefinitionOverride;
    if is_definition && input.mods[enabled[0]].xml_override_info.parameter == "variants" {
        return resolve_variant_winner(input, settings);
    }

    let mut priority_order = enabled.clone();
    priority_order.sort_by(|left, right| {
        compare_xml_sources(settings, &input.mods[*left], &input.mods[*right])
    });

    // An external source makes an equal comparison genuinely ambiguous.
    if enabled
        .iter()
        .any(|index| is_external(&input.mods[*index], settings))
        && priority_order.iter().skip(1).any(|index| {
            compare_xml_sources(
                settings,
                &input.mods[priority_order[0]],
                &input.mods[*index],
            ) == Ordering::Equal
        })
    {
        return XmlDefinitionOrderResolution::unresolved();
    }

    if !is_definition {
        return XmlDefinitionOrderResolution::new(
            true,
            Some(input.mods[priority_order[0]].name.clone()),
            XmlDefinitionOrderOutcome::RuntimeOrder,
            None,
            None,
        );
    }

    // This helper implements the comparable item-parameter/default/extend
    // branch, including external-source and vanilla-definition safeguards.
    resolve_item_parameter_policies(input, &enabled, settings)
}

/// Resolve every pair in the analyzer's captured variant-competition list.
///
/// Returns `None` when the analyzer did not supply pair data or when a pair
/// references a source absent from the conflict. Disabled pairs are omitted.
pub fn resolve_xml_variant_competitions(
    input: Option<&XmlDefinitionOrderInput>,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> Option<Vec<XmlVariantResolution>> {
    let input = input?;
    let pairs = resolve_variant_pair_indices(Some(input), settings)?;
    let sources = &input.mods;
    Some(
        pairs
            .into_iter()
            .map(|pair| XmlVariantResolution {
                left: sources[pair.left].name.clone(),
                right: sources[pair.right].name.clone(),
                winner: pair.winner.map(|index| sources[index].name.clone()),
                fixed_order: pair.fixed_order,
                interaction: pair.interaction,
            })
            .collect(),
    )
}

/// Match `CompareXmlOverrideSourcesForSettings`.
///
/// A negative result means `left` wins. Conventional DLC ordering is reverse
/// ordinal-invariant alphabetical order of the internal runtime names, with
/// source name as the tie-breaker. External sources use lower numeric priority.
pub fn compare_xml_override_sources(
    settings: &[XmlDefinitionOrderLoadSetting],
    left: &XmlDefinitionOrderSource,
    right: &XmlDefinitionOrderSource,
) -> Ordering {
    compare_xml_sources(settings, left, right)
}

fn resolve_variant_winner(
    input: &XmlDefinitionOrderInput,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> XmlDefinitionOrderResolution {
    let Some(pairs) = resolve_variant_pair_indices(Some(input), settings) else {
        return XmlDefinitionOrderResolution::unresolved();
    };
    if pairs.iter().any(|pair| pair.winner.is_none()) {
        return XmlDefinitionOrderResolution::unresolved();
    }

    // C# uses FileHash reference identity in Distinct/SingleOrDefault. Indices
    // preserve that identity even if two source records happen to share a name.
    let mut participants = Vec::new();
    for pair in &pairs {
        for index in [pair.left, pair.right] {
            if !participants.contains(&index) {
                participants.push(index);
            }
        }
    }

    let candidates: Vec<usize> = participants
        .iter()
        .copied()
        .filter(|candidate| {
            participants.iter().all(|other| {
                candidate == other
                    || pairs.iter().any(|pair| {
                        pair.winner == Some(*candidate)
                            && (pair.left == *other || pair.right == *other)
                    })
            })
        })
        .collect();

    let winner = (candidates.len() == 1).then(|| input.mods[candidates[0]].name.clone());
    XmlDefinitionOrderResolution::new(
        true,
        winner,
        XmlDefinitionOrderOutcome::EquipmentVariants,
        None,
        None,
    )
}

fn resolve_variant_pair_indices(
    input: Option<&XmlDefinitionOrderInput>,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> Option<Vec<VariantPairIndices>> {
    let input = input?;
    let competitions = input
        .mods
        .first()?
        .xml_override_info
        .variant_competitions
        .as_ref()?;

    let external = |index: usize| is_external(&input.mods[index], settings);
    let known = |index: usize| {
        find_setting(settings, &input.mods[index].name)
            .map(has_known_state)
            .unwrap_or_else(|| !external(index))
    };

    // Item-owned appearance lists are resolved first; extension rules are
    // considered only against the item list the game will actually use.
    let item_sources: Vec<usize> = input
        .mods
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            let is_item =
                source.xml_override_info.variant_definition_type.as_deref() == Some("item");
            let disabled = find_setting(settings, &source.name)
                .is_some_and(|setting| setting.state_known && setting.is_enabled == Some(false));
            (is_item && !disabled).then_some(index)
        })
        .collect();
    let item_list = resolve_item_variant_list(input, &item_sources, settings);

    let mut results = Vec::new();
    for pair in competitions {
        let left = input
            .mods
            .iter()
            .position(|source| ordinal_ignore_case_eq(&source.name, &pair.left_mod))?;
        let right = input
            .mods
            .iter()
            .position(|source| ordinal_ignore_case_eq(&source.name, &pair.right_mod))?;

        let left_disabled = find_setting(settings, &input.mods[left].name)
            .is_some_and(|setting| setting.state_known && setting.is_enabled == Some(false));
        let right_disabled = find_setting(settings, &input.mods[right].name)
            .is_some_and(|setting| setting.state_known && setting.is_enabled == Some(false));
        if left_disabled || right_disabled {
            continue;
        }

        match pair.interaction {
            XmlVariantInteraction::ItemLists => {
                let winner = if item_list.resolved {
                    item_list.winner.as_deref().and_then(|winner_name| {
                        item_sources.iter().copied().find(|index| {
                            ordinal_ignore_case_eq(&input.mods[*index].name, winner_name)
                        })
                    })
                } else {
                    None
                };

                // If another source or the vanilla list wins, this pair is not
                // an active competition in the game.
                if item_list.resolved && winner != Some(left) && winner != Some(right) {
                    continue;
                }

                results.push(VariantPairIndices {
                    left,
                    right,
                    winner,
                    fixed_order: !external(left) && !external(right),
                    interaction: pair.interaction,
                });
            }
            XmlVariantInteraction::ExtensionOverItem => {
                let item = if input.mods[left]
                    .xml_override_info
                    .variant_definition_type
                    .as_deref()
                    == Some("item")
                {
                    left
                } else {
                    right
                };
                let extension = if item == left { right } else { left };

                if item_list.resolved
                    && !item_list.winner.as_deref().is_some_and(|winner| {
                        ordinal_ignore_case_eq(&input.mods[item].name, winner)
                    })
                {
                    continue;
                }

                let is_known = item_list.resolved
                    && known(item)
                    && known(extension)
                    && !external(item)
                    && !external(extension);
                results.push(VariantPairIndices {
                    left,
                    right,
                    winner: is_known.then_some(extension),
                    fixed_order: false,
                    interaction: pair.interaction,
                });
            }
            XmlVariantInteraction::EquipmentRules => {
                let fixed_order = !external(left) && !external(right);
                let known_order = known(left)
                    && known(right)
                    && (!fixed_order
                        || !ordinal_ignore_case_eq(
                            input.mods[left]
                                .runtime_order_name
                                .as_deref()
                                .unwrap_or(&input.mods[left].name),
                            input.mods[right]
                                .runtime_order_name
                                .as_deref()
                                .unwrap_or(&input.mods[right].name),
                        ));
                let comparison = if known_order {
                    compare_xml_sources(settings, &input.mods[left], &input.mods[right])
                } else {
                    Ordering::Equal
                };
                let winner = match comparison {
                    Ordering::Less => Some(left),
                    Ordering::Greater => Some(right),
                    Ordering::Equal => None,
                };
                results.push(VariantPairIndices {
                    left,
                    right,
                    winner,
                    fixed_order,
                    interaction: pair.interaction,
                });
            }
        }
    }

    Some(results)
}

fn resolve_item_variant_list(
    input: &XmlDefinitionOrderInput,
    source_indices: &[usize],
    settings: &[XmlDefinitionOrderLoadSetting],
) -> XmlDefinitionOrderResolution {
    if source_indices.is_empty() {
        return XmlDefinitionOrderResolution::unresolved();
    }

    let mut enabled = Vec::new();
    for index in source_indices {
        let source = &input.mods[*index];
        let setting = find_setting(settings, &source.name);
        match setting {
            None if source_is_external(source) => {
                return XmlDefinitionOrderResolution::unresolved();
            }
            None => enabled.push(*index),
            Some(setting) if !has_known_state(setting) => {
                return XmlDefinitionOrderResolution::unresolved();
            }
            Some(setting) if setting.is_enabled == Some(true) => enabled.push(*index),
            Some(_) => {}
        }
    }

    match enabled.len() {
        0 => XmlDefinitionOrderResolution::unresolved(),
        1 => resolve_single_source(input, enabled[0]),
        _ => resolve_item_parameter_policies(input, &enabled, settings),
    }
}

fn is_external(
    source: &XmlDefinitionOrderSource,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> bool {
    source_is_external(source)
        || find_setting(settings, &source.name).is_some_and(|setting| setting.is_external)
}

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    ordinal_ignore_case_key(left) == ordinal_ignore_case_key(right)
}

fn ordinal_ignore_case_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut uppercase = character.to_uppercase();
            let first = uppercase.next().unwrap_or(character);
            if uppercase.next().is_none() {
                first
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml_definition_order_diagnostics::{
        XmlDefinitionOrderSource, XmlDefinitionOrderTooltipInfo,
    };
    use crate::xml_equipment_variant_analysis::XmlOverrideDefinitionKey;

    fn info(
        parameter: &str,
        policy: &str,
        vanilla: Option<bool>,
        variant_type: Option<&str>,
    ) -> XmlDefinitionOrderTooltipInfo {
        XmlDefinitionOrderTooltipInfo {
            key: XmlOverrideDefinitionKey {
                context: "Normal".to_owned(),
                container: "items".to_owned(),
                definition_type: "item".to_owned(),
                identity: "sword".to_owned(),
            },
            parameter: parameter.to_owned(),
            value: String::new(),
            is_whole_definition_conflict: false,
            policies: vec![policy.to_owned()],
            has_vanilla_definition: vanilla,
            definition_source_count: 0,
            declaration_count: 1,
            variant_definition_type: variant_type.map(str::to_owned),
            variant_competitions: None,
        }
    }

    fn source(
        name: &str,
        runtime: &str,
        policy: &str,
        vanilla: Option<bool>,
        variant_type: Option<&str>,
    ) -> XmlDefinitionOrderSource {
        XmlDefinitionOrderSource {
            name: name.to_owned(),
            runtime_order_name: Some(runtime.to_owned()),
            source_directory: None,
            origin: None,
            mod_io_id: 0,
            xml_override_info: info("@damage", policy, vanilla, variant_type),
        }
    }

    fn input(category: CategoryId, mods: Vec<XmlDefinitionOrderSource>) -> XmlDefinitionOrderInput {
        XmlDefinitionOrderInput {
            relative_path: "Normal\\items\\item\\sword".to_owned(),
            category,
            mods,
        }
    }

    fn setting(name: &str, enabled: Option<bool>) -> XmlDefinitionOrderLoadSetting {
        XmlDefinitionOrderLoadSetting::new(name, enabled)
    }

    #[test]
    fn null_conflict_is_unresolved() {
        assert!(!resolve_xml_override_policy(None, &[]).resolved);
    }

    #[test]
    fn no_enabled_sources_is_a_resolved_empty_result() {
        let file = input(CategoryId::Xml, vec![source("A", "a", "", None, None)]);
        let result = resolve_xml_override_policy(Some(&file), &[setting("A", Some(false))]);
        assert!(result.resolved);
        assert_eq!(result.outcome, XmlDefinitionOrderOutcome::NoEnabledSource);
        assert_eq!(result.winner, None);
    }

    #[test]
    fn unknown_setting_state_is_not_guessed() {
        let file = input(CategoryId::Xml, vec![source("A", "a", "", None, None)]);
        let mut state = setting("A", Some(true));
        state.state_known = false;
        assert!(!resolve_xml_override_policy(Some(&file), &[state]).resolved);
    }

    #[test]
    fn external_source_without_a_setting_is_unresolved() {
        let mut external = source("External", "external", "", None, None);
        external.source_directory = Some("/mods/external".to_owned());
        let file = input(
            CategoryId::Xml,
            vec![external, source("A", "a", "", None, None)],
        );
        assert!(!resolve_xml_override_policy(Some(&file), &[]).resolved);
    }

    #[test]
    fn ordinary_xml_uses_reverse_runtime_name_order() {
        let file = input(
            CategoryId::Xml,
            vec![
                source("A", "dlc_a", "", None, None),
                source("Z", "dlc_z", "", None, None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(result.outcome, XmlDefinitionOrderOutcome::RuntimeOrder);
        assert_eq!(result.winner.as_deref(), Some("Z"));
    }

    #[test]
    fn external_source_precedes_conventional_source() {
        let mut external = source("External", "external", "", None, None);
        external.source_directory = Some("/mods/external".to_owned());
        let file = input(
            CategoryId::Xml,
            vec![source("A", "dlc_z", "", None, None), external],
        );
        let result = resolve_xml_override_policy(Some(&file), &[setting("External", Some(true))]);
        assert_eq!(result.winner.as_deref(), Some("External"));
    }

    #[test]
    fn tied_external_priorities_make_the_winner_unresolved() {
        let mut left = source("ExternalA", "a", "", None, None);
        left.source_directory = Some("/mods/a".to_owned());
        let mut right = source("ExternalB", "b", "", None, None);
        right.source_directory = Some("/mods/b".to_owned());
        let file = input(CategoryId::Xml, vec![left, right]);
        let mut a = setting("ExternalA", Some(true));
        let mut b = setting("ExternalB", Some(true));
        a.is_external = true;
        b.is_external = true;
        a.priority = Some(10);
        b.priority = Some(10);
        assert!(!resolve_xml_override_policy(Some(&file), &[a, b]).resolved);
    }

    #[test]
    fn single_source_default_retains_vanilla_definition() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![source("A", "a", "default", Some(true), None)],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(
            result.outcome,
            XmlDefinitionOrderOutcome::VanillaDefaultRetained
        );
        assert_eq!(result.winner, None);
    }

    #[test]
    fn single_source_extension_extends_vanilla_definition() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![source("A", "a", "extend", Some(true), None)],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(
            result.outcome,
            XmlDefinitionOrderOutcome::ExistingDefinitionExtended
        );
        assert_eq!(result.winner.as_deref(), Some("A"));
    }

    #[test]
    fn single_extension_detects_disabled_default_definition() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("Extension", "dlc_a", "extend", Some(false), None),
                source("Default", "dlc_z", "default", Some(false), None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[setting("Default", Some(false))]);
        assert_eq!(
            result.outcome,
            XmlDefinitionOrderOutcome::DisabledDefaultDefinition
        );
        assert_eq!(result.extension_source.as_deref(), Some("Extension"));
        assert_eq!(result.default_source.as_deref(), Some("Default"));
    }

    #[test]
    fn conventional_default_then_extend_is_resolved() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("Extension", "dlc_z", "extend", Some(false), None),
                source("Default", "dlc_a", "default", Some(false), None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(result.outcome, XmlDefinitionOrderOutcome::Extended);
        assert_eq!(result.winner.as_deref(), Some("Extension"));
    }

    #[test]
    fn conventional_extend_before_default_is_unresolved_order_warning() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("Extension", "dlc_a", "extend", Some(false), None),
                source("Default", "dlc_z", "default", Some(false), None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert!(!result.resolved);
        assert_eq!(
            result.outcome,
            XmlDefinitionOrderOutcome::ExtensionBeforeDefault
        );
    }

    #[test]
    fn all_extend_sources_use_runtime_order() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("A", "dlc_a", "extend", Some(false), None),
                source("Z", "dlc_z", "extend", Some(false), None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(result.outcome, XmlDefinitionOrderOutcome::Extended);
        assert_eq!(result.winner.as_deref(), Some("A"));
    }

    #[test]
    fn all_default_sources_retain_vanilla_when_present() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("A", "dlc_a", "default", Some(true), None),
                source("Z", "dlc_z", "default", Some(false), None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(
            result.outcome,
            XmlDefinitionOrderOutcome::VanillaDefaultRetained
        );
        assert_eq!(result.winner, None);
    }

    #[test]
    fn all_default_sources_choose_first_registration_without_vanilla() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("A", "dlc_a", "default", Some(false), None),
                source("Z", "dlc_z", "default", Some(false), None),
            ],
        );
        let result = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(result.outcome, XmlDefinitionOrderOutcome::DefaultRetained);
        assert_eq!(result.winner.as_deref(), Some("A"));
    }

    #[test]
    fn mismatched_definition_source_count_is_unresolved() {
        let mut left = source("A", "dlc_a", "default", Some(false), None);
        let mut right = source("Z", "dlc_z", "extend", Some(false), None);
        left.xml_override_info.definition_source_count = 3;
        right.xml_override_info.definition_source_count = 3;
        let file = input(CategoryId::XmlDefinitionOverride, vec![left, right]);
        assert!(!resolve_xml_override_policy(Some(&file), &[]).resolved);
    }

    #[test]
    fn duplicate_runtime_names_are_unresolved_for_item_policies() {
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("A", "same", "default", Some(false), None),
                source("Z", "same", "extend", Some(false), None),
            ],
        );
        assert!(!resolve_xml_override_policy(Some(&file), &[]).resolved);
    }

    #[test]
    fn external_mixed_item_policies_are_unresolved() {
        let mut external = source("External", "external", "extend", Some(false), None);
        external.source_directory = Some("/mods/external".to_owned());
        let file = input(
            CategoryId::XmlDefinitionOverride,
            vec![
                source("Default", "dlc_a", "default", Some(false), None),
                external,
            ],
        );
        let mut setting = setting("External", Some(true));
        setting.is_external = true;
        setting.priority = Some(1);
        assert!(!resolve_xml_override_policy(Some(&file), &[setting]).resolved);
    }

    fn with_competitions(
        mut mods: Vec<XmlDefinitionOrderSource>,
        pairs: Vec<XmlVariantCompetition>,
    ) -> XmlDefinitionOrderInput {
        mods[0].xml_override_info.parameter = "variants".to_owned();
        mods[0].xml_override_info.variant_competitions = Some(pairs);
        for source in mods.iter_mut().skip(1) {
            source.xml_override_info.parameter = "variants".to_owned();
        }
        input(CategoryId::XmlDefinitionOverride, mods)
    }

    #[test]
    fn equipment_rule_pair_uses_known_dlc_order() {
        let file = with_competitions(
            vec![
                source("A", "dlc_a", "extend", Some(false), Some("item_extension")),
                source("Z", "dlc_z", "extend", Some(false), Some("item_extension")),
            ],
            vec![XmlVariantCompetition {
                left_mod: "A".to_owned(),
                right_mod: "Z".to_owned(),
                conditions_known: true,
                interaction: XmlVariantInteraction::EquipmentRules,
            }],
        );
        let pairs = resolve_xml_variant_competitions(Some(&file), &[]).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].winner.as_deref(), Some("Z"));
        assert!(pairs[0].fixed_order);
        let winner = resolve_xml_override_policy(Some(&file), &[]);
        assert_eq!(winner.outcome, XmlDefinitionOrderOutcome::EquipmentVariants);
        assert_eq!(winner.winner.as_deref(), Some("Z"));
    }

    #[test]
    fn equal_runtime_names_leave_equipment_pair_undetermined() {
        let file = with_competitions(
            vec![
                source("A", "same", "extend", Some(false), Some("item_extension")),
                source("B", "SAME", "extend", Some(false), Some("item_extension")),
            ],
            vec![XmlVariantCompetition {
                left_mod: "A".to_owned(),
                right_mod: "B".to_owned(),
                conditions_known: true,
                interaction: XmlVariantInteraction::EquipmentRules,
            }],
        );
        let pairs = resolve_xml_variant_competitions(Some(&file), &[]).unwrap();
        assert_eq!(pairs[0].winner, None);
        assert!(!resolve_xml_override_policy(Some(&file), &[]).resolved);
    }

    #[test]
    fn disabled_variant_pair_is_omitted() {
        let file = with_competitions(
            vec![
                source("A", "dlc_a", "extend", Some(false), Some("item_extension")),
                source("B", "dlc_b", "extend", Some(false), Some("item_extension")),
            ],
            vec![XmlVariantCompetition {
                left_mod: "A".to_owned(),
                right_mod: "B".to_owned(),
                conditions_known: true,
                interaction: XmlVariantInteraction::EquipmentRules,
            }],
        );
        let settings = [setting("A", Some(false)), setting("B", Some(true))];
        assert!(resolve_xml_variant_competitions(Some(&file), &settings)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn missing_competition_source_returns_none() {
        let file = with_competitions(
            vec![source(
                "A",
                "dlc_a",
                "extend",
                Some(false),
                Some("item_extension"),
            )],
            vec![XmlVariantCompetition {
                left_mod: "A".to_owned(),
                right_mod: "Missing".to_owned(),
                conditions_known: true,
                interaction: XmlVariantInteraction::EquipmentRules,
            }],
        );
        assert!(resolve_xml_variant_competitions(Some(&file), &[]).is_none());
    }

    #[test]
    fn extension_over_item_pair_prefers_extension_when_item_list_is_known() {
        let mut item = source("Item", "dlc_a", "extend", Some(false), Some("item"));
        let mut extension = source(
            "Extension",
            "dlc_z",
            "extend",
            Some(false),
            Some("item_extension"),
        );
        item.xml_override_info.parameter = "variants".to_owned();
        extension.xml_override_info.parameter = "variants".to_owned();
        item.xml_override_info.variant_competitions = Some(vec![XmlVariantCompetition {
            left_mod: "Item".to_owned(),
            right_mod: "Extension".to_owned(),
            conditions_known: true,
            interaction: XmlVariantInteraction::ExtensionOverItem,
        }]);
        let file = input(CategoryId::XmlDefinitionOverride, vec![item, extension]);
        let pairs = resolve_xml_variant_competitions(Some(&file), &[]).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].winner.as_deref(), Some("Extension"));
        assert!(!pairs[0].fixed_order);
    }

    #[test]
    fn variant_item_list_pair_uses_resolved_item_list_winner() {
        let mut left = source("ItemA", "dlc_a", "default", Some(false), Some("item"));
        let mut right = source("ItemB", "dlc_z", "default", Some(false), Some("item"));
        // C# AreComparableItemParameters requires every source to carry the
        // same parameter key before the item list can be resolved.
        left.xml_override_info.parameter = "variants".to_owned();
        right.xml_override_info.parameter = "variants".to_owned();
        left.xml_override_info.variant_competitions = Some(vec![XmlVariantCompetition {
            left_mod: "ItemA".to_owned(),
            right_mod: "ItemB".to_owned(),
            conditions_known: true,
            interaction: XmlVariantInteraction::ItemLists,
        }]);
        let file = input(CategoryId::XmlDefinitionOverride, vec![left, right]);
        let pairs = resolve_xml_variant_competitions(Some(&file), &[]).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].winner.as_deref(), Some("ItemA"));
    }

    #[test]
    fn pair_list_absence_is_distinct_from_empty_pair_list() {
        let no_pairs = input(
            CategoryId::XmlDefinitionOverride,
            vec![source(
                "A",
                "a",
                "extend",
                Some(false),
                Some("item_extension"),
            )],
        );
        assert!(resolve_xml_variant_competitions(Some(&no_pairs), &[]).is_none());

        let empty = with_competitions(
            vec![source(
                "A",
                "a",
                "extend",
                Some(false),
                Some("item_extension"),
            )],
            Vec::new(),
        );
        assert_eq!(
            resolve_xml_variant_competitions(Some(&empty), &[]),
            Some(Vec::new())
        );
        let result = resolve_xml_override_policy(Some(&empty), &[]);
        // A single enabled source resolves through the C# single-source path;
        // the variant-winner path only runs for multiple enabled sources.
        assert!(result.resolved);
        assert_eq!(result.outcome, XmlDefinitionOrderOutcome::SingleSource);
        assert_eq!(result.winner.as_deref(), Some("A"));
    }

    #[test]
    fn external_equipment_sources_use_priority_when_both_known() {
        let mut a = source(
            "ExternalA",
            "a",
            "extend",
            Some(false),
            Some("item_extension"),
        );
        let mut b = source(
            "ExternalB",
            "b",
            "extend",
            Some(false),
            Some("item_extension"),
        );
        a.source_directory = Some("/external/a".to_owned());
        b.source_directory = Some("/external/b".to_owned());
        a.xml_override_info.parameter = "variants".to_owned();
        a.xml_override_info.variant_competitions = Some(vec![XmlVariantCompetition {
            left_mod: "ExternalA".to_owned(),
            right_mod: "ExternalB".to_owned(),
            conditions_known: false,
            interaction: XmlVariantInteraction::EquipmentRules,
        }]);
        let file = input(CategoryId::XmlDefinitionOverride, vec![a, b]);
        let mut settings = vec![
            setting("ExternalA", Some(true)),
            setting("ExternalB", Some(true)),
        ];
        settings[0].is_external = true;
        settings[1].is_external = true;
        settings[0].priority = Some(2);
        settings[1].priority = Some(1);
        let pair = resolve_xml_variant_competitions(Some(&file), &settings).unwrap();
        assert_eq!(pair[0].winner.as_deref(), Some("ExternalB"));
        assert!(!pair[0].fixed_order);
    }

    #[test]
    fn unknown_external_equipment_state_does_not_guess_winner() {
        let mut a = source(
            "ExternalA",
            "a",
            "extend",
            Some(false),
            Some("item_extension"),
        );
        let mut b = source(
            "ExternalB",
            "b",
            "extend",
            Some(false),
            Some("item_extension"),
        );
        a.source_directory = Some("/external/a".to_owned());
        b.source_directory = Some("/external/b".to_owned());
        a.xml_override_info.parameter = "variants".to_owned();
        a.xml_override_info.variant_competitions = Some(vec![XmlVariantCompetition {
            left_mod: "ExternalA".to_owned(),
            right_mod: "ExternalB".to_owned(),
            conditions_known: true,
            interaction: XmlVariantInteraction::EquipmentRules,
        }]);
        let file = input(CategoryId::XmlDefinitionOverride, vec![a, b]);
        let mut setting_a = setting("ExternalA", Some(true));
        setting_a.is_external = true;
        let mut setting_b = setting("ExternalB", Some(true));
        setting_b.is_external = true;
        setting_b.state_known = false;
        let pairs = resolve_xml_variant_competitions(Some(&file), &[setting_a, setting_b]).unwrap();
        assert_eq!(pairs[0].winner, None);
    }
}
