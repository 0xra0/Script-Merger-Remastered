//! Per-mod XML declaration aggregation from
//! `FileIndex/XmlOverrideConflictAnalyzer.cs::AggregateSource`.
//!
//! This module combines declarations that share one source mod while retaining
//! the C# analyzer's parameter overwrite, resource de-duplication, conflict-mode
//! and equipment-variant section semantics. Cross-mod conflict detection is a
//! separate stage and is intentionally not implemented here.

use crate::xml_equipment_variant_analysis::{
    XmlEquipmentRule, XmlEquipmentVariants, XmlOverrideDefinition, XmlOverrideSource,
    XmlParameterMap,
};

/// The result of aggregating all declarations for one mod and one XML
/// definition identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedXmlOverrideDefinition {
    /// The first declaration's source metadata, matching C# `definitions[0]`.
    pub source: XmlOverrideSource,
    /// True when any declaration uses `on_conflict=replace` (ignore-case).
    pub is_replace: bool,
    /// First non-empty conflict mode, or `default` when all are empty.
    pub conflict_mode: String,
    /// Parameters after applying declarations in their original enumeration
    /// order. A later declaration overwrites an earlier parameter value.
    pub parameters: XmlParameterMap,
    /// Distinct resource paths in first-seen order (ordinal-ignore-case).
    pub resource_paths: Vec<String>,
    /// Distinct effective policies in first-seen order (ordinal-ignore-case);
    /// an empty declaration policy is projected as `default`.
    pub conflict_modes: Vec<String>,
    /// Equipment rules when their aggregation is known from one XML resource
    /// and an unambiguous declaration order. Otherwise `None`.
    pub equipment_variants: Option<XmlEquipmentVariants>,
    /// Number of declarations combined for this mod.
    pub declaration_count: usize,
    /// The single exact-case definition type, or `None` for mixed types.
    pub variant_definition_type: Option<String>,
}

