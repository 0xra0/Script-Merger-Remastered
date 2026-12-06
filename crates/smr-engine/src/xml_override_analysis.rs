//! Cross-mod XML override conflict analysis from
//! `FileIndex/XmlOverrideConflictAnalyzer.cs::Analyze` and `AnalyzeVariants`.
//!
//! Resource decoding and per-mod declaration aggregation are deliberately
//! separate stages. This module consumes parsed declarations, builds the same
//! conflict rows as the C# analyzer, and preserves the source order used for
//! each row before applying the final stable display-path sort.

use crate::xml_equipment_variant_analysis::{
    compete, item_categories, XmlEquipmentVariants, XmlItemCategories, XmlOverrideDefinition,
    XmlOverrideDefinitionKey, XmlOverrideSource,
};
use crate::xml_override_aggregation::{
    aggregate_xml_override_sources, AggregatedXmlOverrideDefinition,
};
use crate::xml_override_policy::{XmlVariantCompetition, XmlVariantInteraction};

/// One source participating in a cross-mod XML conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideConflictSource {
    pub source: XmlOverrideSource,
    pub conflict_mode: String,
    pub value: String,
    pub resource_paths: Vec<String>,
    pub conflict_modes: Vec<String>,
    pub equipment_variants: Option<XmlEquipmentVariants>,
    pub declaration_count: usize,
    pub variant_definition_type: Option<String>,
}

impl XmlOverrideConflictSource {
    fn from_aggregated(source: &AggregatedXmlOverrideDefinition, value: &str) -> Self {
        Self {
            source: source.source.clone(),
            conflict_mode: source.conflict_mode.clone(),
            value: value.to_owned(),
            resource_paths: source.resource_paths.clone(),
            conflict_modes: source.conflict_modes.clone(),
            equipment_variants: source.equipment_variants.clone(),
            declaration_count: source.declaration_count,
            variant_definition_type: source.variant_definition_type.clone(),
        }
    }
}

/// A complete conflict row emitted by the XML override analyzer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideConflict {
    pub key: XmlOverrideDefinitionKey,
    pub parameter: String,
    pub is_whole_definition_replacement: bool,
    pub sources: Vec<XmlOverrideConflictSource>,
    pub variant_competitions: Option<Vec<XmlVariantCompetition>>,
}

impl XmlOverrideConflict {
    /// Match `XmlOverrideConflict.DisplayPath` from the C# record.
    pub fn display_path(&self) -> String {
        let parameter = if self.is_whole_definition_replacement {
            "[replace]"
        } else {
            self.parameter.trim_start_matches('@')
        };
        format!(
            "{}\\{}\\{} \"{}\"\\{}",
            self.key.context,
            self.key.container,
            self.key.definition_type,
            self.key.identity,
            parameter
        )
    }
}

