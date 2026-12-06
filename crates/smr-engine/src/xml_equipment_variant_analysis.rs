//! Equipment-variant interaction analysis from
//! `FileIndex/XmlEquipmentVariantAnalysis.cs`.
//!
//! The module is deliberately limited to the pure category and rule-comparison
//! logic. XML parsing, vanilla item catalog construction and load-order winner
//! resolution remain separate responsibilities.

use std::collections::HashMap;

/// Source identity retained by an XML override declaration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlOverrideSource {
    pub mod_name: String,
    pub bundle_path: String,
    pub resource_path: String,
    pub dlc_name: String,
    pub source_directory: Option<String>,
    pub origin: Option<String>,
    pub mod_io_id: i64,
}

/// DLC context is part of an XML definition's identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideDefinitionKey {
    pub context: String,
    pub container: String,
    pub definition_type: String,
    pub identity: String,
}

impl XmlOverrideDefinitionKey {
    pub fn comparison_key(&self) -> String {
        [
            self.context.as_str(),
            self.container.as_str(),
            self.definition_type.as_str(),
            self.identity.as_str(),
        ]
        .join("\u{1f}")
    }
}

/// Case-insensitive parameter lookup matching the C# dictionary comparer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlParameterMap {
    entries: Vec<(String, String)>,
}

impl XmlParameterMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let mut result = Self::new();
        for (key, value) in pairs {
            result.insert(key, value);
        }
        result
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) -> Option<String> {
        let key = key.into();
        let value = value.into();
        if let Some((_, existing)) = self
            .entries
            .iter_mut()
            .find(|(candidate, _)| ordinal_ignore_case_eq(candidate, &key))
        {
            return Some(std::mem::replace(existing, value));
        }
        self.entries.push((key, value));
        None
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(candidate, _)| ordinal_ignore_case_eq(candidate, key))
            .map(|(_, value)| value.as_str())
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Iterate parameters in first-insertion order, preserving the C#
    /// dictionary's stable enumeration order for differential projections.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }
}

/// One `variant` element: an equipment template and the item conditions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlEquipmentRule {
    pub equip_template: String,
    pub items: Vec<String>,
}

/// Parsed equipment rules attached to an XML definition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlEquipmentVariants {
    pub rules: Vec<XmlEquipmentRule>,
}

impl XmlEquipmentVariants {
    pub fn equip_templates(&self) -> impl Iterator<Item = &str> {
        self.rules.iter().map(|rule| rule.equip_template.as_str())
    }

    pub fn items(&self) -> impl Iterator<Item = &str> {
        self.rules
            .iter()
            .flat_map(|rule| rule.items.iter().map(String::as_str))
    }
}

/// One parsed XML override definition, including the fields consumed by
/// equipment-variant analysis and the metadata retained by the C# record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideDefinition {
    pub key: XmlOverrideDefinitionKey,
    pub conflict_mode: String,
    pub parameters: XmlParameterMap,
    pub source: XmlOverrideSource,
    pub equipment_variants: Option<XmlEquipmentVariants>,
    pub declaration_order: Option<i32>,
}

impl XmlOverrideDefinition {
    pub fn new(
        key: XmlOverrideDefinitionKey,
        conflict_mode: impl Into<String>,
        parameters: XmlParameterMap,
    ) -> Self {
        Self {
            key,
            conflict_mode: conflict_mode.into(),
            parameters,
            source: XmlOverrideSource::default(),
            equipment_variants: None,
            declaration_order: None,
        }
    }
}

/// Item-category lookup using the C# `StringComparer.OrdinalIgnoreCase` key
/// semantics. Values themselves remain case-sensitive, as in the reference.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlItemCategories {
    entries: HashMap<String, (String, String)>,
}

