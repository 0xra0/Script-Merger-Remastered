//! XML item-definition/extension load-order diagnostics.
//!
//! This is the UI-independent counterpart of
//! `FileIndex/XmlDefinitionOrderDiagnostics.cs`. It creates synthetic
//! definition-order inputs only for the unambiguous two-mod, one-declaration
//! case, then formats warnings from a captured load-order snapshot. XML
//! parsing and the general XML override scanner remain separate.

use crate::mod_file_categories::CategoryId;
use crate::xml_equipment_variant_analysis::{XmlOverrideDefinition, XmlOverrideDefinitionKey};
use crate::xml_override_policy::XmlVariantCompetition;
use std::cmp::Ordering;

const NEWLINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// The subset of `XmlOverrideTooltipInfo` created by `CreateInputs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDefinitionOrderTooltipInfo {
    pub key: XmlOverrideDefinitionKey,
    pub parameter: String,
    pub value: String,
    pub is_whole_definition_conflict: bool,
    pub policies: Vec<String>,
    /// C# `XmlOverrideTooltipInfo.HasVanillaDefinition` defaults to `false`.
    pub has_vanilla_definition: Option<bool>,
    pub definition_source_count: usize,
    pub declaration_count: usize,
    pub variant_definition_type: Option<String>,
    /// Pairwise equipment-rule competitions captured by the XML analyzer.
    pub variant_competitions: Option<Vec<XmlVariantCompetition>>,
}

/// A generated `FileHash` projection used by the definition-order warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDefinitionOrderSource {
    pub name: String,
    pub runtime_order_name: Option<String>,
    pub source_directory: Option<String>,
    pub origin: Option<String>,
    pub mod_io_id: i64,
    pub xml_override_info: XmlDefinitionOrderTooltipInfo,
}

/// Synthetic `ModFile` input created for one XML item identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDefinitionOrderInput {
    /// The C# `ModFile.RelativePath`, which is the four-part comparison key.
    pub relative_path: String,
    pub category: CategoryId,
    pub mods: Vec<XmlDefinitionOrderSource>,
}

/// The load-setting fields read by `ResolveXmlOverridePolicyForSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDefinitionOrderLoadSetting {
    pub mod_name: String,
    pub is_enabled: Option<bool>,
    pub priority: Option<i32>,
    pub is_external: bool,
    pub state_known: bool,
}

impl XmlDefinitionOrderLoadSetting {
    pub fn new(mod_name: impl Into<String>, is_enabled: Option<bool>) -> Self {
        Self {
            mod_name: mod_name.into(),
            is_enabled,
            priority: None,
            is_external: false,
            state_known: true,
        }
    }
}

/// Outcomes used by the C# `XmlOverrideOutcome` policy resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XmlDefinitionOrderOutcome {
    Unresolved,
    NoEnabledSource,
    SingleSource,
    RuntimeOrder,
    EquipmentVariants,
    DefaultRetained,
    VanillaDefaultRetained,
    ExistingDefinitionExtended,
    Extended,
    ExtensionBeforeDefault,
    DisabledDefaultDefinition,
}

impl Default for XmlDefinitionOrderOutcome {
    fn default() -> Self {
        Self::Unresolved
    }
}

impl XmlDefinitionOrderOutcome {
    fn csharp_order(self) -> u8 {
        match self {
            Self::Unresolved => 0,
            Self::NoEnabledSource => 1,
            Self::SingleSource => 2,
            Self::RuntimeOrder => 3,
            Self::EquipmentVariants => 4,
            Self::DefaultRetained => 5,
            Self::VanillaDefaultRetained => 6,
            Self::ExistingDefinitionExtended => 7,
            Self::Extended => 8,
            Self::ExtensionBeforeDefault => 9,
            Self::DisabledDefaultDefinition => 10,
        }
    }
}

/// Result of resolving one generated definition-order input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlDefinitionOrderResolution {
    pub resolved: bool,
    pub winner: Option<String>,
    pub outcome: XmlDefinitionOrderOutcome,
    pub default_source: Option<String>,
    pub extension_source: Option<String>,
}

impl XmlDefinitionOrderResolution {
    pub(crate) fn new(
        resolved: bool,
        winner: Option<String>,
        outcome: XmlDefinitionOrderOutcome,
        default_source: Option<String>,
        extension_source: Option<String>,
    ) -> Self {
        Self {
            resolved,
            winner,
            outcome,
            default_source,
            extension_source,
        }
    }