/// Analyze parsed XML declarations across mods.
///
/// This is the source-level counterpart of the C# `Analyze` method. Vanilla
/// item categories are optional and are used only to decide whether two
/// equipment-rule conditions can occupy the same single-slot category.
pub fn analyze_xml_override_definitions(
    definitions: &[XmlOverrideDefinition],
    vanilla_item_categories: Option<&XmlItemCategories>,
) -> Vec<XmlOverrideConflict> {
    let categories = item_categories(definitions, vanilla_item_categories);
    let mut conflicts = Vec::new();

    for group in group_by_definition_key(definitions) {
        let Some(key) = group.first().map(|definition| definition.key.clone()) else {
            continue;
        };
        let sources = aggregate_xml_override_sources(&group);
        if sources.len() < 2 {
            continue;
        }

        if ordinal_ignore_case_eq(&key.definition_type, "card")
            || sources.iter().any(|source| source.is_replace)
        {
            conflicts.push(XmlOverrideConflict {
                key,
                parameter: "[replace]".to_owned(),
                is_whole_definition_replacement: true,
                sources: sources
                    .iter()
                    .map(|source| {
                        XmlOverrideConflictSource::from_aggregated(source, "whole definition")
                    })
                    .collect(),
                variant_competitions: None,
            });
            continue;
        }

        let mut parameters = Vec::<String>::new();
        for source in &sources {
            for (parameter, _) in source.parameters.iter() {
                if !parameters
                    .iter()
                    .any(|existing| ordinal_ignore_case_eq(existing, parameter))
                {
                    parameters.push(parameter.to_owned());
                }
            }
        }
        // LINQ OrderBy(StringComparer.OrdinalIgnoreCase) is stable: ties retain
        // the first-seen parameter spelling/order.
        parameters.sort_by(|left, right| {
            ordinal_ignore_case_key(left).cmp(&ordinal_ignore_case_key(right))
        });

        for parameter in parameters {
            if parameter == "variants"
                && (key.definition_type == "item" || key.definition_type == "item_extension")
            {
                // These are compared together by AnalyzeVariants below.
                continue;
            }

            let writers: Vec<&AggregatedXmlOverrideDefinition> = sources
                .iter()
                .filter(|source| source.parameters.contains_key(&parameter))
                .collect();
            if writers.len() < 2 {
                continue;
            }

            let first_value = writers[0].parameters.get(&parameter).unwrap_or_default();
            if writers
                .iter()
                .skip(1)
                .all(|source| source.parameters.get(&parameter).unwrap_or_default() == first_value)
            {
                continue;
            }

            conflicts.push(XmlOverrideConflict {
                key: key.clone(),
                parameter: parameter.clone(),
                is_whole_definition_replacement: false,
                sources: writers
                    .iter()
                    .map(|source| {
                        XmlOverrideConflictSource::from_aggregated(
                            source,
                            source.parameters.get(&parameter).unwrap_or_default(),
                        )
                    })
                    .collect(),
                variant_competitions: None,
            });
        }
    }

    conflicts.extend(analyze_variants(definitions, &categories));
    conflicts.sort_by(|left, right| {
        ordinal_ignore_case_key(&left.display_path())
            .cmp(&ordinal_ignore_case_key(&right.display_path()))
    });
    conflicts
}

