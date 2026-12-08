//! Human-readable XML override conflict descriptions.
//!
//! This is the UI-independent counterpart of
//! `FileIndex/XmlOverrideConflictAnalyzer.cs::XmlOverrideToolTips`.
//! The live WinForms `ModFile` and `FileHash` objects are projected into
//! [`XmlOverrideTooltipFile`]; load-order decisions are delegated to the same
//! policy engine used by conflict resolution. A caller-provided translator
//! can map the English fallback strings to the active UI language.

use crate::mod_file_categories::CategoryId;
use crate::xml_definition_order_diagnostics::{
    XmlDefinitionOrderInput, XmlDefinitionOrderLoadSetting, XmlDefinitionOrderOutcome,
    XmlDefinitionOrderSource, XmlDefinitionOrderTooltipInfo,
};
use crate::xml_equipment_variant_analysis::{XmlEquipmentVariants, XmlOverrideDefinitionKey};
use crate::xml_override_analysis::{XmlOverrideConflict, XmlOverrideConflictSource};
use crate::xml_override_policy::{
    resolve_xml_override_policy, resolve_xml_variant_competitions, XmlVariantCompetition,
    XmlVariantInteraction, XmlVariantResolution,
};

const BOTTOM_PRIORITY: i32 = 9999;

/// The metadata attached to one C# `FileHash.XmlOverrideInfo` projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideTooltipInfo {
    pub key: XmlOverrideDefinitionKey,
    pub parameter: String,
    pub value: String,
    pub is_whole_definition_conflict: bool,
    pub policies: Vec<String>,
    pub equipment_variants: Option<XmlEquipmentVariants>,
    pub declaration_count: usize,
    pub has_vanilla_definition: Option<bool>,
    pub definition_source_count: usize,
    pub variant_competitions: Option<Vec<XmlVariantCompetition>>,
    pub variant_definition_type: Option<String>,
}

/// One source in a `ModFile.Mods` collection.
///
/// `xml_override_info` is optional because `DescribeSource` has a generic
/// fallback for sources which do not carry XML-specific metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideTooltipSource {
    pub name: String,
    pub runtime_order_name: Option<String>,
    pub source_directory: Option<String>,
    pub origin: Option<String>,
    pub mod_io_id: i64,
    pub xml_override_info: Option<XmlOverrideTooltipInfo>,
}

impl XmlOverrideTooltipSource {
    pub fn new(name: impl Into<String>, info: Option<XmlOverrideTooltipInfo>) -> Self {
        let name = name.into();
        Self {
            runtime_order_name: Some(name.clone()),
            name,
            source_directory: None,
            origin: None,
            mod_io_id: 0,
            xml_override_info: info,
        }
    }

    pub fn is_external(&self) -> bool {
        self.source_directory
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    }
}

/// A UI-independent projection of a C# `ModFile` containing XML conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideTooltipFile {
    pub relative_path: String,
    pub category: CategoryId,
    pub sources: Vec<XmlOverrideTooltipSource>,
    /// `None` means no load-order object is currently available. As in C#,
    /// participating sources are filtered only when this is explicitly true.
    pub current_load_order_valid: Option<bool>,
    pub current_load_order_settings: Vec<XmlDefinitionOrderLoadSetting>,
}

impl XmlOverrideTooltipFile {
    pub fn new(relative_path: impl Into<String>, sources: Vec<XmlOverrideTooltipSource>) -> Self {
        Self {
            relative_path: relative_path.into(),
            category: CategoryId::XmlDefinitionOverride,
            sources,
            current_load_order_valid: None,
            current_load_order_settings: Vec::new(),
        }
    }

    pub fn with_category(mut self, category: CategoryId) -> Self {
        self.category = category;
        self
    }

    pub fn with_load_order(
        mut self,
        valid: bool,
        settings: Vec<XmlDefinitionOrderLoadSetting>,
    ) -> Self {
        self.current_load_order_valid = Some(valid);
        self.current_load_order_settings = settings;
        self
    }

    /// Build the same `FileHash` tooltip metadata that `ModFileIndex` attaches
    /// in `AddXmlOverrideConflicts`. The vanilla-definition facts are supplied
    /// by the scanner because they come from its vanilla XML index.
    pub fn from_conflict(
        conflict: &XmlOverrideConflict,
        has_vanilla_definition: Option<bool>,
        definition_source_count: usize,
        current_load_order_valid: Option<bool>,
        current_load_order_settings: Vec<XmlDefinitionOrderLoadSetting>,
    ) -> Self {
        let sources = conflict
            .sources
            .iter()
            .map(|source| {
                tooltip_source_from_conflict(
                    conflict,
                    source,
                    has_vanilla_definition,
                    definition_source_count,
                )
            })
            .collect();
        Self {
            relative_path: conflict.display_path(),
            category: CategoryId::XmlDefinitionOverride,
            sources,
            current_load_order_valid,
            current_load_order_settings,
        }
    }

    fn policy_input(&self) -> Option<XmlDefinitionOrderInput> {
        let mods = self
            .sources
            .iter()
            .map(|source| {
                let info = source.xml_override_info.as_ref()?;
                Some(XmlDefinitionOrderSource {
                    name: source.name.clone(),
                    runtime_order_name: source.runtime_order_name.clone(),
                    source_directory: source.source_directory.clone(),
                    origin: source.origin.clone(),
                    mod_io_id: source.mod_io_id,
                    xml_override_info: XmlDefinitionOrderTooltipInfo {
                        key: info.key.clone(),
                        parameter: info.parameter.clone(),
                        value: info.value.clone(),
                        is_whole_definition_conflict: info.is_whole_definition_conflict,
                        policies: info.policies.clone(),
                        has_vanilla_definition: info.has_vanilla_definition,
                        definition_source_count: info.definition_source_count,
                        declaration_count: info.declaration_count,
                        variant_definition_type: info.variant_definition_type.clone(),
                        variant_competitions: info.variant_competitions.clone(),
                    },
                })
            })
            .collect::<Option<Vec<_>>>()?;

        Some(XmlDefinitionOrderInput {
            relative_path: self.relative_path.clone(),
            category: self.category,
            mods,
        })
    }