/// Aggregate a non-empty set of declarations belonging to one source mod.
///
/// The caller should pass the contents of one C# `GroupBy(Source.ModName,
/// StringComparer.OrdinalIgnoreCase)` group. The function deliberately does
/// not re-group or reject mixed source names: like the private C# helper, it
/// trusts its caller and uses the first declaration's source metadata.
pub fn aggregate_xml_override_source(
    definitions: &[XmlOverrideDefinition],
) -> Option<AggregatedXmlOverrideDefinition> {
    let first = definitions.first()?;
    let mut parameters = XmlParameterMap::new();

    // C# Dictionary assignment overwrites the value without changing the
    // original key's insertion position or spelling.
    for definition in definitions {
        for (key, value) in definition.parameters.iter() {
            parameters.insert(key, value);
        }
    }

    let mut variant_sections: Vec<&XmlOverrideDefinition> = definitions
        .iter()
        .filter(|definition| definition.parameters.contains_key("variants"))
        .collect();
    // LINQ OrderBy on Nullable<int> places null before values and is stable.
    variant_sections.sort_by_key(|definition| definition.declaration_order);

    // The C# Distinct() here is case-sensitive (unlike most XML-name maps).
    let first_type = first.key.definition_type.as_str();
    let one_exact_definition_type = definitions
        .iter()
        .all(|definition| definition.key.definition_type == first_type);
    let variant_definition_type = one_exact_definition_type.then(|| first_type.to_owned());

    let additive_sections = variant_definition_type.as_deref() == Some("item_extension")
        && definitions.iter().all(|definition| {
            matches!(definition.conflict_mode.as_str(), "" | "default" | "extend")
        });

    // Keep every variants value when item_extension sections accumulate or
    // when item and item_extension declarations are mixed.
    if (additive_sections || variant_definition_type.is_none()) && variant_sections.len() > 1 {
        let joined = variant_sections
            .iter()
            .filter_map(|definition| definition.parameters.get("variants"))
            .collect::<Vec<_>>()
            .join("|");
        parameters.insert("variants", joined);
    }

    let ordered_sections = variant_sections.len() <= 1
        || (variant_sections
            .iter()
            .all(|definition| definition.declaration_order.is_some())
            && {
                let mut orders: Vec<i32> = variant_sections
                    .iter()
                    .filter_map(|definition| definition.declaration_order)
                    .collect();
                orders.sort_unstable();
                orders.dedup();
                orders.len() == variant_sections.len()
            });

    // Declaration order is trustworthy only when every declaration belongs
    // to the exact same bundle/resource/DLC tuple.
    let known_sections = ordered_sections
        && !variant_sections.is_empty()
        && definitions
            .iter()
            .all(|definition| same_xml_resource(&definition.source, &first.source))
        && variant_sections
            .iter()
            .all(|definition| definition.equipment_variants.is_some());

    let mut equipment_variants = None;

    // Each item_extension section adds its rules. Empty sections add nothing
    // and therefore leave earlier rules intact.
    if known_sections && additive_sections {
        let rules = variant_sections
            .iter()
            .flat_map(|definition| {
                definition
                    .equipment_variants
                    .as_ref()
                    .into_iter()
                    .flat_map(|variants| variants.rules.iter().cloned())
            })
            .collect();
        equipment_variants = Some(XmlEquipmentVariants { rules });
    } else if known_sections
        && variant_definition_type.as_deref() == Some("item")
        && definitions_in_declaration_order(definitions)
            .into_iter()
            .skip(1)
            .all(|definition| definition.conflict_mode == "extend")
    {
        // For item definitions, later `extend` declarations replace the
        // complete variants list. A later empty list clears earlier rules;
        // declarations without a variants parameter leave it unchanged.
        if let Some(last) = variant_sections.last() {
            equipment_variants = last.equipment_variants.clone();
            if let Some(value) = last.parameters.get("variants") {
                parameters.insert("variants", value);
            }
        }
    }

    let is_replace = definitions
        .iter()
        .any(|definition| ordinal_ignore_case_eq(&definition.conflict_mode, "replace"));
    let conflict_mode = definitions
        .iter()
        .find(|definition| !definition.conflict_mode.trim().is_empty())
        .map(|definition| definition.conflict_mode.clone())
        .unwrap_or_else(|| "default".to_owned());

    let mut resource_paths = Vec::new();
    for definition in definitions {
        push_distinct_ignore_case(&mut resource_paths, &definition.source.resource_path);
    }

    let mut conflict_modes = Vec::new();
    for definition in definitions {
        let mode = if definition.conflict_mode.trim().is_empty() {
            "default"
        } else {
            definition.conflict_mode.as_str()
        };
        push_distinct_ignore_case(&mut conflict_modes, mode);
    }

    Some(AggregatedXmlOverrideDefinition {
        source: first.source.clone(),
        is_replace,
        conflict_mode,
        parameters,
        resource_paths,
        conflict_modes,
        equipment_variants,
        declaration_count: definitions.len(),
        variant_definition_type,
    })
}

/// Group declarations by source mod (ordinal-ignore-case), preserving the
/// first-seen group order, then aggregate each group. This mirrors the LINQ
/// `GroupBy(Source.ModName, StringComparer.OrdinalIgnoreCase)` stage in
/// `XmlOverrideConflictAnalyzer.Analyze` and `AnalyzeVariants`.
pub fn aggregate_xml_override_sources(
    definitions: &[XmlOverrideDefinition],
) -> Vec<AggregatedXmlOverrideDefinition> {
    let mut groups: Vec<(String, Vec<XmlOverrideDefinition>)> = Vec::new();
    for definition in definitions {
        if let Some((_, values)) = groups
            .iter_mut()
            .find(|(name, _)| ordinal_ignore_case_eq(name, &definition.source.mod_name))
        {
            values.push(definition.clone());
        } else {
            groups.push((definition.source.mod_name.clone(), vec![definition.clone()]));
        }
    }

    groups
        .into_iter()
        .filter_map(|(_, group)| aggregate_xml_override_source(&group))
        .collect()
}

fn definitions_in_declaration_order(
    definitions: &[XmlOverrideDefinition],
) -> Vec<&XmlOverrideDefinition> {
    let mut ordered: Vec<&XmlOverrideDefinition> = definitions.iter().collect();
    ordered.sort_by_key(|definition| definition.declaration_order);
    ordered
}

fn same_xml_resource(left: &XmlOverrideSource, right: &XmlOverrideSource) -> bool {
    path_eq(&left.bundle_path, &right.bundle_path)
        && path_eq(&left.resource_path, &right.resource_path)
        && ordinal_ignore_case_eq(&left.dlc_name, &right.dlc_name)
}