    pub(crate) fn unresolved() -> Self {
        Self::new(
            false,
            None,
            XmlDefinitionOrderOutcome::Unresolved,
            None,
            None,
        )
    }
}

/// Port `XmlDefinitionOrderDiagnostics.CreateInputs`.
///
/// A warning input is emitted only when one item identity has exactly two
/// case-insensitively distinct source mods, exactly one declaration per mod,
/// and one `default` plus one `extend` conflict mode. Source and group order
/// follow the input enumeration, as in LINQ `GroupBy`.
pub fn create_xml_definition_order_inputs(
    definitions: &[XmlOverrideDefinition],
) -> Vec<XmlDefinitionOrderInput> {
    let mut groups: Vec<(String, Vec<&XmlOverrideDefinition>)> = Vec::new();

    for definition in definitions
        .iter()
        .filter(|value| value.key.definition_type == "item")
    {
        let comparison_key = definition.key.comparison_key();
        let folded_key = ordinal_ignore_case_key(&comparison_key);
        if let Some((_, group)) = groups
            .iter_mut()
            .find(|(key, _)| ordinal_ignore_case_key(key) == folded_key)
        {
            group.push(definition);
        } else {
            groups.push((comparison_key, vec![definition]));
        }
    }

    let mut result = Vec::new();
    for (comparison_key, group) in groups {
        let mut source_groups: Vec<(String, Vec<&XmlOverrideDefinition>)> = Vec::new();
        for declaration in &group {
            let source_name = declaration.source.mod_name.clone();
            let folded_name = ordinal_ignore_case_key(&source_name);
            if let Some((_, declarations)) = source_groups
                .iter_mut()
                .find(|(name, _)| ordinal_ignore_case_key(name) == folded_name)
            {
                declarations.push(*declaration);
            } else {
                source_groups.push((source_name, vec![*declaration]));
            }
        }

        if source_groups.len() != 2 || source_groups.iter().any(|(_, values)| values.len() != 1) {
            continue;
        }

        let pair = [source_groups[0].1[0], source_groups[1].1[0]];
        let modes = [definition_mode(pair[0]), definition_mode(pair[1])];
        if !modes.iter().any(|mode| mode == "default") || !modes.iter().any(|mode| mode == "extend")
        {
            continue;
        }

        let shared_key = group[0].key.clone();
        let mods = pair
            .iter()
            .zip(modes.iter())
            .map(|(declaration, mode)| XmlDefinitionOrderSource {
                name: declaration.source.mod_name.clone(),
                runtime_order_name: Some(declaration.source.dlc_name.clone()),
                source_directory: declaration.source.source_directory.clone(),
                origin: declaration.source.origin.clone(),
                mod_io_id: declaration.source.mod_io_id,
                xml_override_info: XmlDefinitionOrderTooltipInfo {
                    key: shared_key.clone(),
                    parameter: "@definition_order".to_owned(),
                    value: String::new(),
                    is_whole_definition_conflict: false,
                    policies: vec![mode.clone()],
                    has_vanilla_definition: Some(false),
                    definition_source_count: 0,
                    declaration_count: 1,
                    variant_definition_type: None,
                    variant_competitions: None,
                },
            })
            .collect();

        result.push(XmlDefinitionOrderInput {
            relative_path: comparison_key,
            category: CategoryId::XmlDefinitionOverride,
            mods,
        });
    }

    result
}

fn definition_mode(definition: &XmlOverrideDefinition) -> String {
    if definition.conflict_mode.trim().is_empty() {
        "default".to_owned()
    } else {
        definition.conflict_mode.clone()
    }
}

