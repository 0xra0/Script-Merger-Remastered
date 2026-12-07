//! Read-only analysis of compiled-blob dependencies against mod load settings.
//!
//! This is a source-level port of `BlobDependencyAnalyzer` and
//! `BlobDependencyReport`. It consumes scanner-produced symbol/dependency
//! projections; it does not read files or discover load-order settings.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BlobDependencyRequirementKind {
    BaseClass,
    Type,
    Function,
}

// System.Text.Json serializes ordinary C# enums as their underlying integer.
// Keep that wire format instead of serde's default string-variant encoding.
impl Serialize for BlobDependencyRequirementKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for BlobDependencyRequirementKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match u8::deserialize(deserializer)? {
            0 => Ok(Self::BaseClass),
            1 => Ok(Self::Type),
            2 => Ok(Self::Function),
            value => Err(serde::de::Error::custom(format!(
                "Unknown blob dependency requirement kind {value}."
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobDependencyRequirement {
    pub key: String,
    pub kind: BlobDependencyRequirementKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobDependencyTypeParent {
    pub name: String,
    pub parent: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobDependencyEnumMember {
    pub name: String,
    pub value: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobDependencyEnumDefinition {
    pub name: String,
    pub members: Vec<BlobDependencyEnumMember>,
}

/// Backwards-compatible name for the shared C#-compatible symbol flag type.
pub type BlobScriptSymbolKind = crate::script_symbols::ScriptSymbolKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobDependencySymbol {
    pub key: String,
    pub kind: BlobScriptSymbolKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobDependencyMetadata {
    pub types: Vec<String>,
    pub requirements: Vec<BlobDependencyRequirement>,
    #[serde(default)]
    pub enums: Vec<BlobDependencyEnumDefinition>,
    #[serde(default)]
    pub type_parents: Vec<BlobDependencyTypeParent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobDependencySource {
    pub name: String,
    pub is_external: bool,
    pub metadata: BlobDependencyMetadata,
    pub symbols: Vec<BlobDependencySymbol>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlobDependencySymbolKind {
    Class,
    Function,
    Type,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobDependencyIssue {
    pub consumer: String,
    pub provider: String,
    pub symbol: String,
    pub provider_disabled: bool,
    pub symbol_kind: BlobDependencySymbolKind,
    pub consumer_is_mod_io: bool,
    pub provider_is_mod_io: bool,
}

/// The subset of `ModLoadSetting` used by dependency analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobModLoadSetting {
    pub mod_name: String,
    pub is_enabled: Option<bool>,
    pub priority: Option<i32>,
    pub is_external: bool,
    pub state_known: bool,
}

impl BlobModLoadSetting {
    /// Adapter from the canonical `LoadOrder.ModLoadSetting` record.
    pub fn from_canonical(value: &crate::load_order::ModLoadSetting) -> Self {
        Self {
            mod_name: value.mod_name.clone(),
            is_enabled: value.is_enabled,
            priority: value.priority,
            is_external: value.is_external,
            state_known: value.state_known,
        }
    }

    pub fn new(mod_name: impl Into<String>) -> Self {
        Self {
            mod_name: mod_name.into(),
            is_enabled: None,
            priority: None,
            is_external: false,
            state_known: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlobDependencyAnalysis {
    pub issues: Vec<BlobDependencyIssue>,
    /// Duplicate-setting warnings. The first matching setting remains authoritative.
    pub warnings: Vec<String>,
}

/// C#-compatible load-order comparison for this dependency report.
/// Negative means `first` loads before `second`.
pub(crate) fn compare_runtime_order(
    first_name: &str,
    first: Option<&BlobModLoadSetting>,
    second_name: &str,
    second: Option<&BlobModLoadSetting>,
) -> i32 {
    let group_comparison =
        runtime_group(first_name, first).cmp(&runtime_group(second_name, second));
    if group_comparison != std::cmp::Ordering::Equal {
        return ordering_to_i32(group_comparison);
    }

    let first_mod_io = is_mod_io(first_name, first);
    let second_mod_io = is_mod_io(second_name, second);
    let first_priority = first.and_then(|value| value.priority);
    let second_priority = second.and_then(|value| value.priority);

    if first_mod_io && second_mod_io {
        if let (Some(left), Some(right)) = (first_priority, second_priority) {
            return ordering_to_i32(left.cmp(&right));
        }
        return 0;
    }

    if let (Some(left), Some(right)) = (first_priority, second_priority) {
        let comparison = left.cmp(&right);
        if comparison != std::cmp::Ordering::Equal {
            return ordering_to_i32(comparison);
        }
    }

    ordinal_ignore_case_cmp(first_name, second_name)
}

fn runtime_group(name: &str, setting: Option<&BlobModLoadSetting>) -> u8 {
    let disabled =
        setting.is_some_and(|value| value.state_known && value.is_enabled == Some(false));
    if disabled {
        3
    } else if is_mod_io(name, setting) {
        0
    } else if setting.is_some_and(|value| value.priority.is_some()) {
        1
    } else {
        2
    }
}

fn is_mod_io(name: &str, setting: Option<&BlobModLoadSetting>) -> bool {
    setting.is_some_and(|value| value.is_external) || name.to_lowercase().contains("[mod.io #")
}

fn starts_with_mod(name: &str) -> bool {
    name.get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mod"))
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> i32 {
    let left_lower = left.to_lowercase();
    let right_lower = right.to_lowercase();
    match left_lower.encode_utf16().cmp(right_lower.encode_utf16()) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn ordering_to_i32(value: std::cmp::Ordering) -> i32 {
    match value {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn has_known_enabled_state(setting: Option<&BlobModLoadSetting>) -> bool {
    setting.is_none_or(|value| value.state_known && value.is_enabled == Some(true))
}

fn read_load_settings(
    settings: &[BlobModLoadSetting],
) -> (HashMap<String, BlobModLoadSetting>, Vec<String>) {
    let mut result: HashMap<String, BlobModLoadSetting> = HashMap::new();
    let mut duplicates = HashSet::new();
    let mut warnings = Vec::new();

    for setting in settings {
        if setting.mod_name.trim().is_empty() {
            continue;
        }
        let key = fold(&setting.mod_name);
        if let Some(first) = result.get(&key) {
            if duplicates.insert(key) {
                warnings.push(format!(
                    "Duplicate load-order settings — {}\nDependency checks use the first matching load-order entry.",
                    first.mod_name
                ));
            }
        } else {
            result.insert(key, setting.clone());
        }
    }

    (result, warnings)
}

fn add_provider(
    providers: &mut HashMap<String, HashMap<String, String>>,
    symbol: &str,
    source_name: &str,
) {
    providers
        .entry(fold(symbol))
        .or_default()
        .entry(fold(source_name))
        .or_insert_with(|| source_name.to_owned());
}

fn fold(value: &str) -> String {
    value.to_lowercase()
}

fn last_component(value: &str) -> &str {
    value.rsplit('\\').next().unwrap_or(value)
}

fn display_symbol(key: &str) -> String {
    if key
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Functions\\"))
    {
        key[10..].replace('\\', ".")
    } else {
        key.to_owned()
    }
}

/// Analyze compiled-blob requirements using the same conservative rules as the C# engine.
///
/// Duplicate settings are reported in `warnings`; ambiguous duplicate providers are ignored.
pub fn analyze_blob_dependencies(
    sources: &[BlobDependencySource],
    settings: &[BlobModLoadSetting],
    available_types: &[String],
    available_functions: &[String],
    loose_sources: &[BlobDependencySource],
) -> BlobDependencyAnalysis {
    let blobs = sources;
    let (load_settings, warnings) = read_load_settings(settings);
    let mut available_types: HashSet<String> =
        available_types.iter().map(|value| fold(value)).collect();
    let mut available_functions: HashSet<String> = available_functions
        .iter()
        .map(|value| fold(value))
        .collect();

    for loose in loose_sources {
        let setting = load_settings.get(&fold(&loose.name));
        if !has_known_enabled_state(setting) || (loose.is_external && setting.is_none()) {
            continue;
        }
        available_types.extend(loose.metadata.types.iter().map(|value| fold(value)));
        available_functions.extend(
            loose
                .symbols
                .iter()
                .filter(|symbol| {
                    symbol
                        .kind
                        .contains_any(BlobScriptSymbolKind::FUNCTION_PROVIDERS)
                })
                .map(|symbol| fold(&symbol.key)),
        );
    }

    let mut type_providers: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut function_providers: HashMap<String, HashMap<String, String>> = HashMap::new();

    for blob in blobs {
        for type_name in &blob.metadata.types {
            add_provider(&mut type_providers, type_name, &blob.name);
        }
        for symbol in &blob.symbols {
            if symbol
                .kind
                .contains_any(BlobScriptSymbolKind::FUNCTION_PROVIDERS)
            {
                add_provider(&mut function_providers, &symbol.key, &blob.name);
            }
        }
    }

    let available_function_names: HashSet<String> = available_functions
        .iter()
        .map(|value| fold(last_component(value)))
        .collect();
    let mut issues = Vec::new();

    for blob in blobs {
        let consumer_setting = load_settings.get(&fold(&blob.name));
        let consumer_mod_io = blob.is_external || is_mod_io(&blob.name, consumer_setting);

        if !has_known_enabled_state(consumer_setting)
            || (consumer_mod_io && !consumer_setting.is_some_and(|value| value.is_external))
            || (!consumer_mod_io && !starts_with_mod(&blob.name))
        {
            continue;
        }

        for required in &blob.metadata.requirements {
            let function = required.kind == BlobDependencyRequirementKind::Function;
            let required_key = fold(&required.key);
            let available = if function {
                available_functions.contains(&required_key)
                    || available_function_names.contains(&fold(last_component(&required.key)))
            } else {
                available_types.contains(&required_key)
            };
            if available {
                continue;
            }

            let providers = if function {
                &function_providers
            } else {
                &type_providers
            };
            let Some(names) = providers.get(&required_key) else {
                continue;
            };
            if names.contains_key(&fold(&blob.name)) || names.len() != 1 {
                continue;
            }
            let Some(provider_name) = names.values().next() else {
                continue;
            };

            let provider_setting = load_settings.get(&fold(provider_name));
            let provider_mod_io = is_mod_io(provider_name, provider_setting)
                || blobs.iter().any(|value| {
                    value.name.eq_ignore_ascii_case(provider_name) && value.is_external
                });

            if (provider_mod_io && !provider_setting.is_some_and(|value| value.is_external))
                || (!provider_mod_io && !starts_with_mod(provider_name))
            {
                continue;
            }
            if provider_setting
                .is_some_and(|value| !value.state_known || value.is_enabled.is_none())
            {
                continue;
            }

            let provider_disabled =
                provider_setting.is_some_and(|value| value.is_enabled == Some(false));
            let order = compare_runtime_order(
                provider_name,
                provider_setting,
                &blob.name,
                consumer_setting,
            );
            if !provider_disabled
                && (order > 0 || (provider_mod_io && consumer_mod_io && order == 0))
            {
                continue;
            }

            let other_type = !function
                && blobs
                    .iter()
                    .filter(|value| value.name.eq_ignore_ascii_case(provider_name))
                    .flat_map(|value| value.symbols.iter())
                    .any(|symbol| {
                        symbol
                            .kind
                            .contains_any(BlobScriptSymbolKind::TYPE_DEFINITIONS)
                            && last_component(&symbol.key).eq_ignore_ascii_case(&required.key)
                    });

            issues.push(BlobDependencyIssue {
                consumer: blob.name.clone(),
                provider: provider_name.clone(),
                symbol: display_symbol(&required.key),
                provider_disabled,
                symbol_kind: if function {
                    BlobDependencySymbolKind::Function
                } else if other_type {
                    BlobDependencySymbolKind::Type
                } else {
                    BlobDependencySymbolKind::Class
                },
                consumer_is_mod_io: consumer_mod_io,
                provider_is_mod_io: provider_mod_io,
            });
        }
    }

    let mut unique = HashMap::new();
    for issue in issues {
        let key = (
            fold(&issue.consumer),
            fold(&issue.provider),
            fold(&issue.symbol),
            issue.provider_disabled,
            issue.symbol_kind,
            issue.consumer_is_mod_io,
            issue.provider_is_mod_io,
        );
        unique.entry(key).or_insert_with(|| issue.clone());
    }
    let mut issues: Vec<_> = unique.into_values().collect();
    issues.sort_by(|left, right| {
        ordinal_ignore_case_cmp(&left.consumer, &right.consumer)
            .cmp(&0)
            .then_with(|| ordinal_ignore_case_cmp(&left.provider, &right.provider).cmp(&0))
            .then_with(|| ordinal_ignore_case_cmp(&left.symbol, &right.symbol).cmp(&0))
    });

    BlobDependencyAnalysis { issues, warnings }
}

/// Format issues into provider-grouped diagnostics using the C# report wording.
pub fn format_blob_dependency_report(issues: &[BlobDependencyIssue]) -> Vec<String> {
    let mut groups: HashMap<String, Vec<&BlobDependencyIssue>> = HashMap::new();
    let mut provider_names: HashMap<String, String> = HashMap::new();
    for issue in issues {
        let key = fold(&issue.provider);
        provider_names
            .entry(key.clone())
            .or_insert_with(|| issue.provider.clone());
        groups.entry(key).or_default().push(issue);
    }

    let mut keys: Vec<String> = groups.keys().cloned().collect();
    keys.sort_by(|left, right| ordinal_ignore_case_cmp(left, right).cmp(&0));

    keys.into_iter()
        .filter_map(|key| {
            let provider = provider_names.get(&key)?;
            let group = groups.get(&key)?;
            Some(format_provider_group(provider, group))
        })
        .collect()
}

fn format_provider_group(provider: &str, issues: &[&BlobDependencyIssue]) -> String {
    let disabled = issues.iter().all(|issue| issue.provider_disabled);
    let mut symbols_by_key: HashMap<String, &BlobDependencyIssue> = HashMap::new();
    for issue in issues {
        symbols_by_key.entry(fold(&issue.symbol)).or_insert(*issue);
    }
    let mut symbols: Vec<&BlobDependencyIssue> = symbols_by_key.into_values().collect();
    symbols.sort_by(|left, right| ordinal_ignore_case_cmp(&left.symbol, &right.symbol).cmp(&0));

    let symbol_list = hyphen_list(symbols.iter().map(|issue| issue.symbol.as_str()), false);
    let consumer_list = hyphen_list(issues.iter().map(|issue| issue.consumer.as_str()), true);
    let heading = if disabled {
        format!("Blob dependency disabled — {provider}")
    } else {
        format!("Blob dependency order — {provider}")
    };
    let introduction = describe_symbols(&symbols, provider);

    if disabled {
        let guidance = format!("Enable {provider}, or remove the following mods that require it:");
        return [
            heading,
            format!("{introduction}\n{symbol_list}"),
            format!("{guidance}\n{consumer_list}"),
        ]
        .join("\n\n");
    }

    let availability = if symbols.len() == 1 {
        "The current load order may leave it unavailable."
    } else {
        "The current load order may leave them unavailable."
    };

    if issues.iter().any(|issue| issue.provider_is_mod_io) {
        let mut parts = Vec::new();
        let mod_io_consumers: Vec<&str> = issues
            .iter()
            .filter(|issue| issue.consumer_is_mod_io)
            .map(|issue| issue.consumer.as_str())
            .collect();
        let conventional_consumers: Vec<&str> = issues
            .iter()
            .filter(|issue| !issue.consumer_is_mod_io)
            .map(|issue| issue.consumer.as_str())
            .collect();

        if !mod_io_consumers.is_empty() {
            parts.push(format!(
                "Move {provider} below these mods in the mod.io load order (a larger priority number):\n{}",
                hyphen_list(mod_io_consumers, true)
            ));
        }
        if !conventional_consumers.is_empty() {
            parts.push(format!(
                "Use a conventional installation of {provider} so it can load after these mods:\n{}",
                hyphen_list(conventional_consumers, true)
            ));
        }
        return [
            heading,
            format!("{introduction}\n{symbol_list}"),
            availability.to_owned(),
            parts.join("\n\n"),
        ]
        .join("\n\n");
    }

    let guidance = format!(
        "{availability} Make sure {provider} trails the following mods in the load order (a larger priority number, or a folder name that comes later alphabetically when none have a priority assigned):\n{consumer_list}"
    );
    [heading, format!("{introduction}\n{symbol_list}"), guidance].join("\n\n")
}

fn describe_symbols(symbols: &[&BlobDependencyIssue], provider: &str) -> String {
    let kinds: HashSet<BlobDependencySymbolKind> =
        symbols.iter().map(|issue| issue.symbol_kind).collect();
    if kinds.len() == 1 {
        let kind = *kinds.iter().next().expect("non-empty symbol group");
        let noun = match kind {
            BlobDependencySymbolKind::Function => "function",
            BlobDependencySymbolKind::Type => "type",
            BlobDependencySymbolKind::Class => "class",
        };
        let plural = if symbols.len() == 1 {
            noun
        } else {
            match kind {
                BlobDependencySymbolKind::Function => "functions",
                BlobDependencySymbolKind::Type => "types",
                BlobDependencySymbolKind::Class => "classes",
            }
        };
        return format!(
            "The following {plural} from {provider} {} required by other mods:",
            if symbols.len() == 1 { "is" } else { "are" }
        );
    }

    let has_class = kinds.contains(&BlobDependencySymbolKind::Class);
    let has_function = kinds.contains(&BlobDependencySymbolKind::Function);
    let has_type = kinds.contains(&BlobDependencySymbolKind::Type);
    let description = if !has_type {
        "classes and functions"
    } else if !has_class {
        "functions and types"
    } else if !has_function {
        "classes and types"
    } else {
        "classes, functions and types"
    };
    format!("The following {description} from {provider} are required by other mods:")
}

fn hyphen_list<'a>(values: impl IntoIterator<Item = &'a str>, mod_names: bool) -> String {
    let mut unique: HashMap<String, String> = HashMap::new();
    for value in values {
        unique
            .entry(fold(value))
            .or_insert_with(|| value.to_owned());
    }
    let mut values: Vec<String> = unique.into_values().collect();
    values.sort_by(|left, right| {
        if mod_names {
            let left_key = strip_mod_prefix(left);
            let right_key = strip_mod_prefix(right);
            ordinal_ignore_case_cmp(left_key, right_key)
                .cmp(&0)
                .then_with(|| left.cmp(right))
        } else {
            ordinal_ignore_case_cmp(left, right).cmp(&0)
        }
    });
    values
        .into_iter()
        .map(|value| format!("    - {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_mod_prefix(value: &str) -> &str {
    value
        .get(..3)
        .filter(|prefix| prefix.eq_ignore_ascii_case("mod"))
        .map(|_| &value[3..])
        .unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requirement(key: &str, kind: BlobDependencyRequirementKind) -> BlobDependencyRequirement {
        BlobDependencyRequirement {
            key: key.into(),
            kind,
        }
    }

    fn source(
        name: &str,
        types: &[&str],
        requirements: Vec<BlobDependencyRequirement>,
        symbols: Vec<BlobDependencySymbol>,
    ) -> BlobDependencySource {
        BlobDependencySource {
            name: name.into(),
            is_external: false,
            metadata: BlobDependencyMetadata {
                types: types.iter().map(|value| (*value).into()).collect(),
                requirements,
                ..BlobDependencyMetadata::default()
            },
            symbols,
        }
    }

    fn symbol(key: &str, kind: BlobScriptSymbolKind) -> BlobDependencySymbol {
        BlobDependencySymbol {
            key: key.into(),
            kind,
        }
    }

    fn setting(name: &str, enabled: Option<bool>, priority: Option<i32>) -> BlobModLoadSetting {
        BlobModLoadSetting {
            mod_name: name.into(),
            is_enabled: enabled,
            priority,
            is_external: false,
            state_known: true,
        }
    }

    #[test]
    fn reports_a_unique_provider_that_loads_before_the_consumer() {
        // C# reports the dependency when the provider does not trail the
        // consumer, i.e. when CompareRuntimeOrder(provider, consumer) < 0.
        let consumer = source(
            "modZConsumer",
            &[],
            vec![requirement(
                "W3Base",
                BlobDependencyRequirementKind::BaseClass,
            )],
            vec![],
        );
        let provider = source("modAProvider", &["W3Base"], vec![], vec![]);
        let result = analyze_blob_dependencies(&[consumer, provider], &[], &[], &[], &[]);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].consumer, "modZConsumer");
        assert_eq!(result.issues[0].provider, "modAProvider");
        assert_eq!(
            result.issues[0].symbol_kind,
            BlobDependencySymbolKind::Class
        );
    }

    #[test]
    fn does_not_report_when_a_type_is_already_available() {
        let consumer = source(
            "modConsumer",
            &[],
            vec![requirement("W3Base", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source("modProvider", &["W3Base"], vec![], vec![]);
        let result =
            analyze_blob_dependencies(&[consumer, provider], &[], &["w3base".into()], &[], &[]);
        assert!(result.issues.is_empty());
    }

    #[test]
    fn loose_enabled_sources_satisfy_type_and_function_requirements() {
        let consumer = source(
            "modConsumer",
            &[],
            vec![
                requirement("LooseType", BlobDependencyRequirementKind::Type),
                requirement(
                    "Functions\\Global\\LooseFn",
                    BlobDependencyRequirementKind::Function,
                ),
            ],
            vec![],
        );
        let provider = source("modProvider", &["LooseType"], vec![], vec![]);
        let loose = source(
            "modLoose",
            &["LooseType"],
            vec![],
            vec![symbol(
                "Functions\\Global\\LooseFn",
                BlobScriptSymbolKind::GLOBAL_FUNCTION,
            )],
        );
        let result = analyze_blob_dependencies(&[consumer, provider], &[], &[], &[], &[loose]);
        assert!(result.issues.is_empty());
    }

    #[test]
    fn ignores_ambiguous_duplicate_providers() {
        let consumer = source(
            "modConsumer",
            &[],
            vec![requirement(
                "SharedType",
                BlobDependencyRequirementKind::Type,
            )],
            vec![],
        );
        let first = source("modFirst", &["SharedType"], vec![], vec![]);
        let second = source("modSecond", &["SharedType"], vec![], vec![]);
        let result = analyze_blob_dependencies(&[consumer, first, second], &[], &[], &[], &[]);
        assert!(result.issues.is_empty());
    }

    #[test]
    fn ignores_sources_without_conventional_mod_names() {
        let consumer = source(
            "CustomConsumer",
            &[],
            vec![requirement("TypeA", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source("CustomProvider", &["TypeA"], vec![], vec![]);
        let result = analyze_blob_dependencies(&[consumer, provider], &[], &[], &[], &[]);
        assert!(result.issues.is_empty());
    }

    #[test]
    fn ignores_consumers_with_disabled_or_unknown_state() {
        let consumer = source(
            "modConsumer",
            &[],
            vec![requirement("TypeA", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source("modProvider", &["TypeA"], vec![], vec![]);
        let mut disabled = setting("modConsumer", Some(false), None);
        let result = analyze_blob_dependencies(
            &[consumer.clone(), provider.clone()],
            &[disabled.clone()],
            &[],
            &[],
            &[],
        );
        assert!(result.issues.is_empty());

        disabled.state_known = false;
        let result = analyze_blob_dependencies(&[consumer, provider], &[disabled], &[], &[], &[]);
        assert!(result.issues.is_empty());
    }

    #[test]
    fn reports_disabled_provider_even_when_its_order_is_later() {
        let consumer = source(
            "modAConsumer",
            &[],
            vec![requirement("TypeA", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source("modZProvider", &["TypeA"], vec![], vec![]);
        let result = analyze_blob_dependencies(
            &[consumer, provider],
            &[setting("modZProvider", Some(false), None)],
            &[],
            &[],
            &[],
        );
        assert_eq!(result.issues.len(), 1);
        assert!(result.issues[0].provider_disabled);
    }

    #[test]
    fn class_function_symbols_are_used_as_function_providers() {
        let consumer = source(
            "modZConsumer",
            &[],
            vec![requirement(
                "Functions\\Global\\DoThing",
                BlobDependencyRequirementKind::Function,
            )],
            vec![],
        );
        let provider = source(
            "modAProvider",
            &[],
            vec![],
            vec![symbol(
                "Functions\\Global\\DoThing",
                BlobScriptSymbolKind::GLOBAL_FUNCTION,
            )],
        );
        let result = analyze_blob_dependencies(&[consumer, provider], &[], &[], &[], &[]);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].symbol, "Global.DoThing");
        assert_eq!(
            result.issues[0].symbol_kind,
            BlobDependencySymbolKind::Function
        );
    }

    #[test]
    fn recognizes_enum_and_struct_definitions_as_types_in_reports() {
        let consumer = source(
            "modZConsumer",
            &[],
            vec![requirement("EArmor", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source(
            "modAProvider",
            &["EArmor"],
            vec![],
            vec![symbol(
                "Enums\\EArmor",
                BlobScriptSymbolKind::ENUM_DEFINITION,
            )],
        );
        let result = analyze_blob_dependencies(&[consumer, provider], &[], &[], &[], &[]);
        assert_eq!(result.issues[0].symbol_kind, BlobDependencySymbolKind::Type);
    }

    #[test]
    fn duplicate_settings_keep_first_and_emit_one_warning() {
        let consumer = source(
            "modAConsumer",
            &[],
            vec![requirement("TypeA", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source("modZProvider", &["TypeA"], vec![], vec![]);
        let result = analyze_blob_dependencies(
            &[consumer, provider],
            &[
                setting("modZProvider", Some(false), None),
                setting("MODZPROVIDER", Some(true), None),
                setting("modZProvider", Some(true), None),
            ],
            &[],
            &[],
            &[],
        );
        assert_eq!(result.warnings.len(), 1);
        assert!(result.issues[0].provider_disabled);
    }

    #[test]
    fn mod_io_provider_priority_cannot_reverse_runtime_group_order() {
        let consumer = source(
            "modConventional",
            &[],
            vec![requirement("TypeA", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        let provider = source("modIoProvider", &["TypeA"], vec![], vec![]);
        let mut external = setting("modIoProvider", Some(true), Some(999));
        external.is_external = true;
        let result = analyze_blob_dependencies(&[consumer, provider], &[external], &[], &[], &[]);
        // The mod.io provider stays ahead of the conventional consumer no
        // matter its priority, so the C# analyzer reports the dependency.
        assert_eq!(result.issues.len(), 1);
        assert!(result.issues[0].provider_is_mod_io);
        assert!(!result.issues[0].consumer_is_mod_io);
    }

    #[test]
    fn equal_mod_io_priorities_are_skipped_as_resolved_order() {
        let mut consumer = source(
            "modConsumer [Mod.io #2]",
            &[],
            vec![requirement("TypeA", BlobDependencyRequirementKind::Type)],
            vec![],
        );
        consumer.is_external = true;
        let mut provider = source("modProvider [Mod.io #1]", &["TypeA"], vec![], vec![]);
        provider.is_external = true;
        let mut consumer_setting = setting(&consumer.name, Some(true), Some(5));
        consumer_setting.is_external = true;
        let mut provider_setting = setting(&provider.name, Some(true), Some(5));
        provider_setting.is_external = true;
        let result = analyze_blob_dependencies(
            &[consumer, provider],
            &[consumer_setting, provider_setting],
            &[],
            &[],
            &[],
        );
        // C# skips the pair when both sources are Mod.io with equal known
        // priorities: the tie is treated as resolved, not ambiguous.
        assert!(result.issues.is_empty());
    }

    #[test]
    fn function_name_leaf_can_be_satisfied_by_available_function() {
        let consumer = source(
            "modConsumer",
            &[],
            vec![requirement(
                "DoThing",
                BlobDependencyRequirementKind::Function,
            )],
            vec![],
        );
        let provider = source(
            "modProvider",
            &[],
            vec![],
            vec![symbol(
                "Functions\\Global\\DoThing",
                BlobScriptSymbolKind::GLOBAL_FUNCTION,
            )],
        );
        let result = analyze_blob_dependencies(
            &[consumer, provider],
            &[],
            &[],
            &["OtherScope\\DoThing".into()],
            &[],
        );
        assert!(result.issues.is_empty());
    }

    #[test]
    fn report_groups_by_provider_and_lists_distinct_symbols() {
        let issues = vec![
            BlobDependencyIssue {
                consumer: "modB".into(),
                provider: "modProvider".into(),
                symbol: "TypeB".into(),
                provider_disabled: true,
                symbol_kind: BlobDependencySymbolKind::Type,
                consumer_is_mod_io: false,
                provider_is_mod_io: false,
            },
            BlobDependencyIssue {
                consumer: "modA".into(),
                provider: "MODPROVIDER".into(),
                symbol: "TypeA".into(),
                provider_disabled: true,
                symbol_kind: BlobDependencySymbolKind::Type,
                consumer_is_mod_io: false,
                provider_is_mod_io: false,
            },
        ];
        let reports = format_blob_dependency_report(&issues);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains("Blob dependency disabled — modProvider"));
        assert!(reports[0].contains("TypeA"));
        assert!(reports[0].contains("TypeB"));
        assert!(reports[0].contains("modA"));
        assert!(reports[0].contains("modB"));
    }

    #[test]
    fn function_provider_mask_excludes_wrappers_and_replacements() {
        assert!(!BlobScriptSymbolKind::WRAPPED_FUNCTION
            .contains_any(BlobScriptSymbolKind::FUNCTION_PROVIDERS));
        assert!(!BlobScriptSymbolKind::GLOBAL_REPLACEMENT
            .contains_any(BlobScriptSymbolKind::FUNCTION_PROVIDERS));
        assert!(BlobScriptSymbolKind::EXTERNAL_FUNCTION
            .contains_any(BlobScriptSymbolKind::FUNCTION_PROVIDERS));
    }

    #[test]
    fn dependency_keys_and_mod_names_are_case_insensitive() {
        let consumer = source(
            "MODZCONSUMER",
            &[],
            vec![requirement(
                "w3base",
                BlobDependencyRequirementKind::BaseClass,
            )],
            vec![],
        );
        let provider = source("modaprovider", &["W3BASE"], vec![], vec![]);
        let result = analyze_blob_dependencies(&[consumer, provider], &[], &[], &[], &[]);
        assert_eq!(result.issues.len(), 1);
    }
}