fn analyze_variants(
    definitions: &[XmlOverrideDefinition],
    item_categories: &XmlItemCategories,
) -> Vec<XmlOverrideConflict> {
    let mut result = Vec::new();
    let mut targets: Vec<(String, Vec<XmlOverrideDefinition>)> = Vec::new();

    for definition in definitions.iter().filter(|definition| {
        (definition.key.definition_type == "item"
            || definition.key.definition_type == "item_extension")
            && definition.parameters.contains_key("variants")
    }) {
        let target_key = XmlOverrideDefinitionKey {
            context: definition.key.context.clone(),
            container: "items".to_owned(),
            definition_type: "item".to_owned(),
            identity: definition.key.identity.clone(),
        }
        .comparison_key();

        if let Some((_, values)) = targets
            .iter_mut()
            .find(|(existing, _)| ordinal_ignore_case_eq(existing, &target_key))
        {
            values.push(definition.clone());
        } else {
            targets.push((target_key, vec![definition.clone()]));
        }
    }

    for (_, sections) in targets {
        let Some(first) = sections.first() else {
            continue;
        };
        let first_type = first.key.definition_type.as_str();
        let same_type = sections
            .iter()
            .all(|definition| definition.key.definition_type == first_type);

        if same_type
            && sections
                .iter()
                .any(|definition| definition.conflict_mode == "replace")
        {
            continue;
        }

        let writers = aggregate_xml_override_sources(&sections);
        if writers.len() < 2 {
            continue;
        }

        let mut key = first.key.clone();
        if !same_type {
            key.container = "items".to_owned();
            key.definition_type = "item".to_owned();
        }

        let comparable = writers.iter().all(|source| {
            source
                .conflict_modes
                .iter()
                .all(|mode| mode == "default" || mode == "extend")
                && source.equipment_variants.is_some()
                && source.variant_definition_type.is_some()
        });

        let mut competitions: Option<Vec<XmlVariantCompetition>> = None;
        let mut selected_writers = writers;

        if comparable {
            let mut pairs = Vec::new();
            for left_index in 0..selected_writers.len() {
                for right_index in (left_index + 1)..selected_writers.len() {
                    let left = &selected_writers[left_index];
                    let right = &selected_writers[right_index];
                    let item_lists = left.variant_definition_type.as_deref() == Some("item")
                        && right.variant_definition_type.as_deref() == Some("item");

                    if item_lists {
                        let left_value = left.parameters.get("variants").unwrap_or_default();
                        let right_value = right.parameters.get("variants").unwrap_or_default();
                        if left_value != right_value {
                            pairs.push(XmlVariantCompetition {
                                left_mod: left.source.mod_name.clone(),
                                right_mod: right.source.mod_name.clone(),
                                conditions_known: true,
                                interaction: XmlVariantInteraction::ItemLists,
                            });
                        }
                        continue;
                    }

                    let left_variants = left
                        .equipment_variants
                        .as_ref()
                        .expect("comparable source has equipment variants");
                    let right_variants = right
                        .equipment_variants
                        .as_ref()
                        .expect("comparable source has equipment variants");
                    let overlap =
                        compete(left_variants, right_variants, &key.context, item_categories);
                    if overlap != Some(false) {
                        pairs.push(XmlVariantCompetition {
                            left_mod: left.source.mod_name.clone(),
                            right_mod: right.source.mod_name.clone(),
                            conditions_known: overlap == Some(true),
                            interaction: if left.variant_definition_type
                                == right.variant_definition_type
                            {
                                XmlVariantInteraction::EquipmentRules
                            } else {
                                XmlVariantInteraction::ExtensionOverItem
                            },
                        });
                    }
                }
            }

            if pairs.is_empty() {
                continue;
            }
            competitions = Some(pairs);

            if same_type && key.definition_type == "item_extension" {
                let pairs = competitions.as_ref().expect("pairs were just assigned");
                selected_writers.retain(|source| {
                    pairs.iter().any(|pair| {
                        pair.left_mod == source.source.mod_name
                            || pair.right_mod == source.source.mod_name
                    })
                });
            }
        } else {
            let mut distinct_values = Vec::<String>::new();
            for source in &selected_writers {
                let value = source.parameters.get("variants").unwrap_or_default();
                if !distinct_values.iter().any(|existing| existing == value) {
                    distinct_values.push(value.to_owned());
                }
            }
            if distinct_values.len() < 2 {
                continue;
            }
        }

        let sources = selected_writers
            .iter()
            .map(|source| {
                XmlOverrideConflictSource::from_aggregated(
                    source,
                    source.parameters.get("variants").unwrap_or_default(),
                )
            })
            .collect();
        result.push(XmlOverrideConflict {
            key,
            parameter: "variants".to_owned(),
            is_whole_definition_replacement: false,
            sources,
            variant_competitions: competitions,
        });
    }

    result
}