/// Resolve one synthetic input using the definition-order branch of
/// `CustomLoadOrder.ResolveXmlOverridePolicyForSettings`.
pub fn resolve_xml_definition_order(
    input: &XmlDefinitionOrderInput,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> XmlDefinitionOrderResolution {
    crate::xml_override_policy::resolve_xml_override_policy(Some(input), settings)
}

pub(crate) fn enabled_sources(
    input: &XmlDefinitionOrderInput,
    settings: &[XmlDefinitionOrderLoadSetting],
) -> Option<Vec<usize>> {
    let mut enabled = Vec::new();
    for (index, source) in input.mods.iter().enumerate() {
        let setting = find_setting(settings, &source.name);
        let Some(setting) = setting else {
            if source_is_external(source) {
                return None;
            }
            enabled.push(index);
            continue;
        };

        if !has_known_state(setting) {
            return None;
        }
        if setting.is_enabled == Some(true) {
            enabled.push(index);
        }
    }
    Some(enabled)
}

pub(crate) fn resolve_single_source(
    input: &XmlDefinitionOrderInput,
    active_index: usize,
) -> XmlDefinitionOrderResolution {
    let active = &input.mods[active_index];
    let info = &active.xml_override_info;
    let is_item_parameter = info.key.definition_type == "item"
        && (info.parameter.starts_with('@') || info.parameter == "variants");
    let valid_policy =
        info.policies.len() == 1 && matches!(info.policies[0].as_str(), "default" | "extend");

    if input.category == CategoryId::XmlDefinitionOverride
        && is_item_parameter
        && info.variant_definition_type.as_deref() != Some("item_extension")
        && !info.is_whole_definition_conflict
        && valid_policy
    {
        let Some(has_vanilla) = info.has_vanilla_definition else {
            return XmlDefinitionOrderResolution::unresolved();
        };
        if info.definition_source_count > input.mods.len() {
            return XmlDefinitionOrderResolution::unresolved();
        }

        if has_vanilla {
            if info.policies[0] == "default" {
                return XmlDefinitionOrderResolution::new(
                    true,
                    None,
                    XmlDefinitionOrderOutcome::VanillaDefaultRetained,
                    None,
                    None,
                );
            }
            return XmlDefinitionOrderResolution::new(
                true,
                Some(active.name.clone()),
                XmlDefinitionOrderOutcome::ExistingDefinitionExtended,
                None,
                Some(active.name.clone()),
            );
        }

        if info.policies[0] == "extend" && input.mods.len() == 2 {
            if let Some(disabled_default) = input.mods.iter().enumerate().find(|(index, source)| {
                *index != active_index
                    && source.xml_override_info.variant_definition_type.as_deref()
                        != Some("item_extension")
                    && source.xml_override_info.policies.len() == 1
                    && source.xml_override_info.policies[0] == "default"
            }) {
                return XmlDefinitionOrderResolution::new(
                    false,
                    None,
                    XmlDefinitionOrderOutcome::DisabledDefaultDefinition,
                    Some(disabled_default.1.name.clone()),
                    Some(active.name.clone()),
                );
            }
        }
    }

    XmlDefinitionOrderResolution::new(
        true,
        Some(active.name.clone()),
        XmlDefinitionOrderOutcome::SingleSource,
        None,
        None,
    )
}

pub(crate) fn resolve_item_parameter_policies(
    input: &XmlDefinitionOrderInput,
    enabled: &[usize],
    settings: &[XmlDefinitionOrderLoadSetting],
) -> XmlDefinitionOrderResolution {
    let Some(first_index) = enabled.first().copied() else {
        return XmlDefinitionOrderResolution::unresolved();
    };
    let first = &input.mods[first_index].xml_override_info;

    let comparable = enabled.iter().all(|index| {
        let info = &input.mods[*index].xml_override_info;
        info.key == first.key
            && info.parameter == first.parameter
            && !info.is_whole_definition_conflict
            && info.declaration_count == 1
            && info.policies.len() == 1
            && matches!(info.policies[0].as_str(), "default" | "extend")
    });
    if !comparable {
        if std::env::var("DBG_POLICY").is_ok() {
            for index in enabled {
                let info = &input.mods[*index].xml_override_info;
                eprintln!(
                    "DBG not-comparable idx={} key={:?} param={:?} whole={} decl={} policies={:?}",
                    index,
                    info.key,
                    info.parameter,
                    info.is_whole_definition_conflict,
                    info.declaration_count,
                    info.policies
                );
            }
        }
        return XmlDefinitionOrderResolution::unresolved();
    }

    let all_extend = enabled
        .iter()
        .all(|index| input.mods[*index].xml_override_info.policies[0] == "extend");
    let has_external = enabled.iter().any(|index| {
        let source = &input.mods[*index];
        source_is_external(source)
            || find_setting(settings, &source.name).is_some_and(|setting| setting.is_external)
    });

    let mut priority_order = enabled.to_vec();
    priority_order.sort_by(|left, right| {
        compare_xml_sources(settings, &input.mods[*left], &input.mods[*right])
    });

    if has_external {
        return if all_extend {
            XmlDefinitionOrderResolution::new(
                true,
                Some(input.mods[priority_order[0]].name.clone()),
                XmlDefinitionOrderOutcome::RuntimeOrder,
                None,
                None,
            )
        } else {
            XmlDefinitionOrderResolution::unresolved()
        };
    }

    let mut runtime_names = Vec::new();
    for index in enabled {
        let source = &input.mods[*index];
        let runtime_name = source
            .runtime_order_name
            .as_deref()
            .unwrap_or(source.name.as_str());
        let folded = ordinal_ignore_case_key(runtime_name);
        if runtime_names.contains(&folded) {
            return XmlDefinitionOrderResolution::unresolved();
        }
        runtime_names.push(folded);
    }

    let mut registration_order = priority_order;
    registration_order.reverse();

    if all_extend {
        return XmlDefinitionOrderResolution::new(
            true,
            Some(input.mods[registration_order[0]].name.clone()),
            XmlDefinitionOrderOutcome::Extended,
            None,
            None,
        );
    }

    if enabled.iter().any(|index| {
        let info = &input.mods[*index].xml_override_info;
        info.has_vanilla_definition.is_none()
            || (info.definition_source_count > 0 && info.definition_source_count != enabled.len())
    }) {
        return XmlDefinitionOrderResolution::unresolved();
    }

    let has_vanilla = enabled
        .iter()
        .any(|index| input.mods[*index].xml_override_info.has_vanilla_definition == Some(true));
    let all_default = enabled
        .iter()
        .all(|index| input.mods[*index].xml_override_info.policies[0] == "default");

    if all_default {
        return if has_vanilla {
            XmlDefinitionOrderResolution::new(
                true,
                None,
                XmlDefinitionOrderOutcome::VanillaDefaultRetained,
                None,
                None,
            )
        } else {
            XmlDefinitionOrderResolution::new(
                true,
                Some(input.mods[registration_order[0]].name.clone()),
                XmlDefinitionOrderOutcome::DefaultRetained,
                Some(input.mods[registration_order[0]].name.clone()),
                None,
            )
        };
    }

    if registration_order.len() != 2 {
        return XmlDefinitionOrderResolution::unresolved();
    }

    let defaults: Vec<usize> = registration_order
        .iter()
        .copied()
        .filter(|index| input.mods[*index].xml_override_info.policies[0] == "default")
        .collect();
    let extensions: Vec<usize> = registration_order
        .iter()
        .copied()
        .filter(|index| input.mods[*index].xml_override_info.policies[0] == "extend")
        .collect();
    if defaults.len() != 1 || extensions.len() != 1 {
        return XmlDefinitionOrderResolution::unresolved();
    }

    let default_source = &input.mods[defaults[0]].name;
    let extension_source = &input.mods[extensions[0]].name;
    if has_vanilla {
        return XmlDefinitionOrderResolution::new(
            true,
            Some(extension_source.to_string()),
            XmlDefinitionOrderOutcome::ExistingDefinitionExtended,
            None,
            Some(extension_source.to_string()),
        );
    }

    if registration_order[0] == defaults[0] {
        XmlDefinitionOrderResolution::new(
            true,
            Some(extension_source.to_string()),
            XmlDefinitionOrderOutcome::Extended,
            Some(default_source.to_string()),
            Some(extension_source.to_string()),
        )
    } else {
        XmlDefinitionOrderResolution::new(
            false,
            None,
            XmlDefinitionOrderOutcome::ExtensionBeforeDefault,
            Some(default_source.to_string()),
            Some(extension_source.to_string()),
        )
    }
}

/// Format the warnings using the C# English fallback strings.
pub fn format_xml_definition_order_diagnostics(
    files: &[XmlDefinitionOrderInput],
    settings: &[XmlDefinitionOrderLoadSetting],
) -> Vec<String> {
    format_xml_definition_order_diagnostics_with(files, settings, |_, fallback, arguments| {
        format_fallback(fallback, arguments)
    })
}

/// Format warnings through the application's localization service.
///
/// The callback receives the C# resource key, English fallback and positional
/// arguments. It should return the fully localized/formatted string.
pub fn format_xml_definition_order_diagnostics_with<F>(
    files: &[XmlDefinitionOrderInput],
    settings: &[XmlDefinitionOrderLoadSetting],
    mut localize: F,
) -> Vec<String>
where
    F: FnMut(&str, &str, &[&str]) -> String,
{
    struct Issue<'a> {
        file: &'a XmlDefinitionOrderInput,
    }
    struct Group<'a> {
        outcome: XmlDefinitionOrderOutcome,
        extension_source: String,
        default_source: String,
        issues: Vec<Issue<'a>>,
    }

    let mut groups: Vec<Group<'_>> = Vec::new();
    for file in files
        .iter()
        .filter(|file| file.category == CategoryId::XmlDefinitionOverride)
    {
        let resolution = resolve_xml_definition_order(file, settings);
        let outcome = resolution.outcome;
        if !matches!(
            outcome,
            XmlDefinitionOrderOutcome::ExtensionBeforeDefault
                | XmlDefinitionOrderOutcome::DisabledDefaultDefinition
        ) {
            continue;
        }
        let (Some(extension_source), Some(default_source)) = (
            resolution.extension_source.clone(),
            resolution.default_source.clone(),
        ) else {
            continue;
        };

        if let Some(group) = groups.iter_mut().find(|group| {
            group.outcome == outcome
                && group.extension_source == extension_source
                && group.default_source == default_source
        }) {
            group.issues.push(Issue { file });
        } else {
            groups.push(Group {
                outcome,
                extension_source,
                default_source,
                issues: vec![Issue { file }],
            });
        }
    }

    groups.sort_by(|left, right| {
        ordinal_ignore_case_cmp(&left.extension_source, &right.extension_source)
            .then_with(|| ordinal_ignore_case_cmp(&left.default_source, &right.default_source))
            .then_with(|| {
                left.outcome
                    .csharp_order()
                    .cmp(&right.outcome.csharp_order())
            })
    });

    let mut result = Vec::new();
    for group in groups {
        let explanation = if group.outcome == XmlDefinitionOrderOutcome::DisabledDefaultDefinition {
            localize(
                "XmlDefinitionDiagnostics",
                "The default definitions from {0} are disabled. {1} extends the following items.\nEnable {0} before using the extension.",
                &[group.default_source.as_str(), group.extension_source.as_str()],
            )
        } else {
            localize(
                "XmlDefinitionDiagnostics",
                "{0} extends the following items before {1} defines them. Some item properties may be missing.",
                &[group.extension_source.as_str(), group.default_source.as_str()],
            )
        };
        let header = localize("XmlDefinitionDiagnostics", "XML definition order", &[]);
        let mut lines = vec![header, normalize_line_endings(&explanation)];

        let mut items: Vec<String> = Vec::new();
        for issue in &group.issues {
            if let Some(first) = issue.file.mods.first() {
                let identity = first.xml_override_info.key.identity.clone();
                if !items
                    .iter()
                    .any(|existing| ordinal_ignore_case_eq(existing, &identity))
                {
                    items.push(identity);
                }
            }
        }
        items.sort_by(|left, right| ordinal_ignore_case_cmp(left, right));
        lines.push(String::new());
        lines.extend(items.into_iter().map(|name| format!("  - {name}")));
        result.push(lines.join(NEWLINE));
    }

    result
}