    fn settings<'a>(
        &'a self,
        override_settings: Option<&'a [XmlDefinitionOrderLoadSetting]>,
    ) -> &'a [XmlDefinitionOrderLoadSetting] {
        override_settings.unwrap_or(&self.current_load_order_settings)
    }

    fn participating_sources(&self) -> Vec<(usize, &XmlOverrideTooltipSource)> {
        self.sources
            .iter()
            .enumerate()
            .filter(|(_, source)| {
                if self.current_load_order_valid != Some(true) {
                    return true;
                }
                !is_disabled_by(source, &self.current_load_order_settings)
            })
            .filter(|(_, source)| source.xml_override_info.is_some())
            .collect()
    }
}

fn tooltip_source_from_conflict(
    conflict: &XmlOverrideConflict,
    source: &XmlOverrideConflictSource,
    has_vanilla_definition: Option<bool>,
    definition_source_count: usize,
) -> XmlOverrideTooltipSource {
    let name = source.source.mod_name.clone();
    let runtime_order_name =
        if source.source.origin.is_none() && !source.source.dlc_name.trim().is_empty() {
            source.source.dlc_name.clone()
        } else {
            name.clone()
        };
    let policies = if source.conflict_modes.is_empty() {
        vec![source.conflict_mode.clone()]
    } else {
        source.conflict_modes.clone()
    };
    let info = XmlOverrideTooltipInfo {
        key: conflict.key.clone(),
        parameter: conflict.parameter.clone(),
        value: source.value.clone(),
        is_whole_definition_conflict: conflict.is_whole_definition_replacement,
        policies,
        equipment_variants: source.equipment_variants.clone(),
        declaration_count: source.declaration_count,
        has_vanilla_definition,
        definition_source_count,
        variant_competitions: conflict.variant_competitions.clone(),
        variant_definition_type: source.variant_definition_type.clone(),
    };

    XmlOverrideTooltipSource {
        name,
        runtime_order_name: Some(runtime_order_name),
        source_directory: source.source.source_directory.clone(),
        origin: source.source.origin.clone(),
        mod_io_id: source.source.mod_io_id,
        xml_override_info: Some(info),
    }
}

/// C# `FileHash.IsDisabledBy`: unknown state never disables a source, and a
/// conventional setting cannot disable an external source with the same name.
fn is_disabled_by(
    source: &XmlOverrideTooltipSource,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> bool {
    let Some(setting) = find_setting(settings, &source.name) else {
        return false;
    };
    setting.state_known
        && setting.is_enabled == Some(false)
        && (!source.is_external() || setting.is_external)
}

fn find_setting<'a>(
    settings: &'a [XmlDefinitionOrderLoadSetting],
    name: &str,
) -> Option<&'a XmlDefinitionOrderLoadSetting> {
    settings
        .iter()
        .find(|setting| ordinal_ignore_case_eq(&setting.mod_name, name))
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

fn display_value(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                result.push(' ');
            }
            '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}' => result.push(' '),
            other => result.push(other),
        }
    }
    result
}

fn localize<F>(translate: &F, template: &str, arguments: &[String]) -> String
where
    F: Fn(&str) -> String,
{
    let translated = translate(template);
    substitute_arguments(&translated, arguments)
}

fn substitute_arguments(template: &str, arguments: &[String]) -> String {
    let characters: Vec<char> = template.chars().collect();
    let mut output = String::with_capacity(template.len());
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '{' {
            let mut end = index + 1;
            let mut value = 0usize;
            let mut has_digit = false;
            while end < characters.len() && characters[end].is_ascii_digit() {
                has_digit = true;
                value = value
                    .saturating_mul(10)
                    .saturating_add(characters[end] as usize - '0' as usize);
                end += 1;
            }
            if has_digit && end < characters.len() && characters[end] == '}' {
                if let Some(argument) = arguments.get(value) {
                    output.push_str(argument);
                } else {
                    output.extend(characters[index..=end].iter());
                }
                index = end + 1;
                continue;
            }
        }
        output.push(characters[index]);
        index += 1;
    }
    output
}

fn localized_format<F>(translate: &F, template: &str, arguments: &[String]) -> String
where
    F: Fn(&str) -> String,
{
    localize(translate, template, arguments)
}