fn group_by_definition_key(
    definitions: &[XmlOverrideDefinition],
) -> Vec<Vec<XmlOverrideDefinition>> {
    let mut groups: Vec<(String, Vec<XmlOverrideDefinition>)> = Vec::new();
    for definition in definitions {
        let key = definition.key.comparison_key();
        if let Some((_, values)) = groups
            .iter_mut()
            .find(|(existing, _)| ordinal_ignore_case_eq(existing, &key))
        {
            values.push(definition.clone());
        } else {
            groups.push((key, vec![definition.clone()]));
        }
    }
    groups.into_iter().map(|(_, values)| values).collect()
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

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    ordinal_ignore_case_key(left) == ordinal_ignore_case_key(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml_equipment_variant_analysis::{
        XmlEquipmentRule, XmlOverrideDefinitionKey, XmlParameterMap,
    };

    fn definition(
        mod_name: &str,
        container: &str,
        definition_type: &str,
        identity: &str,
        mode: &str,
        parameters: &[(&str, &str)],
        equipment: Option<Vec<(&str, &[&str])>>,
    ) -> XmlOverrideDefinition {
        let mut value = XmlOverrideDefinition::new(
            XmlOverrideDefinitionKey {
                context: "Normal".to_owned(),
                container: container.to_owned(),
                definition_type: definition_type.to_owned(),
                identity: identity.to_owned(),
            },
            mode,
            XmlParameterMap::from_pairs(parameters.iter().copied()),
        );
        value.source = XmlOverrideSource {
            mod_name: mod_name.to_owned(),
            bundle_path: "content\\bundles\\base.bundle".to_owned(),
            resource_path: format!("dlc/dlc_{mod_name}/content/{container}.xml"),
            dlc_name: format!("dlc_{mod_name}"),
            source_directory: Some(format!("mods/{mod_name}")),
            origin: None,
            mod_io_id: 0,
        };
        value.equipment_variants = equipment.map(|rules| XmlEquipmentVariants {
            rules: rules
                .into_iter()
                .map(|(template, items)| XmlEquipmentRule {
                    equip_template: template.to_owned(),
                    items: items.iter().map(|item| (*item).to_owned()).collect(),
                })
                .collect(),
        });
        value
    }

    fn variants(
        mod_name: &str,
        identity: &str,
        item: &str,
        template: &str,
    ) -> XmlOverrideDefinition {
        definition(
            mod_name,
            "items",
            "item_extension",
            identity,
            "extend",
            &[("variants", item)],
            Some(vec![(template, &[item])]),
        )
    }

    #[test]
    fn empty_input_has_no_conflicts() {
        assert!(analyze_xml_override_definitions(&[], None).is_empty());
    }

    #[test]
    fn single_source_does_not_create_a_conflict() {
        let values = vec![definition(
            "A",
            "items",
            "item",
            "Sword",
            "default",
            &[("quality", "iron")],
            None,
        )];
        assert!(analyze_xml_override_definitions(&values, None).is_empty());
    }

    #[test]
    fn differing_parameter_values_create_one_conflict() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron"), ("damage", "1")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "steel"), ("damage", "1")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].parameter, "quality");
        assert_eq!(result[0].sources.len(), 2);
    }

    #[test]
    fn identical_parameter_values_are_ignored() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
        ];
        assert!(analyze_xml_override_definitions(&values, None).is_empty());
    }

    #[test]
    fn parameter_values_are_compared_case_sensitively() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "Iron")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
        ];
        assert_eq!(
            analyze_xml_override_definitions(&values, None)[0].parameter,
            "quality"
        );
    }

    #[test]
    fn parameter_names_are_aggregated_case_insensitively() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("Quality", "iron")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "steel")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].parameter, "Quality");
    }

    #[test]
    fn replace_from_any_source_makes_a_whole_definition_conflict() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "RePlAcE",
                &[("quality", "steel")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert!(result[0].is_whole_definition_replacement);
        assert_eq!(result[0].parameter, "[replace]");
        assert!(result[0]
            .sources
            .iter()
            .all(|source| source.value == "whole definition"));
    }

    #[test]
    fn card_definitions_always_conflict_as_a_whole() {
        let values = vec![
            definition(
                "A",
                "cards",
                "card",
                "Gwent",
                "default",
                &[("rarity", "common")],
                None,
            ),
            definition(
                "B",
                "cards",
                "card",
                "Gwent",
                "default",
                &[("rarity", "rare")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert!(result[0].is_whole_definition_replacement);
    }

    #[test]
    fn card_type_match_is_case_insensitive() {
        let values = vec![
            definition("A", "cards", "CARD", "Gwent", "default", &[], None),
            definition("B", "cards", "card", "Gwent", "default", &[], None),
        ];
        assert!(analyze_xml_override_definitions(&values, None)[0].is_whole_definition_replacement);
    }

    #[test]
    fn source_declarations_are_aggregated_before_cross_mod_comparison() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "extend",
                &[("quality", "silver")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "gold")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        let source = result[0]
            .sources
            .iter()
            .find(|source| source.source.mod_name == "A")
            .unwrap();
        assert_eq!(source.value, "silver");
        assert_eq!(source.declaration_count, 2);
    }

    #[test]
    fn source_grouping_is_case_insensitive() {
        let values = vec![
            definition(
                "ModA",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
            definition(
                "moda",
                "items",
                "item",
                "Sword",
                "extend",
                &[("quality", "silver")],
                None,
            ),
            definition(
                "ModB",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "gold")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].sources.len(), 2);
        assert_eq!(result[0].sources[0].declaration_count, 2);
    }

    #[test]
    fn definition_identity_grouping_is_case_insensitive() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
            definition(
                "B",
                "ITEMS",
                "ITEM",
                "sword",
                "default",
                &[("quality", "steel")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn variants_are_not_emitted_as_regular_item_parameters() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "a")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "b")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].parameter, "variants");
    }

    #[test]
    fn different_item_lists_create_known_pair_competition() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "BodyA")],
                Some(vec![("armor", &["BodyA"])]),
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "BodyB")],
                Some(vec![("armor", &["BodyB"])]),
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        let pair = &result[0].variant_competitions.as_ref().unwrap()[0];
        assert!(pair.conditions_known);
        assert_eq!(pair.interaction, XmlVariantInteraction::ItemLists);
    }

    #[test]
    fn mixed_item_and_extension_sources_are_reported_as_one_item_conflict() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "BodyA")],
                Some(vec![("armor", &["BodyA"])]),
            ),
            variants("B", "Sword", "BodyA", "gloves"),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].key.container, "items");
        assert_eq!(result[0].key.definition_type, "item");
        assert_eq!(
            result[0].variant_competitions.as_ref().unwrap()[0].interaction,
            XmlVariantInteraction::ExtensionOverItem
        );
    }

    #[test]
    fn equipment_rules_with_unknown_conditions_are_retained_as_uncertain() {
        let values = vec![
            variants("A", "Sword", "UnknownA", "armor"),
            variants("B", "Sword", "UnknownB", "gloves"),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert!(!result[0].variant_competitions.as_ref().unwrap()[0].conditions_known);
    }

    #[test]
    fn same_single_slot_category_rules_do_not_compete() {
        let mut values = vec![
            definition(
                "A",
                "items",
                "item",
                "BodyA",
                "default",
                &[("@category", "armor")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "BodyB",
                "default",
                &[("@category", "armor")],
                None,
            ),
            variants("A", "Sword", "BodyA", "armor"),
            variants("B", "Sword", "BodyB", "gloves"),
        ];
        // `@category` is the exact parameter name consumed by the category map.
        values[0].key.context = "Normal".to_owned();
        values[1].key.context = "Normal".to_owned();
        assert!(analyze_xml_override_definitions(&values, None).is_empty());
    }

    #[test]
    fn comparable_item_extension_conflicts_filter_non_participating_sources() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "BodyA",
                "default",
                &[("@category", "armor")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "BodyB",
                "default",
                &[("@category", "armor")],
                None,
            ),
            variants("A", "Sword", "BodyA", "armor"),
            variants("B", "Sword", "BodyA", "gloves"),
            variants("C", "Sword", "BodyB", "boots"),
        ];
        // A and B share one effective item condition; C is ruled out by the
        // single-slot category constraint and must not appear in this row.
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].sources.len(), 2);
        assert_eq!(
            result[0]
                .sources
                .iter()
                .map(|source| source.source.mod_name.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "B"]
        );
    }

    #[test]
    fn non_comparable_variant_sources_require_different_values() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "custom",
                &[("variants", "same")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "same")],
                None,
            ),
        ];
        assert!(analyze_xml_override_definitions(&values, None).is_empty());
    }

    #[test]
    fn non_comparable_variant_sources_with_different_values_are_reported_without_pairs() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "custom",
                &[("variants", "a")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("variants", "b")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert!(result[0].variant_competitions.is_none());
    }

    #[test]
    fn same_type_item_extension_replace_suppresses_variant_conflict() {
        let values = vec![
            variants("A", "Sword", "BodyA", "armor"),
            definition(
                "B",
                "items",
                "item_extension",
                "Sword",
                "replace",
                &[("variants", "BodyA")],
                Some(vec![("gloves", &["BodyA"])]),
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert!(result[0].is_whole_definition_replacement);
        assert_eq!(result[0].parameter, "[replace]");
    }

    #[test]
    fn vanilla_item_categories_can_prove_single_slot_non_competition() {
        let values = vec![
            variants("A", "Sword", "BodyA", "armor"),
            variants("B", "Sword", "BodyB", "gloves"),
        ];
        let mut categories = XmlItemCategories::new();
        categories.insert("Normal\u{1f}items\u{1f}item\u{1f}BodyA", "armor");
        categories.insert("Normal\u{1f}items\u{1f}item\u{1f}BodyB", "armor");
        assert!(analyze_xml_override_definitions(&values, Some(&categories)).is_empty());
    }

    #[test]
    fn conflict_rows_are_sorted_by_display_path_ignore_case() {
        let values = vec![
            definition(
                "A",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "iron")],
                None,
            ),
            definition(
                "B",
                "items",
                "item",
                "Sword",
                "default",
                &[("quality", "steel")],
                None,
            ),
            definition(
                "A",
                "abilities",
                "ability",
                "Fire",
                "default",
                &[("power", "1")],
                None,
            ),
            definition(
                "B",
                "abilities",
                "ability",
                "Fire",
                "default",
                &[("power", "2")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        assert!(result[0].display_path().contains("abilities"));
        assert!(result[1].display_path().contains("items"));
    }

    #[test]
    fn display_path_uses_replace_label_for_whole_definition_conflicts() {
        let values = vec![
            definition("A", "abilities", "ability", "Fire", "default", &[], None),
            definition("B", "abilities", "ability", "Fire", "replace", &[], None),
        ];
        assert!(analyze_xml_override_definitions(&values, None)[0]
            .display_path()
            .ends_with("\\[replace]"));
    }

    #[test]
    fn whole_definition_sources_preserve_aggregated_metadata() {
        let values = vec![
            definition(
                "A",
                "abilities",
                "ability",
                "Fire",
                "default",
                &[("power", "1")],
                None,
            ),
            definition(
                "A",
                "abilities",
                "ability",
                "Fire",
                "extend",
                &[("power", "2")],
                None,
            ),
            definition(
                "B",
                "abilities",
                "ability",
                "Fire",
                "replace",
                &[("power", "3")],
                None,
            ),
        ];
        let result = analyze_xml_override_definitions(&values, None);
        let source = result[0]
            .sources
            .iter()
            .find(|source| source.source.mod_name == "A")
            .unwrap();
        assert_eq!(source.declaration_count, 2);
        assert_eq!(source.resource_paths.len(), 1);
    }

    #[test]
    fn mixed_case_item_type_does_not_enter_variant_special_case() {
        let values = vec![
            definition(
                "A",
                "items",
                "Item",
                "Sword",
                "default",
                &[("variants", "a")],
                None,
            ),
            definition(
                "B",
                "items",
                "Item",
                "Sword",
                "default",
                &[("variants", "b")],
                None,
            ),
        ];
        // C#'s `is "item" or "item_extension"` pattern is case-sensitive.
        let result = analyze_xml_override_definitions(&values, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].parameter, "variants");
        assert!(result[0].variant_competitions.is_none());
    }
}