fn path_eq(left: &str, right: &str) -> bool {
    let left = left.replace('/', "\\");
    let right = right.replace('/', "\\");
    ordinal_ignore_case_eq(&left, &right)
}

fn push_distinct_ignore_case(values: &mut Vec<String>, value: &str) {
    if !values
        .iter()
        .any(|existing| ordinal_ignore_case_eq(existing, value))
    {
        values.push(value.to_owned());
    }
}

/// Approximate .NET ordinal-ignore-case folding with one-scalar invariant
/// uppercase mappings, matching the comparer used by adjacent XML modules.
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
    use crate::xml_equipment_variant_analysis::{XmlEquipmentRule, XmlOverrideDefinitionKey};

    fn definition(
        mod_name: &str,
        definition_type: &str,
        mode: &str,
        resource_path: &str,
        declaration_order: Option<i32>,
        parameters: &[(&str, &str)],
        equipment: Option<Vec<(&str, &[&str])>>,
    ) -> XmlOverrideDefinition {
        let mut value = XmlOverrideDefinition::new(
            XmlOverrideDefinitionKey {
                context: "Normal".to_owned(),
                container: "items".to_owned(),
                definition_type: definition_type.to_owned(),
                identity: "Sword".to_owned(),
            },
            mode,
            XmlParameterMap::from_pairs(parameters.iter().copied()),
        );
        value.source = XmlOverrideSource {
            mod_name: mod_name.to_owned(),
            bundle_path: "content\\bundles\\base.bundle".to_owned(),
            resource_path: resource_path.to_owned(),
            dlc_name: "dlc_test".to_owned(),
            source_directory: Some(format!("mods/{mod_name}")),
            origin: None,
            mod_io_id: 0,
        };
        value.declaration_order = declaration_order;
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

    #[test]
    fn empty_group_returns_none() {
        assert!(aggregate_xml_override_source(&[]).is_none());
    }

    #[test]
    fn later_declaration_overwrites_parameter_without_reordering_key() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("quality", "one"), ("damage", "1")],
                None,
            ),
            definition(
                "A",
                "item",
                "extend",
                "items.xml",
                Some(1),
                &[("QUALITY", "two")],
                None,
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        let parameters: Vec<_> = result.parameters.iter().collect();
        assert_eq!(parameters, vec![("quality", "two"), ("damage", "1")]);
    }

    #[test]
    fn first_source_metadata_is_retained() {
        let values = vec![
            definition("A", "item", "default", "first.xml", Some(0), &[], None),
            definition("A", "item", "extend", "second.xml", Some(1), &[], None),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.source.resource_path, "first.xml");
    }

    #[test]
    fn replace_is_detected_case_insensitively() {
        let values = vec![
            definition("A", "item", "default", "items.xml", Some(0), &[], None),
            definition("A", "item", "RePlAcE", "items.xml", Some(1), &[], None),
        ];
        assert!(aggregate_xml_override_source(&values).unwrap().is_replace);
    }

    #[test]
    fn first_non_empty_conflict_mode_is_retained() {
        let values = vec![
            definition("A", "item", "", "items.xml", Some(0), &[], None),
            definition("A", "item", "extend", "items.xml", Some(1), &[], None),
        ];
        assert_eq!(
            aggregate_xml_override_source(&values)
                .unwrap()
                .conflict_mode,
            "extend"
        );
    }

    #[test]
    fn all_empty_modes_fall_back_to_default() {
        let values = vec![definition("A", "item", "", "items.xml", Some(0), &[], None)];
        assert_eq!(
            aggregate_xml_override_source(&values)
                .unwrap()
                .conflict_mode,
            "default"
        );
    }

    #[test]
    fn conflict_modes_are_distinct_ignore_case_and_empty_means_default() {
        let values = vec![
            definition("A", "item", "", "items.xml", Some(0), &[], None),
            definition("A", "item", "DEFAULT", "items.xml", Some(1), &[], None),
            definition("A", "item", "extend", "items.xml", Some(2), &[], None),
        ];
        assert_eq!(
            aggregate_xml_override_source(&values)
                .unwrap()
                .conflict_modes,
            vec!["default".to_owned(), "extend".to_owned()]
        );
    }

    #[test]
    fn resource_paths_are_distinct_ignore_case_preserving_first_spelling() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "DLC\\DLC1\\Items.xml",
                Some(0),
                &[],
                None,
            ),
            definition(
                "A",
                "item",
                "extend",
                "dlc/dlc1/items.XML",
                Some(1),
                &[],
                None,
            ),
            definition("A", "item", "extend", "other.xml", Some(2), &[], None),
        ];
        // Ordinal-ignore-case does not unify the '/' and '\\' separators, so
        // all three spellings stay distinct, matching the C# comparer.
        assert_eq!(
            aggregate_xml_override_source(&values)
                .unwrap()
                .resource_paths,
            vec![
                "DLC\\DLC1\\Items.xml".to_owned(),
                "dlc/dlc1/items.XML".to_owned(),
                "other.xml".to_owned()
            ]
        );
    }

    #[test]
    fn declaration_count_is_preserved() {
        let values = vec![
            definition("A", "item", "default", "items.xml", Some(0), &[], None),
            definition("A", "item", "extend", "items.xml", Some(1), &[], None),
        ];
        assert_eq!(
            aggregate_xml_override_source(&values)
                .unwrap()
                .declaration_count,
            2
        );
    }

    #[test]
    fn variant_type_requires_exact_case_agreement() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "a")],
                None,
            ),
            definition(
                "A",
                "Item",
                "extend",
                "items.xml",
                Some(1),
                &[("variants", "b")],
                None,
            ),
        ];
        assert_eq!(
            aggregate_xml_override_source(&values)
                .unwrap()
                .variant_definition_type,
            None
        );
    }

    #[test]
    fn item_extension_sections_accumulate_rules_in_declaration_order() {
        let values = vec![
            definition(
                "A",
                "item_extension",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![("armor", &["human"])]),
            ),
            definition(
                "A",
                "item_extension",
                "extend",
                "items.xml",
                Some(1),
                &[("variants", "second")],
                Some(vec![("gloves", &["elf"])]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.parameters.get("variants"), Some("first|second"));
        let rules = result.equipment_variants.unwrap().rules;
        assert_eq!(
            rules
                .iter()
                .map(|rule| rule.equip_template.as_str())
                .collect::<Vec<_>>(),
            vec!["armor", "gloves"]
        );
    }

    #[test]
    fn empty_item_extension_section_keeps_earlier_rules() {
        let values = vec![
            definition(
                "A",
                "item_extension",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![("armor", &["human"])]),
            ),
            definition(
                "A",
                "item_extension",
                "extend",
                "items.xml",
                Some(1),
                &[("variants", "")],
                Some(vec![]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.equipment_variants.unwrap().rules.len(), 1);
    }

    #[test]
    fn item_extension_variant_parameters_join_even_when_resource_order_is_unknown() {
        let values = vec![
            definition(
                "A",
                "item_extension",
                "default",
                "one.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![]),
            ),
            definition(
                "A",
                "item_extension",
                "extend",
                "two.xml",
                Some(1),
                &[("variants", "second")],
                Some(vec![]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.parameters.get("variants"), Some("first|second"));
        assert!(result.equipment_variants.is_none());
    }

    #[test]
    fn mixed_item_and_extension_sections_join_variant_parameters() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "item")],
                Some(vec![]),
            ),
            definition(
                "A",
                "item_extension",
                "extend",
                "items.xml",
                Some(1),
                &[("variants", "extension")],
                Some(vec![]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.variant_definition_type, None);
        assert_eq!(result.parameters.get("variants"), Some("item|extension"));
        assert!(result.equipment_variants.is_none());
    }

    #[test]
    fn item_extend_uses_last_explicit_variants_list() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![("armor", &["human"])]),
            ),
            definition(
                "A",
                "item",
                "extend",
                "items.xml",
                Some(1),
                &[("variants", "last")],
                Some(vec![("boots", &["elf"])]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.parameters.get("variants"), Some("last"));
        let rules = result.equipment_variants.unwrap().rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].equip_template, "boots");
    }

    #[test]
    fn item_extend_empty_variants_clears_earlier_rules() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![("armor", &["human"])]),
            ),
            definition(
                "A",
                "item",
                "extend",
                "items.xml",
                Some(1),
                &[("variants", "")],
                Some(vec![]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.parameters.get("variants"), Some(""));
        assert!(result.equipment_variants.unwrap().rules.is_empty());
    }

    #[test]
    fn item_extend_without_variants_keeps_last_explicit_list() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![("armor", &["human"])]),
            ),
            definition(
                "A",
                "item",
                "extend",
                "items.xml",
                Some(1),
                &[("damage", "2")],
                None,
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert_eq!(result.parameters.get("variants"), Some("first"));
        assert_eq!(result.equipment_variants.unwrap().rules.len(), 1);
    }

    #[test]
    fn item_default_followed_by_non_extend_does_not_claim_known_combined_rules() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![("armor", &["human"])]),
            ),
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(1),
                &[("variants", "second")],
                Some(vec![("boots", &["elf"])]),
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert!(result.equipment_variants.is_none());
    }

    #[test]
    fn missing_or_duplicate_declaration_order_makes_equipment_unknown() {
        for order in [None, Some(0)] {
            let values = vec![
                definition(
                    "A",
                    "item_extension",
                    "default",
                    "items.xml",
                    Some(0),
                    &[("variants", "first")],
                    Some(vec![]),
                ),
                definition(
                    "A",
                    "item_extension",
                    "extend",
                    "items.xml",
                    order,
                    &[("variants", "second")],
                    Some(vec![]),
                ),
            ];
            assert!(aggregate_xml_override_source(&values)
                .unwrap()
                .equipment_variants
                .is_none());
        }
    }

    #[test]
    fn different_bundle_resource_or_dlc_makes_equipment_unknown() {
        let mut second = definition(
            "A",
            "item_extension",
            "extend",
            "items.xml",
            Some(1),
            &[("variants", "second")],
            Some(vec![]),
        );
        second.source.bundle_path = "other.bundle".to_owned();
        let values = vec![
            definition(
                "A",
                "item_extension",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![]),
            ),
            second,
        ];
        assert!(aggregate_xml_override_source(&values)
            .unwrap()
            .equipment_variants
            .is_none());
    }

    #[test]
    fn slash_and_case_differences_still_identify_same_resource() {
        let mut second = definition(
            "A",
            "item_extension",
            "extend",
            "ITEMS.XML",
            Some(1),
            &[("variants", "second")],
            Some(vec![]),
        );
        second.source.bundle_path = "CONTENT/BUNDLES/BASE.BUNDLE".to_owned();
        let mut first = definition(
            "A",
            "item_extension",
            "default",
            "items.xml",
            Some(0),
            &[("variants", "first")],
            Some(vec![]),
        );
        first.source.bundle_path = "content\\bundles\\base.bundle".to_owned();
        let result = aggregate_xml_override_source(&[first, second]).unwrap();
        assert!(result.equipment_variants.is_some());
    }

    #[test]
    fn uppercase_extend_does_not_satisfy_case_sensitive_item_extend_rule() {
        let values = vec![
            definition(
                "A",
                "item",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "first")],
                Some(vec![]),
            ),
            definition(
                "A",
                "item",
                "Extend",
                "items.xml",
                Some(1),
                &[("variants", "second")],
                Some(vec![]),
            ),
        ];
        assert!(aggregate_xml_override_source(&values)
            .unwrap()
            .equipment_variants
            .is_none());
    }

    #[test]
    fn source_grouping_is_case_insensitive_and_preserves_first_seen_group_order() {
        let values = vec![
            definition("ModA", "item", "default", "a.xml", Some(0), &[], None),
            definition("ModB", "item", "default", "b.xml", Some(0), &[], None),
            definition("moda", "item", "extend", "c.xml", Some(1), &[], None),
        ];
        let result = aggregate_xml_override_sources(&values);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].source.mod_name, "ModA");
        assert_eq!(result[0].declaration_count, 2);
        assert_eq!(result[1].source.mod_name, "ModB");
    }

    #[test]
    fn empty_variant_section_is_distinct_from_missing_variants() {
        let values = vec![
            definition(
                "A",
                "item_extension",
                "default",
                "items.xml",
                Some(0),
                &[("variants", "")],
                Some(vec![]),
            ),
            definition(
                "A",
                "item_extension",
                "extend",
                "items.xml",
                Some(1),
                &[("damage", "1")],
                None,
            ),
        ];
        let result = aggregate_xml_override_source(&values).unwrap();
        assert!(result.parameters.contains_key("variants"));
        assert_eq!(result.equipment_variants.unwrap().rules.len(), 0);
    }
}