impl XmlItemCategories {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) -> Option<String> {
        let key = key.into();
        let value = value.into();
        use std::collections::hash_map::Entry;
        match self.entries.entry(ordinal_ignore_case_key(&key)) {
            Entry::Occupied(mut entry) => Some(std::mem::replace(&mut entry.get_mut().1, value)),
            Entry::Vacant(entry) => {
                entry.insert((key, value));
                None
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .get(&ordinal_ignore_case_key(key))
            .map(|(_, value)| value.as_str())
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(&ordinal_ignore_case_key(key))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .values()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }
}

const SINGLE_ITEM_CATEGORIES: [&str; 7] =
    ["armor", "gloves", "pants", "boots", "head", "hair", "mask"];

/// Return the canonical comparison key for an item in a DLC context.
pub fn item_key(context: &str, item: &str) -> String {
    XmlOverrideDefinitionKey {
        context: context.to_owned(),
        container: "items".to_owned(),
        definition_type: "item".to_owned(),
        identity: item.to_owned(),
    }
    .comparison_key()
}

/// Build the known item-category map from vanilla definitions followed by mod
/// definitions. An empty value means that the item's slot is ambiguous or
/// intentionally unknown and therefore cannot prove variant competition.
pub fn item_categories(
    definitions: &[XmlOverrideDefinition],
    vanilla_categories: Option<&XmlItemCategories>,
) -> XmlItemCategories {
    let mut categories = vanilla_categories.cloned().unwrap_or_default();

    for definition in definitions
        .iter()
        .filter(|value| value.key.container == "items" && value.key.definition_type == "item")
    {
        let key = definition.key.comparison_key();
        let category = definition.parameters.get("@category");
        let slot = definition.parameters.get("@equip_slot");

        if (slot.is_some() && !(category == Some("mask") && slot == Some("head")))
            || (definition.conflict_mode == "replace"
                && !definition.parameters.contains_key("@category"))
        {
            categories.insert(key, String::new());
            continue;
        }

        let Some(category) = category else {
            continue;
        };

        if categories
            .get(&key)
            .is_some_and(|existing| existing != category)
        {
            categories.insert(key, String::new());
        } else {
            categories.insert(key, category.to_owned());
        }
    }

    categories
}

/// Determine whether any effective rule pair can apply together.
///
/// `Some(true)` means competition is established, `Some(false)` means every
/// pair is known not to compete, and `None` means at least one comparison is
/// uncertain and no competing pair was proven.
pub fn compete(
    left: &XmlEquipmentVariants,
    right: &XmlEquipmentVariants,
    context: &str,
    categories: &XmlItemCategories,
) -> Option<bool> {
    let left_rules = effective_rules(left);
    let right_rules = effective_rules(right);
    let mut unknown = false;

    for left_rule in &left_rules {
        for right_rule in &right_rules {
            if left_rule.equip_template == right_rule.equip_template {
                continue;
            }

            let items = distinct_ignore_case(
                left_rule
                    .items
                    .iter()
                    .chain(right_rule.items.iter())
                    .map(String::as_str),
            );

            let item_categories = items
                .iter()
                .filter_map(|item| category_for_item(item, context, categories))
                .collect::<Vec<_>>();
            let mut seen_categories = Vec::<&str>::new();
            let duplicate_single_slot = item_categories.iter().any(|category| {
                if seen_categories.contains(category) {
                    true
                } else {
                    seen_categories.push(category);
                    false
                }
            });

            if duplicate_single_slot {
                continue;
            }

            let mut left_items = left_rule
                .items
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let mut right_items = right_rule
                .items
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            left_items.sort_by(|a, b| ordinal_ignore_case_key(a).cmp(&ordinal_ignore_case_key(b)));
            right_items.sort_by(|a, b| ordinal_ignore_case_key(a).cmp(&ordinal_ignore_case_key(b)));
            let same_items = left_items.len() == right_items.len()
                && left_items
                    .iter()
                    .zip(right_items.iter())
                    .all(|(a, b)| ordinal_ignore_case_eq(a, b));

            let all_armor_or_mask = items.iter().all(|item| {
                matches!(
                    category_for_item(item, context, categories),
                    Some("armor" | "mask")
                )
            });

            if same_items || all_armor_or_mask {
                return Some(true);
            }

            unknown = true;
        }
    }

    if unknown {
        None
    } else {
        Some(false)
    }
}

fn effective_rules(variants: &XmlEquipmentVariants) -> Vec<&XmlEquipmentRule> {
    variants
        .rules
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            let shadowed = variants.rules[index + 1..].iter().any(|later| {
                later.items.iter().all(|item| {
                    rule.items
                        .iter()
                        .any(|existing| ordinal_ignore_case_eq(existing, item))
                })
            });
            (!shadowed).then_some(rule)
        })
        .collect()
}

fn category_for_item<'a>(
    item: &str,
    context: &str,
    categories: &'a XmlItemCategories,
) -> Option<&'a str> {
    categories
        .get(&item_key(context, item))
        .filter(|value| SINGLE_ITEM_CATEGORIES.contains(value))
}

fn distinct_ignore_case<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut result = Vec::new();
    let mut keys = Vec::<String>::new();
    for value in values {
        let key = ordinal_ignore_case_key(value);
        if !keys.contains(&key) {
            keys.push(key);
            result.push(value);
        }
    }
    result
}