fn format_fallback(fallback: &str, arguments: &[&str]) -> String {
    let mut result = fallback.to_owned();
    for (index, argument) in arguments.iter().enumerate() {
        result = result.replace(&format!("{{{index}}}"), argument);
    }
    result
}

fn normalize_line_endings(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                result.push_str(NEWLINE);
            }
            '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}' => result.push_str(NEWLINE),
            other => result.push(other),
        }
    }
    result
}

pub(crate) fn find_setting<'a>(
    settings: &'a [XmlDefinitionOrderLoadSetting],
    name: &str,
) -> Option<&'a XmlDefinitionOrderLoadSetting> {
    settings
        .iter()
        .find(|setting| ordinal_ignore_case_eq(&setting.mod_name, name))
}

pub(crate) fn has_known_state(setting: &XmlDefinitionOrderLoadSetting) -> bool {
    setting.state_known && setting.is_enabled.is_some()
}

pub(crate) fn source_is_external(source: &XmlDefinitionOrderSource) -> bool {
    source
        .source_directory
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
}

pub(crate) fn compare_xml_sources(
    settings: &[XmlDefinitionOrderLoadSetting],
    left: &XmlDefinitionOrderSource,
    right: &XmlDefinitionOrderSource,
) -> Ordering {
    let left_setting = find_setting(settings, &left.name);
    let right_setting = find_setting(settings, &right.name);
    let left_disabled = left_setting
        .is_some_and(|setting| setting.state_known && setting.is_enabled == Some(false));
    let right_disabled = right_setting
        .is_some_and(|setting| setting.state_known && setting.is_enabled == Some(false));

    if left_disabled != right_disabled {
        return if left_disabled {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }

    let left_external =
        source_is_external(left) || left_setting.is_some_and(|setting| setting.is_external);
    let right_external =
        source_is_external(right) || right_setting.is_some_and(|setting| setting.is_external);
    if left_external != right_external {
        return if left_external {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }

    if left_external {
        return match (
            left_setting.and_then(|setting| setting.priority),
            right_setting.and_then(|setting| setting.priority),
        ) {
            (Some(left), Some(right)) => left.cmp(&right),
            _ => Ordering::Equal,
        };
    }

    let left_order_name = left.runtime_order_name.as_deref().unwrap_or(&left.name);
    let right_order_name = right.runtime_order_name.as_deref().unwrap_or(&right.name);
    let fallback = compare_alphabetically(right_order_name, left_order_name);
    if fallback != Ordering::Equal {
        fallback
    } else {
        compare_alphabetically(&left.name, &right.name)
    }
}

fn compare_alphabetically(left: &str, right: &str) -> Ordering {
    left.to_lowercase()
        .encode_utf16()
        .cmp(right.to_lowercase().encode_utf16())
}

/// One-scalar invariant uppercase folding, matching the engine's other
/// `StringComparer.OrdinalIgnoreCase` projections without linguistic
/// multi-character expansions.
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

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> Ordering {
    ordinal_ignore_case_key(left)
        .encode_utf16()
        .cmp(ordinal_ignore_case_key(right).encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml_equipment_variant_analysis::{
        XmlOverrideDefinitionKey, XmlOverrideSource, XmlParameterMap,
    };

    fn definition(
        identity: &str,
        mode: &str,
        mod_name: &str,
        dlc_name: &str,
    ) -> XmlOverrideDefinition {
        let key = XmlOverrideDefinitionKey {
            context: "Normal".to_owned(),
            container: "items".to_owned(),
            definition_type: "item".to_owned(),
            identity: identity.to_owned(),
        };
        let mut value = XmlOverrideDefinition::new(key, mode, XmlParameterMap::new());
        value.source = XmlOverrideSource {
            mod_name: mod_name.to_owned(),
            bundle_path: "base.bundle".to_owned(),
            resource_path: "items.xml".to_owned(),
            dlc_name: dlc_name.to_owned(),
            source_directory: None,
            origin: Some("test-origin".to_owned()),
            mod_io_id: 42,
        };
        value
    }

    fn definitions(extension_dlc: &str, default_dlc: &str) -> Vec<XmlOverrideDefinition> {
        vec![
            definition("Sword", "extend", "mod_Extension", extension_dlc),
            definition("Sword", "default", "mod_Default", default_dlc),
            definition("Shield", "extend", "mod_Extension", extension_dlc),
            definition("Shield", "default", "mod_Default", default_dlc),
        ]
    }

    fn settings(
        extension: Option<bool>,
        default: Option<bool>,
    ) -> Vec<XmlDefinitionOrderLoadSetting> {
        vec![
            XmlDefinitionOrderLoadSetting::new("mod_Extension", extension),
            XmlDefinitionOrderLoadSetting::new("mod_Default", default),
        ]
    }

    fn inputs(extension_dlc: &str, default_dlc: &str) -> Vec<XmlDefinitionOrderInput> {
        create_xml_definition_order_inputs(&definitions(extension_dlc, default_dlc))
    }

    #[test]
    fn creates_one_input_for_each_two_source_item() {
        let created = inputs("dlc_a", "dlc_z");
        assert_eq!(created.len(), 2);
        assert_eq!(created[0].mods.len(), 2);
        assert_eq!(created[0].category, CategoryId::XmlDefinitionOverride);
    }

    #[test]
    fn ignores_non_item_definitions() {
        let mut value = definition("Sword", "extend", "mod_Extension", "dlc_a");
        value.key.definition_type = "item_extension".to_owned();
        let values = vec![
            value,
            definition("Sword", "default", "mod_Default", "dlc_z"),
        ];
        assert!(create_xml_definition_order_inputs(&values).is_empty());
    }

    #[test]
    fn ignores_three_distinct_mod_sources() {
        let values = vec![
            definition("Sword", "extend", "mod_A", "dlc_a"),
            definition("Sword", "default", "mod_B", "dlc_b"),
            definition("Sword", "extend", "mod_C", "dlc_c"),
        ];
        assert!(create_xml_definition_order_inputs(&values).is_empty());
    }

    #[test]
    fn ignores_multiple_declarations_from_one_source() {
        let values = vec![
            definition("Sword", "extend", "mod_A", "dlc_a"),
            definition("Sword", "extend", "mod_A", "dlc_a"),
            definition("Sword", "default", "mod_B", "dlc_b"),
        ];
        assert!(create_xml_definition_order_inputs(&values).is_empty());
    }

    #[test]
    fn whitespace_mode_is_default() {
        let values = vec![
            definition("Sword", "extend", "mod_A", "dlc_a"),
            definition("Sword", "  \t", "mod_B", "dlc_b"),
        ];
        let created = create_xml_definition_order_inputs(&values);
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].mods[1].xml_override_info.policies[0], "default");
    }

    #[test]
    fn conflict_modes_are_case_sensitive() {
        let values = vec![
            definition("Sword", "extend", "mod_A", "dlc_a"),
            definition("Sword", "Default", "mod_B", "dlc_b"),
        ];
        assert!(create_xml_definition_order_inputs(&values).is_empty());
    }

    #[test]
    fn item_comparison_key_grouping_is_case_insensitive() {
        let values = vec![
            definition("Sword", "extend", "mod_A", "dlc_a"),
            definition("sword", "default", "mod_B", "dlc_b"),
        ];
        let created = create_xml_definition_order_inputs(&values);
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].mods[0].xml_override_info.key.identity, "Sword");
    }

    #[test]
    fn source_grouping_is_case_insensitive_and_preserves_first_name() {
        let values = vec![
            definition("Sword", "extend", "MOD_A", "dlc_a"),
            definition("Sword", "default", "mod_b", "dlc_b"),
            definition("Sword", "extend", "mod_a", "dlc_a"),
        ];
        assert!(create_xml_definition_order_inputs(&values).is_empty());
        let valid = vec![
            definition("Sword", "extend", "MOD_A", "dlc_a"),
            definition("Sword", "default", "mod_b", "dlc_b"),
        ];
        let created = create_xml_definition_order_inputs(&valid);
        assert_eq!(created[0].mods[0].name, "MOD_A");
    }

    #[test]
    fn copies_source_metadata_and_tooltip_contract() {
        let created = inputs("dlc_a", "dlc_z");
        let source = &created[0].mods[0];
        assert_eq!(source.runtime_order_name.as_deref(), Some("dlc_a"));
        assert_eq!(source.origin.as_deref(), Some("test-origin"));
        assert_eq!(source.mod_io_id, 42);
        assert_eq!(source.xml_override_info.parameter, "@definition_order");
        assert_eq!(source.xml_override_info.value, "");
        assert!(!source.xml_override_info.is_whole_definition_conflict);
        assert_eq!(source.xml_override_info.has_vanilla_definition, Some(false));
        assert_eq!(source.xml_override_info.declaration_count, 1);
    }

    #[test]
    fn extension_registered_before_default_produces_warning() {
        let reports = format_xml_definition_order_diagnostics(&inputs("dlc_a", "dlc_z"), &[]);
        assert_eq!(reports.len(), 1);
        assert!(reports[0]
            .contains("mod_Extension extends the following items before mod_Default defines them"));
    }

    #[test]
    fn default_registered_before_extension_produces_no_warning() {
        assert!(format_xml_definition_order_diagnostics(&inputs("dlc_z", "dlc_a"), &[]).is_empty());
    }

    #[test]
    fn disabled_default_definition_produces_enablement_warning() {
        let reports = format_xml_definition_order_diagnostics(
            &inputs("dlc_a", "dlc_z"),
            &settings(Some(true), Some(false)),
        );
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains("default definitions from mod_Default are disabled"));
    }

    #[test]
    fn disabled_extension_does_not_produce_warning() {
        assert!(format_xml_definition_order_diagnostics(
            &inputs("dlc_a", "dlc_z"),
            &settings(Some(false), Some(true)),
        )
        .is_empty());
    }

    #[test]
    fn both_disabled_sources_produce_no_warning() {
        assert!(format_xml_definition_order_diagnostics(
            &inputs("dlc_a", "dlc_z"),
            &settings(Some(false), Some(false)),
        )
        .is_empty());
    }

    #[test]
    fn unknown_load_state_is_not_guessed() {
        let mut load_settings = settings(Some(true), Some(true));
        load_settings[0].state_known = false;
        assert!(
            format_xml_definition_order_diagnostics(&inputs("dlc_a", "dlc_z"), &load_settings,)
                .is_empty()
        );
    }

    #[test]
    fn missing_enabled_state_is_not_guessed() {
        assert!(format_xml_definition_order_diagnostics(
            &inputs("dlc_a", "dlc_z"),
            &settings(None, Some(true)),
        )
        .is_empty());
    }

    #[test]
    fn external_source_without_setting_is_unresolved() {
        let mut values = definitions("dlc_a", "dlc_z");
        values[0].source.source_directory = Some("/external/mod".to_owned());
        let created = create_xml_definition_order_inputs(&values);
        // The external-source pair is unresolved and silently skipped; the
        // conventional pair still resolves and is reported.
        let reports = format_xml_definition_order_diagnostics(&created, &[]);
        assert!(reports.iter().all(|report| !report.contains("Sword")));
        assert!(reports.iter().any(|report| report.contains("Shield")));
    }

    #[test]
    fn duplicate_runtime_names_are_unresolved() {
        assert!(format_xml_definition_order_diagnostics(&inputs("same", "same"), &[]).is_empty());
    }

    #[test]
    fn affected_item_names_are_deduplicated_and_sorted() {
        let reports = format_xml_definition_order_diagnostics(&inputs("dlc_a", "dlc_z"), &[]);
        assert!(reports[0].find("  - Shield").unwrap() < reports[0].find("  - Sword").unwrap());
    }

    #[test]
    fn formatting_groups_multiple_items_into_one_report() {
        assert_eq!(
            format_xml_definition_order_diagnostics(&inputs("dlc_a", "dlc_z"), &[]).len(),
            1
        );
    }

    #[test]
    fn ignores_non_definition_override_categories() {
        let mut values = inputs("dlc_a", "dlc_z");
        for value in &mut values {
            value.category = CategoryId::Xml;
        }
        assert!(format_xml_definition_order_diagnostics(&values, &[]).is_empty());
    }

    #[test]
    fn case_variants_of_source_names_remain_separate_report_groups() {
        let mut values = inputs("dlc_a", "dlc_z");
        let mut second = values[1].clone();
        second.mods[0].name = "MOD_EXTENSION".to_owned();
        values.push(second);
        assert_eq!(
            format_xml_definition_order_diagnostics(&values, &[]).len(),
            2
        );
    }

    #[test]
    fn localization_callback_receives_resource_key_and_arguments() {
        let mut calls = Vec::new();
        let reports = format_xml_definition_order_diagnostics_with(
            &inputs("dlc_a", "dlc_z"),
            &[],
            |key, fallback, arguments| {
                calls.push((key.to_owned(), arguments.len()));
                format_fallback(fallback, arguments)
            },
        );
        assert_eq!(reports.len(), 1);
        assert_eq!(
            calls,
            vec![
                ("XmlDefinitionDiagnostics".to_owned(), 2),
                ("XmlDefinitionDiagnostics".to_owned(), 0)
            ]
        );
    }

    #[test]
    fn single_extension_with_disabled_default_has_expected_resolution() {
        let created = inputs("dlc_a", "dlc_z");
        let resolution =
            resolve_xml_definition_order(&created[0], &settings(Some(true), Some(false)));
        assert_eq!(
            resolution.outcome,
            XmlDefinitionOrderOutcome::DisabledDefaultDefinition
        );
        assert_eq!(
            resolution.extension_source.as_deref(),
            Some("mod_Extension")
        );
        assert_eq!(resolution.default_source.as_deref(), Some("mod_Default"));
    }

    #[test]
    fn ordinary_conventional_sources_without_settings_are_treated_as_enabled() {
        let created = inputs("dlc_a", "dlc_z");
        assert_eq!(
            resolve_xml_definition_order(&created[0], &[]).outcome,
            XmlDefinitionOrderOutcome::ExtensionBeforeDefault
        );
    }
}