fn describe_equipment<F>(info: &XmlOverrideTooltipInfo, translate: &F) -> String
where
    F: Fn(&str) -> String,
{
    let Some(variants) = info.equipment_variants.as_ref() else {
        return translate("variant details unavailable");
    };
    if variants.rules.is_empty() {
        return if info.variant_definition_type.as_deref() == Some("item") {
            translate("empty item appearance list (clears item-owned rules)")
        } else {
            translate("empty appearance list (keeps earlier rules)")
        };
    }

    let mut templates = Vec::<String>::new();
    for template in variants.equip_templates() {
        if !templates.iter().any(|existing| existing == template) {
            templates.push(template.to_owned());
        }
    }
    format!(
        "equip_template={}",
        templates
            .iter()
            .map(|template| format!("\"{template}\""))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Match `XmlOverrideToolTips.DescribeConflict` using English fallback strings.
pub fn describe_xml_override_conflict(file: &XmlOverrideTooltipFile) -> String {
    describe_xml_override_conflict_with(file, &|value| value.to_owned())
}

/// Match `XmlOverrideToolTips.DescribeSource` for a source index.
pub fn describe_xml_override_source(file: &XmlOverrideTooltipFile, source_index: usize) -> String {
    describe_xml_override_source_with(file, source_index, &|value| value.to_owned())
}

/// Localizable counterpart of `DescribeConflict`. The callback receives each
/// original English catalog string before placeholder substitution.
pub fn describe_xml_override_conflict_with<F>(
    file: &XmlOverrideTooltipFile,
    translate: &F,
) -> String
where
    F: Fn(&str) -> String,
{
    describe(file, None, translate)
}

/// Localizable counterpart of `DescribeSource`.
pub fn describe_xml_override_source_with<F>(
    file: &XmlOverrideTooltipFile,
    source_index: usize,
    translate: &F,
) -> String
where
    F: Fn(&str) -> String,
{
    if file
        .sources
        .get(source_index)
        .is_none_or(|source| source.xml_override_info.is_none())
    {
        return translate(
            "XML definition override: this source contributes to the conflicting definition.",
        );
    }
    describe(file, Some(source_index), translate)
}

fn describe<F>(
    file: &XmlOverrideTooltipFile,
    hovered_source: Option<usize>,
    translate: &F,
) -> String
where
    F: Fn(&str) -> String,
{
    let mut sources = file.participating_sources();
    if let Some(hovered) = hovered_source {
        sources.sort_by_key(|(index, _)| *index != hovered);
    }
    if sources.is_empty() {
        return translate("XML definition conflict: multiple sources declare the same definition.");
    }

    let first = sources[0]
        .1
        .xml_override_info
        .as_ref()
        .expect("filtered XML source");
    if first.parameter == "variants" && !first.is_whole_definition_conflict {
        let mut summary =
            describe_xml_variant_priority(file, hovered_source, None, false, translate);
        summary.push(String::new());
        let technical = describe_xml_variant_priority(file, hovered_source, None, true, translate);
        let mut technical_seen = Vec::<String>::new();
        for line in technical {
            if !technical_seen.contains(&line) {
                technical_seen.push(line.clone());
                summary.push(line);
            }
        }
        for (_, source) in &sources {
            let info = source
                .xml_override_info
                .as_ref()
                .expect("filtered XML source");
            let templates = describe_equipment(info, translate);
            summary.push(localized_format(
                translate,
                "{0}: on_conflict={1}  {2}",
                &[source.name.clone(), info.policies.join(" / "), templates],
            ));
        }
        return summary.join("\n");
    }

    let heading = if first.is_whole_definition_conflict {
        localized_format(
            translate,
            "{0} \"{1}\" — whole definition.",
            &[
                first.key.definition_type.clone(),
                first.key.identity.clone(),
            ],
        )
    } else {
        localized_format(
            translate,
            "{0} \"{1}\" — {2}.",
            &[
                first.key.definition_type.clone(),
                first.key.identity.clone(),
                first.parameter.trim_start_matches('@').to_owned(),
            ],
        )
    };
    let mut lines = vec![heading];
    for (_, source) in &sources {
        let info = source
            .xml_override_info
            .as_ref()
            .expect("filtered XML source");
        let value = if info.is_whole_definition_conflict {
            if info.policies.iter().any(|policy| policy == "replace") {
                translate("replaces the whole definition")
            } else {
                translate("supplies this definition")
            }
        } else {
            display_value(&info.value)
        };
        lines.push(localized_format(
            translate,
            "{0} (on_conflict={1}): {2}.",
            &[source.name.clone(), info.policies.join(" / "), value],
        ));
    }
    lines.extend(describe_xml_override_priority(
        file,
        hovered_source,
        None,
        translate,
    ));
    lines.join("\n")
}

/// Describe the load-order result for XML equipment-variant competition pairs.
pub fn describe_xml_variant_priority(
    file: &XmlOverrideTooltipFile,
    hovered_source: Option<usize>,
    override_settings: Option<&[XmlDefinitionOrderLoadSetting]>,
    technical_details: bool,
    translate: &impl Fn(&str) -> String,
) -> Vec<String> {
    let Some(input) = file.policy_input() else {
        return if technical_details {
            Vec::new()
        } else {
            vec![translate(
                "These appearance rules differ; their equipment conditions could not be compared.",
            )]
        };
    };
    let settings = file.settings(override_settings);
    let Some(resolutions) = resolve_xml_variant_competitions(Some(&input), settings) else {
        return if technical_details {
            Vec::new()
        } else {
            vec![translate(
                "These appearance rules differ; their equipment conditions could not be compared.",
            )]
        };
    };

    let hovered_name = hovered_source
        .and_then(|index| file.sources.get(index))
        .map(|source| source.name.as_str());
    let active: Vec<&XmlVariantResolution> = resolutions
        .iter()
        .filter(|pair| {
            hovered_name.is_none_or(|name| {
                ordinal_ignore_case_eq(&pair.left, name)
                    || ordinal_ignore_case_eq(&pair.right, name)
            })
        })
        .collect();
    let valid_order = override_settings.is_some() || file.current_load_order_valid != Some(false);
    let all_fixed = valid_order
        && !active.is_empty()
        && active.iter().all(|pair| {
            pair.fixed_order
                && pair.winner.is_some()
                && pair.interaction != XmlVariantInteraction::ExtensionOverItem
        });

    if active.is_empty() {
        return if technical_details {
            Vec::new()
        } else {
            vec![translate("No competing pair is enabled.")]
        };
    }

    let mut result = Vec::new();
    for pair in active {
        let winner_name = pair.winner.as_deref();
        if !valid_order || winner_name.is_none() {
            if technical_details {
                result.push(
                    if pair.interaction == XmlVariantInteraction::ExtensionOverItem {
                        translate("The active item list or item_extension source is uncertain.")
                    } else {
                        localized_format(
                            translate,
                            "XML order: {0} / {1} — unavailable",
                            &[pair.left.clone(), pair.right.clone()],
                        )
                    },
                );
            } else if pair.interaction == XmlVariantInteraction::ItemLists {
                result.push(localized_format(
                    translate,
                    "The item appearance list used between {0} and {1} could not be determined.",
                    &[pair.left.clone(), pair.right.clone()],
                ));
            } else {
                result.push(localized_format(
                    translate,
                    "When both equipment rules match, the appearance winner between {0} and {1} is unknown.",
                    &[pair.left.clone(), pair.right.clone()],
                ));
            }
            continue;
        }

        let winner_name = winner_name.expect("checked winner");
        let Some(winner) = file
            .sources
            .iter()
            .find(|source| ordinal_ignore_case_eq(&source.name, winner_name))
        else {
            continue;
        };
        let other_name = if ordinal_ignore_case_eq(&pair.left, winner_name) {
            pair.right.as_str()
        } else {
            pair.left.as_str()
        };
        let Some(other) = file
            .sources
            .iter()
            .find(|source| ordinal_ignore_case_eq(&source.name, other_name))
        else {
            continue;
        };

        if pair.interaction == XmlVariantInteraction::ExtensionOverItem {
            result.push(if technical_details {
                translate("item_extension rules take precedence over item-owned rules regardless of DLC registration order.")
            } else {
                localized_format(
                    translate,
                    "When both equipment rules match, {0}'s item_extension appearance wins over {1}'s item appearance.",
                    &[winner.name.clone(), other.name.clone()],
                )
            });
            continue;
        }

        if !technical_details {
            let mut summary = if pair.interaction == XmlVariantInteraction::ItemLists {
                localized_format(
                    translate,
                    "{0}'s item appearance list is used. The list from {1} does not apply.",
                    &[winner.name.clone(), other.name.clone()],
                )
            } else {
                localized_format(
                    translate,
                    "When both equipment rules match, {0}'s appearance wins over {1}.",
                    &[winner.name.clone(), other.name.clone()],
                )
            };
            if pair.fixed_order && !all_fixed {
                summary.push(' ');
                summary.push_str(&translate(
                    "This order uses internal DLC names; Priority cannot resolve it.",
                ));
            }
            result.push(summary);
            continue;
        }

        if is_external(winner, settings) != is_external(other, settings) {
            result.push(localized_format(
                translate,
                "XML order: {0} (conventional DLC) → {1} (Mod.io)",
                &[other.name.clone(), winner.name.clone()],
            ));
        } else if is_external(winner, settings) {
            let winner_priority = variant_setting_priority(winner, settings);
            let other_priority = variant_setting_priority(other, settings);
            result.push(localized_format(
                translate,
                "Mod.io Priority: {0}={1} · {2}={3} (lower wins)",
                &[
                    winner.name.clone(),
                    winner_priority,
                    other.name.clone(),
                    other_priority,
                ],
            ));
        } else {
            result.push(localized_format(
                translate,
                "XML order: {0} → {1}",
                &[
                    other
                        .runtime_order_name
                        .as_deref()
                        .unwrap_or(&other.name)
                        .to_owned(),
                    winner
                        .runtime_order_name
                        .as_deref()
                        .unwrap_or(&winner.name)
                        .to_owned(),
                ],
            ));
        }
    }

    if !technical_details && all_fixed {
        result.push(translate(
            "This order uses internal DLC names; Priority cannot resolve it.",
        ));
    }
    result
}

/// Describe the general XML definition winner and why it wins.
pub fn describe_xml_override_priority(
    file: &XmlOverrideTooltipFile,
    hovered_source: Option<usize>,
    override_settings: Option<&[XmlDefinitionOrderLoadSetting]>,
    translate: &impl Fn(&str) -> String,
) -> Vec<String> {
    if override_settings.is_none() && file.current_load_order_valid == Some(false) {
        return Vec::new();
    }
    let Some(input) = file.policy_input() else {
        return Vec::new();
    };
    let settings = file.settings(override_settings);
    let resolution = resolve_xml_override_policy(Some(&input), settings);

    if resolution.outcome == XmlDefinitionOrderOutcome::ExtensionBeforeDefault {
        return vec![localized_format(
            translate,
            "{0}'s extend is registered before {1}'s default definition.",
            &[
                resolution.extension_source.unwrap_or_default(),
                resolution.default_source.unwrap_or_default(),
            ],
        )];
    }
    if !resolution.resolved {
        return Vec::new();
    }
    if resolution.outcome == XmlDefinitionOrderOutcome::VanillaDefaultRetained {
        return vec![translate(
            "The game's existing default definition is retained.",
        )];
    }
    let Some(winner_name) = resolution.winner.as_deref().filter(|name| !name.is_empty()) else {
        return Vec::new();
    };
    if resolution.outcome == XmlDefinitionOrderOutcome::ExistingDefinitionExtended {
        return vec![localized_format(
            translate,
            "{0} extends the game's existing item definition.",
            &[winner_name.to_owned()],
        )];
    }
    if resolution.outcome == XmlDefinitionOrderOutcome::DefaultRetained {
        return vec![localized_format(
            translate,
            "The first default definition from {0} is retained.",
            &[winner_name.to_owned()],
        )];
    }
    if resolution.outcome == XmlDefinitionOrderOutcome::Extended {
        if let Some(default_source) = resolution.default_source.as_deref() {
            return vec![localized_format(
                translate,
                "{0} extends the default definition from {1}.",
                &[winner_name.to_owned(), default_source.to_owned()],
            )];
        }
    }

    let Some(winner) = file
        .sources
        .iter()
        .find(|source| ordinal_ignore_case_eq(&source.name, winner_name))
    else {
        return Vec::new();
    };
    let setting = |source: &XmlOverrideTooltipSource| find_setting(settings, &source.name);
    let competitors: Vec<&XmlOverrideTooltipSource> = file
        .sources
        .iter()
        .filter(|source| !ordinal_ignore_case_eq(&source.name, &winner.name))
        // C# checks IsEnabled directly here (not StateKnown).
        .filter(|source| setting(source).is_none_or(|value| value.is_enabled != Some(false)))
        .collect();

    if competitors.is_empty() {
        return vec![localized_format(
            translate,
            "{0} is the only enabled source.",
            std::slice::from_ref(&winner.name),
        )];
    }

    let hovered_name = hovered_source
        .and_then(|index| file.sources.get(index))
        .map(|source| source.name.as_str());
    let mut result = Vec::new();
    for competitor in competitors.into_iter().filter(|competitor| {
        hovered_name.is_none_or(|name| {
            ordinal_ignore_case_eq(name, &winner.name)
                || ordinal_ignore_case_eq(name, &competitor.name)
        })
    }) {
        if is_external(winner, settings) != is_external(competitor, settings) {
            result.push(localized_format(
                translate,
                "{0} has priority over {1} (Mod.io over conventional DLC).",
                &[winner.name.clone(), competitor.name.clone()],
            ));
        } else if is_external(winner, settings) {
            let winner_priority = setting_priority(winner, settings, BOTTOM_PRIORITY);
            let other_priority = setting_priority(competitor, settings, BOTTOM_PRIORITY);
            result.push(localized_format(
                translate,
                "{0} has priority over {1}: Mod.io Priority {2} vs {3} (lower wins).",
                &[
                    winner.name.clone(),
                    competitor.name.clone(),
                    winner_priority.to_string(),
                    other_priority.to_string(),
                ],
            ));
        } else {
            let winner_folder = winner.runtime_order_name.as_deref().unwrap_or(&winner.name);
            let other_folder = competitor
                .runtime_order_name
                .as_deref()
                .unwrap_or(&competitor.name);
            if compare_alphabetically(winner_folder, other_folder) != std::cmp::Ordering::Equal {
                result.push(localized_format(
                    translate,
                    "{0} has priority over {1}: later extend; XML DLC name \"{2}\" sorts after \"{3}\".",
                    &[
                        winner.name.clone(),
                        competitor.name.clone(),
                        winner_folder.to_owned(),
                        other_folder.to_owned(),
                    ],
                ));
            } else {
                result.push(localized_format(
                    translate,
                    "{0} has priority over {1}: matching XML DLC names; source-folder order.",
                    &[winner.name.clone(), competitor.name.clone()],
                ));
            }
        }
    }
    result
}

fn is_external(
    source: &XmlOverrideTooltipSource,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> bool {
    source.is_external()
        || find_setting(settings, &source.name).is_some_and(|setting| setting.is_external)
}

fn setting_priority(
    source: &XmlOverrideTooltipSource,
    settings: &[XmlDefinitionOrderLoadSetting],
    fallback: i32,
) -> i32 {
    find_setting(settings, &source.name)
        .and_then(|setting| setting.priority)
        .unwrap_or(fallback)
}

/// Variant technical details use nullable priority formatting in C#:
/// a present setting with no priority prints an empty value. A missing setting
/// cannot normally produce a resolved external pair, but uses the same
/// bottom-priority fallback as the source-order policy for defensive handling.
fn variant_setting_priority(
    source: &XmlOverrideTooltipSource,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> String {
    match find_setting(settings, &source.name) {
        Some(setting) => setting
            .priority
            .map(|value| value.to_string())
            .unwrap_or_default(),
        None => BOTTOM_PRIORITY.to_string(),
    }
}

fn compare_alphabetically(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase().cmp(&right.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(definition_type: &str) -> XmlOverrideDefinitionKey {
        XmlOverrideDefinitionKey {
            context: "Normal".to_owned(),
            container: "items".to_owned(),
            definition_type: definition_type.to_owned(),
            identity: "sword".to_owned(),
        }
    }

    fn info(
        definition_type: &str,
        parameter: &str,
        value: &str,
        policy: &str,
        whole: bool,
    ) -> XmlOverrideTooltipInfo {
        XmlOverrideTooltipInfo {
            key: key(definition_type),
            parameter: parameter.to_owned(),
            value: value.to_owned(),
            is_whole_definition_conflict: whole,
            policies: vec![policy.to_owned()],
            equipment_variants: None,
            declaration_count: 1,
            has_vanilla_definition: Some(false),
            definition_source_count: 2,
            variant_competitions: None,
            variant_definition_type: None,
        }
    }

    fn source(name: &str, runtime: &str, info: XmlOverrideTooltipInfo) -> XmlOverrideTooltipSource {
        let mut source = XmlOverrideTooltipSource::new(name, Some(info));
        source.runtime_order_name = Some(runtime.to_owned());
        source
    }

    fn file(sources: Vec<XmlOverrideTooltipSource>) -> XmlOverrideTooltipFile {
        XmlOverrideTooltipFile::new("Normal\\items\\item\\sword", sources)
    }

    fn competition(
        left: &str,
        right: &str,
        interaction: XmlVariantInteraction,
    ) -> XmlVariantCompetition {
        XmlVariantCompetition {
            left_mod: left.to_owned(),
            right_mod: right.to_owned(),
            conditions_known: true,
            interaction,
        }
    }

    fn settings(
        entries: &[(&str, Option<bool>, bool, bool, Option<i32>)],
    ) -> Vec<XmlDefinitionOrderLoadSetting> {
        entries
            .iter()
            .map(
                |(name, enabled, known, external, priority)| XmlDefinitionOrderLoadSetting {
                    mod_name: (*name).to_owned(),
                    is_enabled: *enabled,
                    priority: *priority,
                    is_external: *external,
                    state_known: *known,
                },
            )
            .collect()
    }

    #[test]
    fn source_without_xml_metadata_uses_generic_fallback() {
        let file = file(vec![XmlOverrideTooltipSource::new("A", None)]);
        assert_eq!(
            describe_xml_override_source(&file, 0),
            "XML definition override: this source contributes to the conflicting definition."
        );
    }

    #[test]
    fn conflict_without_xml_sources_uses_generic_fallback() {
        let file = file(vec![XmlOverrideTooltipSource::new("A", None)]);
        assert_eq!(
            describe_xml_override_conflict(&file),
            "XML definition conflict: multiple sources declare the same definition."
        );
    }

    #[test]
    fn whole_definition_heading_and_replace_description() {
        let a = info("card", "[replace]", "whole definition", "replace", true);
        let b = info("card", "[replace]", "whole definition", "default", true);
        let file = file(vec![source("A", "dlc_a", a), source("B", "dlc_b", b)]);
        let text = describe_xml_override_conflict(&file);
        assert!(text.starts_with("card \"sword\" — whole definition."));
        assert!(text.contains("A (on_conflict=replace): replaces the whole definition."));
        assert!(text.contains("B (on_conflict=default): supplies this definition."));
    }

    #[test]
    fn parameter_heading_strips_all_leading_at_signs() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("item", "@@damage", "1", "default", false),
            ),
            source("B", "dlc_b", info("item", "@@damage", "2", "extend", false)),
        ]);
        assert!(describe_xml_override_conflict(&file).starts_with("item \"sword\" — damage."));
    }

    #[test]
    fn multiline_values_are_collapsed_like_string_replace_line_endings() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info(
                    "ability",
                    "power",
                    "one\r\ntwo\u{2028}three",
                    "default",
                    false,
                ),
            ),
            source(
                "B",
                "dlc_b",
                info("ability", "power", "other", "default", false),
            ),
        ]);
        assert!(describe_xml_override_conflict(&file).contains("one two three."));
    }

    #[test]
    fn hovered_source_is_moved_to_the_first_tooltip_position() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("ability", "power", "1", "default", false),
            ),
            source(
                "B",
                "dlc_b",
                info("ability", "power", "2", "default", false),
            ),
        ]);
        let text = describe_xml_override_source(&file, 1);
        assert!(text.starts_with("ability \"sword\" — power.\nB (on_conflict=default): 2."));
    }

    #[test]
    fn valid_load_order_filters_known_disabled_participating_sources() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("ability", "power", "1", "default", false),
            ),
            source(
                "B",
                "dlc_b",
                info("ability", "power", "2", "default", false),
            ),
        ])
        .with_load_order(true, settings(&[("B", Some(false), true, false, None)]));
        let text = describe_xml_override_conflict(&file);
        assert!(text.contains("A (on_conflict=default): 1."));
        assert!(!text.contains("B (on_conflict=default): 2."));
    }

    #[test]
    fn invalid_or_missing_load_order_keeps_all_sources_participating() {
        let sources = vec![
            source(
                "A",
                "dlc_a",
                info("ability", "power", "1", "default", false),
            ),
            source(
                "B",
                "dlc_b",
                info("ability", "power", "2", "default", false),
            ),
        ];
        let invalid = file(sources.clone())
            .with_load_order(false, settings(&[("B", Some(false), true, false, None)]));
        let missing = file(sources);
        assert!(describe_xml_override_conflict(&invalid).contains("B (on_conflict=default): 2."));
        assert!(describe_xml_override_conflict(&missing).contains("B (on_conflict=default): 2."));
    }

    #[test]
    fn external_source_is_not_disabled_by_same_named_conventional_setting() {
        let mut a = source(
            "A",
            "dlc_a",
            info("ability", "power", "1", "default", false),
        );
        a.source_directory = Some("/external/a".to_owned());
        let file =
            file(vec![a]).with_load_order(true, settings(&[("A", Some(false), true, false, None)]));
        assert!(describe_xml_override_conflict(&file).contains("A (on_conflict=default): 1."));
    }

    #[test]
    fn localization_callback_receives_english_templates() {
        let file = file(vec![XmlOverrideTooltipSource::new("A", None)]);
        let translated =
            describe_xml_override_conflict_with(&file, &|english| format!("T:{english}"));
        assert_eq!(
            translated,
            "T:XML definition conflict: multiple sources declare the same definition."
        );
    }

    #[test]
    fn localization_callback_formats_translated_placeholders() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("ability", "power", "1", "default", false),
            ),
            source(
                "B",
                "dlc_b",
                info("ability", "power", "2", "default", false),
            ),
        ]);
        let translated = describe_xml_override_conflict_with(&file, &|english| match english {
            "{0} \"{1}\" — {2}." => "{0} — {1} ({2})".to_owned(),
            "{0} (on_conflict={1}): {2}." => "{0}: {2} [{1}]".to_owned(),
            other => other.to_owned(),
        });
        assert!(translated.starts_with("ability — sword (power)"));
        assert!(translated.contains("A: 1 [default]"));
    }

    #[test]
    fn equipment_details_deduplicate_templates_in_first_seen_order() {
        let mut a = info("item", "variants", "", "default", false);
        a.equipment_variants = Some(XmlEquipmentVariants {
            rules: vec![
                crate::xml_equipment_variant_analysis::XmlEquipmentRule {
                    equip_template: "armor".to_owned(),
                    items: vec![],
                },
                crate::xml_equipment_variant_analysis::XmlEquipmentRule {
                    equip_template: "gloves".to_owned(),
                    items: vec![],
                },
                crate::xml_equipment_variant_analysis::XmlEquipmentRule {
                    equip_template: "armor".to_owned(),
                    items: vec![],
                },
            ],
        });
        let b = info("item", "variants", "", "default", false);
        let file = file(vec![source("A", "dlc_a", a), source("B", "dlc_b", b)]);
        let text = describe_xml_override_conflict(&file);
        assert!(text.contains("equip_template=\"armor\", \"gloves\""));
    }

    #[test]
    fn empty_item_list_explains_that_item_owned_rules_are_cleared() {
        let mut a = info("item", "variants", "", "default", false);
        a.variant_definition_type = Some("item".to_owned());
        a.equipment_variants = Some(XmlEquipmentVariants::default());
        let b = info("item", "variants", "", "default", false);
        let file = file(vec![source("A", "dlc_a", a), source("B", "dlc_b", b)]);
        assert!(describe_xml_override_conflict(&file)
            .contains("empty item appearance list (clears item-owned rules)"));
    }

    #[test]
    fn empty_extension_list_explains_that_earlier_rules_remain() {
        let mut a = info("item", "variants", "", "extend", false);
        a.variant_definition_type = Some("item_extension".to_owned());
        a.equipment_variants = Some(XmlEquipmentVariants::default());
        let b = info("item", "variants", "", "extend", false);
        let file = file(vec![source("A", "dlc_a", a), source("B", "dlc_b", b)]);
        assert!(describe_xml_override_conflict(&file)
            .contains("empty appearance list (keeps earlier rules)"));
    }

    #[test]
    fn variant_without_competition_projection_reports_uncomparable_conditions() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("item", "variants", "a", "default", false),
            ),
            source(
                "B",
                "dlc_b",
                info("item", "variants", "b", "default", false),
            ),
        ]);
        assert!(describe_xml_override_conflict(&file).contains(
            "These appearance rules differ; their equipment conditions could not be compared."
        ));
    }

    fn variant_file(interaction: XmlVariantInteraction) -> XmlOverrideTooltipFile {
        let mut a = info("item", "variants", "a", "extend", false);
        let mut b = info("item", "variants", "b", "extend", false);
        let a_type = if interaction == XmlVariantInteraction::ExtensionOverItem {
            "item"
        } else {
            "item_extension"
        };
        let b_type = if interaction == XmlVariantInteraction::ExtensionOverItem {
            "item_extension"
        } else if interaction == XmlVariantInteraction::ItemLists {
            // An item-list pair compares two item-owned appearance lists.
            "item"
        } else {
            "item_extension"
        };
        a.variant_definition_type = Some(a_type.to_owned());
        b.variant_definition_type = Some(b_type.to_owned());
        a.variant_competitions = Some(vec![competition("A", "B", interaction)]);
        let mut file = file(vec![source("A", "dlc_a", a), source("B", "dlc_b", b)]);
        if interaction == XmlVariantInteraction::ExtensionOverItem {
            // The item list is a single active item declaration; the extension
            // has its own source and wins when the pair is active.
            file.sources[0].xml_override_info.as_mut().unwrap().policies =
                vec!["default".to_owned()];
            file.sources[0]
                .xml_override_info
                .as_mut()
                .unwrap()
                .has_vanilla_definition = Some(false);
            file.sources[0]
                .xml_override_info
                .as_mut()
                .unwrap()
                .definition_source_count = 1;
        }
        file
    }

    #[test]
    fn equipment_rule_summary_and_technical_order_are_reported() {
        let file = variant_file(XmlVariantInteraction::EquipmentRules);
        let summary = describe_xml_variant_priority(&file, None, None, false, &|v| v.to_owned());
        let details = describe_xml_variant_priority(&file, None, None, true, &|v| v.to_owned());
        assert!(summary[0].contains("appearance wins over"));
        assert!(details[0].starts_with("XML order:"));
    }

    #[test]
    fn item_list_summary_identifies_the_selected_list() {
        let file = variant_file(XmlVariantInteraction::ItemLists);
        let summary = describe_xml_variant_priority(&file, None, None, false, &|v| v.to_owned());
        assert!(summary[0].contains("item appearance list is used"));
    }

    #[test]
    fn extension_over_item_has_fixed_semantic_precedence() {
        let file = variant_file(XmlVariantInteraction::ExtensionOverItem);
        let summary = describe_xml_variant_priority(&file, None, None, false, &|v| v.to_owned());
        let details = describe_xml_variant_priority(&file, None, None, true, &|v| v.to_owned());
        assert!(summary[0].contains("item_extension appearance wins"));
        assert!(details[0].contains("regardless of DLC registration order"));
    }

    #[test]
    fn disabled_variant_pairs_are_omitted() {
        let file = variant_file(XmlVariantInteraction::EquipmentRules)
            .with_load_order(true, settings(&[("B", Some(false), true, false, None)]));
        assert_eq!(
            describe_xml_variant_priority(&file, None, None, false, &|v| v.to_owned()),
            vec!["No competing pair is enabled."]
        );
    }

    #[test]
    fn invalid_current_order_marks_pair_result_unavailable() {
        let file =
            variant_file(XmlVariantInteraction::EquipmentRules).with_load_order(false, vec![]);
        let text = describe_xml_variant_priority(&file, None, None, false, &|v| v.to_owned());
        assert!(text[0].contains("winner between A and B is unknown"));
    }

    #[test]
    fn hovered_variant_source_limits_pair_descriptions_by_name() {
        let mut file = variant_file(XmlVariantInteraction::EquipmentRules);
        let mut c = info("item", "variants", "c", "extend", false);
        c.variant_definition_type = Some("item_extension".to_owned());
        file.sources.push(source("C", "dlc_c", c));
        file.sources[0]
            .xml_override_info
            .as_mut()
            .unwrap()
            .variant_competitions = Some(vec![
            competition("A", "B", XmlVariantInteraction::EquipmentRules),
            competition("B", "C", XmlVariantInteraction::EquipmentRules),
        ]);
        let text = describe_xml_variant_priority(&file, Some(1), None, false, &|v| v.to_owned());
        // Two pair descriptions plus the shared fixed-order note (C# yields it
        // separately when every active pair has a fixed order).
        assert_eq!(text.len(), 3);
        assert!(text[2].contains("internal DLC names"));
        assert!(text.iter().all(|line| !line.contains("A and C")));
    }

    #[test]
    fn priority_describes_extension_before_default() {
        let mut a = info("item", "@damage", "1", "extend", false);
        let mut b = info("item", "@damage", "2", "default", false);
        a.has_vanilla_definition = Some(false);
        b.has_vanilla_definition = Some(false);
        let file = file(vec![
            source("Extension", "dlc_a", a),
            source("Default", "dlc_z", b),
        ]);
        let lines = describe_xml_override_priority(&file, None, None, &|v| v.to_owned());
        assert!(lines[0].contains("extend is registered before"));
    }

    #[test]
    fn priority_describes_vanilla_default_retained() {
        let mut a = info("item", "@damage", "1", "default", false);
        a.has_vanilla_definition = Some(true);
        a.definition_source_count = 1;
        let file = file(vec![source("A", "dlc_a", a)]);
        assert_eq!(
            describe_xml_override_priority(&file, None, None, &|v| v.to_owned()),
            vec!["The game's existing default definition is retained."]
        );
    }

    #[test]
    fn priority_describes_existing_definition_extended() {
        let mut a = info("item", "@damage", "1", "extend", false);
        a.has_vanilla_definition = Some(true);
        a.definition_source_count = 1;
        let file = file(vec![source("A", "dlc_a", a)]);
        assert_eq!(
            describe_xml_override_priority(&file, None, None, &|v| v.to_owned()),
            vec!["A extends the game's existing item definition."]
        );
    }

    #[test]
    fn priority_describes_default_retained() {
        let mut a = info("item", "@damage", "1", "default", false);
        let mut b = info("item", "@damage", "2", "default", false);
        a.definition_source_count = 2;
        b.definition_source_count = 2;
        let file = file(vec![source("A", "dlc_a", a), source("B", "dlc_b", b)]);
        let lines = describe_xml_override_priority(&file, None, None, &|v| v.to_owned());
        assert!(lines[0].contains("first default definition from A is retained"));
    }

    #[test]
    fn priority_describes_extended_default_source() {
        let a = info("item", "@damage", "1", "default", false);
        let b = info("item", "@damage", "2", "extend", false);
        let file = file(vec![source("A", "dlc_a", a), source("B", "dlc_z", b)]);
        let lines = describe_xml_override_priority(&file, None, None, &|v| v.to_owned());
        assert_eq!(lines, vec!["B extends the default definition from A."]);
    }

    #[test]
    fn priority_reports_the_only_enabled_source() {
        let file = file(vec![source(
            "A",
            "dlc_a",
            info("ability", "power", "1", "default", false),
        )])
        .with_category(CategoryId::Xml);
        assert_eq!(
            describe_xml_override_priority(&file, None, None, &|v| v.to_owned()),
            vec!["A is the only enabled source."]
        );
    }

    #[test]
    fn priority_reports_mod_io_over_conventional_dlc() {
        let mut a = source(
            "ModIO",
            "external",
            info("ability", "power", "1", "default", false),
        );
        a.source_directory = Some("/external/ModIO".to_owned());
        let b = source(
            "Conventional",
            "dlc_b",
            info("ability", "power", "2", "default", false),
        );
        let file = file(vec![a, b]).with_category(CategoryId::Xml);
        let settings = settings(&[
            ("ModIO", Some(true), true, true, Some(5)),
            ("Conventional", Some(true), true, false, None),
        ]);
        let lines = describe_xml_override_priority(&file, None, Some(&settings), &|v| v.to_owned());
        assert!(lines[0].contains("Mod.io over conventional DLC"));
    }

    #[test]
    fn priority_reports_mod_io_numeric_priorities() {
        let mut a = source("ModA", "a", info("ability", "power", "1", "default", false));
        let mut b = source("ModB", "b", info("ability", "power", "2", "default", false));
        a.source_directory = Some("/external/a".to_owned());
        b.source_directory = Some("/external/b".to_owned());
        let file = file(vec![a, b]).with_category(CategoryId::Xml);
        let settings = settings(&[
            ("ModA", Some(true), true, true, Some(10)),
            ("ModB", Some(true), true, true, Some(20)),
        ]);
        let lines = describe_xml_override_priority(&file, None, Some(&settings), &|v| v.to_owned());
        assert!(lines[0].contains("Mod.io Priority 10 vs 20"));
    }

    #[test]
    fn priority_conventional_explanation_uses_runtime_dlc_names() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("ability", "power", "1", "default", false),
            ),
            source(
                "B",
                "dlc_z",
                info("ability", "power", "2", "default", false),
            ),
        ])
        .with_category(CategoryId::Xml);
        let lines = describe_xml_override_priority(&file, None, None, &|v| v.to_owned());
        assert!(lines[0].contains("XML DLC name \"dlc_z\" sorts after \"dlc_a\""));
    }

    #[test]
    fn invalid_load_order_suppresses_general_priority_explanation() {
        let file = file(vec![
            source(
                "A",
                "dlc_a",
                info("ability", "power", "1", "default", false),
            ),
            source(
                "B",
                "dlc_z",
                info("ability", "power", "2", "default", false),
            ),
        ])
        .with_category(CategoryId::Xml)
        .with_load_order(false, vec![]);
        assert!(describe_xml_override_priority(&file, None, None, &|v| v.to_owned()).is_empty());
    }

    #[test]
    fn from_conflict_preserves_scanner_metadata_and_policy() {
        let conflict = XmlOverrideConflict {
            key: key("item"),
            parameter: "@damage".to_owned(),
            is_whole_definition_replacement: false,
            sources: vec![XmlOverrideConflictSource {
                source: crate::xml_equipment_variant_analysis::XmlOverrideSource {
                    mod_name: "ModA".to_owned(),
                    bundle_path: "content\\bundles\\base.bundle".to_owned(),
                    resource_path: "dlc/dlc_moda/content/items.xml".to_owned(),
                    dlc_name: "dlc_moda".to_owned(),
                    source_directory: Some("/external/mod-a".to_owned()),
                    origin: None,
                    mod_io_id: 77,
                },
                conflict_mode: "extend".to_owned(),
                value: "10".to_owned(),
                resource_paths: vec!["dlc/dlc_moda/content/items.xml".to_owned()],
                conflict_modes: vec!["default".to_owned(), "extend".to_owned()],
                equipment_variants: None,
                declaration_count: 2,
                variant_definition_type: Some("item".to_owned()),
            }],
            variant_competitions: None,
        };
        let file =
            XmlOverrideTooltipFile::from_conflict(&conflict, Some(true), 3, Some(true), vec![]);
        assert_eq!(file.relative_path, conflict.display_path());
        assert_eq!(file.sources.len(), 1);
        let source = &file.sources[0];
        assert_eq!(source.name, "ModA");
        assert_eq!(source.runtime_order_name.as_deref(), Some("dlc_moda"));
        assert!(source.is_external());
        assert_eq!(source.mod_io_id, 77);
        let info = source.xml_override_info.as_ref().unwrap();
        assert_eq!(
            info.policies,
            vec!["default".to_owned(), "extend".to_owned()]
        );
        assert_eq!(info.has_vanilla_definition, Some(true));
        assert_eq!(info.definition_source_count, 3);
        assert_eq!(info.declaration_count, 2);
        assert_eq!(info.variant_definition_type.as_deref(), Some("item"));
    }
}