/// Approximate .NET ordinal-ignore-case folding with one-scalar invariant
/// uppercase mappings. Multi-scalar expansions are deliberately not applied:
/// `StringComparer.OrdinalIgnoreCase` does not perform linguistic expansions.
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

    fn key(context: &str, item: &str) -> XmlOverrideDefinitionKey {
        XmlOverrideDefinitionKey {
            context: context.to_owned(),
            container: "items".to_owned(),
            definition_type: "item".to_owned(),
            identity: item.to_owned(),
        }
    }

    fn definition(
        context: &str,
        item: &str,
        mode: &str,
        parameters: &[(&str, &str)],
    ) -> XmlOverrideDefinition {
        XmlOverrideDefinition::new(
            key(context, item),
            mode,
            XmlParameterMap::from_pairs(parameters.iter().copied()),
        )
    }

    fn rule(template: &str, items: &[&str]) -> XmlEquipmentRule {
        XmlEquipmentRule {
            equip_template: template.to_owned(),
            items: items.iter().map(|value| (*value).to_owned()).collect(),
        }
    }

    fn variants(rules: Vec<XmlEquipmentRule>) -> XmlEquipmentVariants {
        XmlEquipmentVariants { rules }
    }

    fn categories(entries: &[(&str, &str)]) -> XmlItemCategories {
        let mut result = XmlItemCategories::new();
        for (item, category) in entries {
            result.insert(item_key("Normal", item), *category);
        }
        result
    }

    #[test]
    fn comparison_key_uses_the_four_csharp_components_and_unit_separator() {
        let value = key("New Game+", "wolf armor");
        assert_eq!(
            value.comparison_key(),
            "New Game+\u{1f}items\u{1f}item\u{1f}wolf armor"
        );
    }

    #[test]
    fn item_key_uses_the_items_item_identity_shape() {
        assert_eq!(
            item_key("Normal", "wolf torso"),
            "Normal\u{1f}items\u{1f}item\u{1f}wolf torso"
        );
    }

    #[test]
    fn parameter_map_is_ordinal_case_insensitive_and_last_insert_wins() {
        let mut values = XmlParameterMap::new();
        assert_eq!(values.insert("@CATEGORY", "armor"), None);
        assert_eq!(
            values.insert("@category", "gloves"),
            Some("armor".to_owned())
        );
        assert_eq!(values.get("@Category"), Some("gloves"));
        assert_eq!(values.contains_key("@CATEGORY"), true);
    }

    #[test]
    fn item_categories_copy_vanilla_categories_before_mod_definitions() {
        let vanilla = categories(&[("wolf", "armor"), ("gloves", "gloves")]);
        let definitions = [definition("Normal", "wolf", "", &[("@category", "armor")])];
        let result = item_categories(&definitions, Some(&vanilla));
        assert_eq!(result.get(&item_key("Normal", "wolf")), Some("armor"));
        assert_eq!(result.get(&item_key("Normal", "gloves")), Some("gloves"));
    }

    #[test]
    fn only_items_container_item_definitions_change_categories() {
        let mut other = definition("Normal", "wolf", "", &[("@category", "armor")]);
        other.key.container = "characters".to_owned();
        let mut other_type = definition("Normal", "wolf", "", &[("@category", "armor")]);
        other_type.key.definition_type = "template".to_owned();
        let result = item_categories(&[other, other_type], None);
        assert!(result.is_empty());
    }

    #[test]
    fn equip_slot_marks_item_category_unknown_except_mask_on_head() {
        let definitions = [
            definition(
                "Normal",
                "helmet",
                "",
                &[("@category", "armor"), ("@equip_slot", "head")],
            ),
            definition(
                "Normal",
                "mask",
                "",
                &[("@category", "mask"), ("@equip_slot", "head")],
            ),
        ];
        let result = item_categories(&definitions, None);
        assert_eq!(result.get(&item_key("Normal", "helmet")), Some(""));
        assert_eq!(result.get(&item_key("Normal", "mask")), Some("mask"));
    }

    #[test]
    fn replace_without_category_marks_item_unknown() {
        let definitions = [definition("Normal", "wolf", "replace", &[])];
        let result = item_categories(&definitions, None);
        assert_eq!(result.get(&item_key("Normal", "wolf")), Some(""));
    }

    #[test]
    fn replace_with_category_is_not_forced_unknown() {
        let definitions = [definition(
            "Normal",
            "wolf",
            "replace",
            &[("@category", "armor")],
        )];
        let result = item_categories(&definitions, None);
        assert_eq!(result.get(&item_key("Normal", "wolf")), Some("armor"));
    }

    #[test]
    fn missing_category_without_slot_preserves_vanilla_value() {
        let vanilla = categories(&[("wolf", "armor")]);
        let definitions = [definition("Normal", "wolf", "extend", &[])];
        let result = item_categories(&definitions, Some(&vanilla));
        assert_eq!(result.get(&item_key("Normal", "wolf")), Some("armor"));
    }

    #[test]
    fn conflicting_categories_make_item_unknown() {
        let vanilla = categories(&[("wolf", "armor")]);
        let definitions = [definition(
            "Normal",
            "wolf",
            "extend",
            &[("@category", "gloves")],
        )];
        let result = item_categories(&definitions, Some(&vanilla));
        assert_eq!(result.get(&item_key("Normal", "wolf")), Some(""));
    }

    #[test]
    fn category_values_remain_case_sensitive() {
        let definitions = [definition("Normal", "wolf", "", &[("@category", "Armor")])];
        let result = item_categories(&definitions, None);
        let map = result;
        let left = variants(vec![rule("a", &["wolf"])]);
        let right = variants(vec![rule("b", &["wolf"])]);
        assert_eq!(compete(&left, &right, "Normal", &map), Some(true));
        let only = variants(vec![rule("a", &["wolf"])]);
        let other = variants(vec![rule("b", &["other"])]);
        assert_eq!(compete(&only, &other, "Normal", &map), None);
    }

    #[test]
    fn identical_item_sets_compete_even_when_category_is_unknown() {
        let left = variants(vec![rule("left", &["wolf", "gloves"])]);
        let right = variants(vec![rule("right", &["GLOVES", "WOLF"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            Some(true)
        );
    }

    #[test]
    fn item_identity_comparison_is_case_insensitive() {
        let left = variants(vec![rule("left", &["WolfArmor"])]);
        let right = variants(vec![rule("right", &["wolfarmor"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            Some(true)
        );
    }

    #[test]
    fn distinct_armor_and_mask_items_can_compete_together() {
        let map = categories(&[("armorA", "armor"), ("maskA", "mask")]);
        let left = variants(vec![rule("left", &["armorA"])]);
        let right = variants(vec![rule("right", &["maskA"])]);
        assert_eq!(compete(&left, &right, "Normal", &map), Some(true));
    }

    #[test]
    fn two_items_in_the_same_single_item_slot_cannot_match_together() {
        let map = categories(&[("glovesA", "gloves"), ("glovesB", "gloves")]);
        let left = variants(vec![rule("left", &["glovesA"])]);
        let right = variants(vec![rule("right", &["glovesB"])]);
        assert_eq!(compete(&left, &right, "Normal", &map), Some(false));
    }

    #[test]
    fn unknown_categories_make_different_item_rules_uncertain() {
        let left = variants(vec![rule("left", &["wolf"])]);
        let right = variants(vec![rule("right", &["griffin"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            None
        );
    }

    #[test]
    fn identical_equipment_templates_are_not_a_competing_pair() {
        let left = variants(vec![rule("same", &["wolf"])]);
        let right = variants(vec![rule("same", &["griffin"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            Some(false)
        );
    }

    #[test]
    fn a_later_subset_rule_shadows_an_earlier_rule() {
        let map = categories(&[("armorA", "armor"), ("glovesA", "gloves")]);
        let left = variants(vec![
            rule("old", &["armorA", "glovesA"]),
            rule("new", &["armorA"]),
        ]);
        let right = variants(vec![rule("right", &["glovesA"])]);
        // The later rule fully covers the earlier rule, leaving only the armor
        // rule, which is uncertain against gloves rather than a proven match.
        assert_eq!(compete(&left, &right, "Normal", &map), None);
    }

    #[test]
    fn later_empty_rule_shadows_every_earlier_rule_like_linq_all() {
        let left = variants(vec![rule("old", &["wolf"]), rule("clear", &[])]);
        let right = variants(vec![rule("right", &["griffin"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            None
        );
    }

    #[test]
    fn a_proven_competing_pair_wins_over_another_unknown_pair() {
        let left = variants(vec![rule("a", &["wolf"]), rule("b", &["unknownA"])]);
        let right = variants(vec![rule("x", &["wolf"]), rule("y", &["unknownB"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            Some(true)
        );
    }

    #[test]
    fn equip_template_comparison_is_case_sensitive() {
        let left = variants(vec![rule("Template", &["wolf"])]);
        let right = variants(vec![rule("template", &["griffin"])]);
        assert_eq!(
            compete(&left, &right, "Normal", &XmlItemCategories::new()),
            None
        );
    }

    #[test]
    fn categories_are_context_specific() {
        let map = categories(&[("wolf", "armor")]);
        let left = variants(vec![rule("left", &["wolf"])]);
        let right = variants(vec![rule("right", &["griffin"])]);
        assert_eq!(compete(&left, &right, "New Game+", &map), None);
    }

    #[test]
    fn category_lookup_keys_are_ordinal_case_insensitive() {
        let mut map = XmlItemCategories::new();
        map.insert(item_key("Normal", "Wolf"), "armor");
        assert_eq!(map.get(&item_key("normal", "wolf")), Some("armor"));
    }
}
