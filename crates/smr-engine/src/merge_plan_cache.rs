//! Deterministic merge-plan identity and safe composition primitives.
//!
//! This contains the in-memory cache-composition foundation from
//! `BlobMergePlanCache.cs`. Persistent saved-plan storage and conservative
//! input/scope invalidation are implemented in `merge_plan_persistence.rs`;
//! wiring the validation context into the full `LoadedBlobMerge` scanner remains
//! an application integration task.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::blob_merging::MergeBodyComparison;
use crate::merge_plan::{MergePlan, MergeSourceFile, PlannedFile};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedBodyComparison {
    pub key: String,
    pub mod_name: String,
    pub value: MergeBodyComparison,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeDependencyScope {
    pub mods: Vec<String>,
    pub changed_names: Vec<String>,
    pub overlap_names: Vec<String>,
    pub used_names: Vec<String>,
    pub paths: Vec<String>,
    pub files: Vec<MergeSourceFile>,
    pub defined_symbols: Option<Vec<String>>,
    pub used_symbols: Option<Vec<String>>,
}

impl MergeDependencyScope {
    /// Combine scopes only when symbol-level dependency data is available for
    /// every component. Missing symbol data makes independence unprovable.
    pub fn compose(parts: &[Self]) -> Option<Self> {
        if parts
            .iter()
            .any(|part| part.defined_symbols.is_none() || part.used_symbols.is_none())
        {
            return None;
        }
        Some(Self {
            mods: unique_case_insensitive(parts.iter().flat_map(|part| part.mods.iter().cloned())),
            changed_names: unique_ordinal(
                parts
                    .iter()
                    .flat_map(|part| part.changed_names.iter().cloned()),
            ),
            overlap_names: unique_ordinal(
                parts
                    .iter()
                    .flat_map(|part| part.overlap_names.iter().cloned()),
            ),
            used_names: unique_ordinal(
                parts
                    .iter()
                    .flat_map(|part| part.used_names.iter().cloned()),
            ),
            paths: unique_case_insensitive(
                parts.iter().flat_map(|part| part.paths.iter().cloned()),
            ),
            files: unique_source_files(parts.iter().flat_map(|part| part.files.iter().cloned())),
            defined_symbols: Some(unique_ordinal(
                parts
                    .iter()
                    .flat_map(|part| part.defined_symbols.iter().flatten().cloned()),
            )),
            used_symbols: Some(unique_ordinal(
                parts
                    .iter()
                    .flat_map(|part| part.used_symbols.iter().flatten().cloned()),
            )),
        })
    }

    pub fn declared_names_from_symbols(items: impl IntoIterator<Item = String>) -> Vec<String> {
        unique_ordinal(
            items
                .into_iter()
                .map(|symbol| symbol_name(&symbol).to_owned()),
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CachedExecutionPlan {
    pub plan: MergePlan,
    pub scope: MergeDependencyScope,
    pub comparisons: Vec<SavedBodyComparison>,
    pub comparison_attempts: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MergePlanCacheStats {
    pub hits: u64,
    pub builds: u64,
    pub compositions: u64,
}

#[derive(Debug, Default)]
pub struct MergePlanCache {
    entries: HashMap<String, CachedExecutionPlan>,
    stats: MergePlanCacheStats,
}

impl MergePlanCache {
    pub fn stats(&self) -> MergePlanCacheStats {
        self.stats
    }

    pub fn get(&mut self, identity: &str) -> Option<CachedExecutionPlan> {
        let value = self.entries.get(identity)?.clone();
        self.stats.hits = self.stats.hits.saturating_add(1);
        Some(value)
    }

    pub fn insert(&mut self, identity: String, value: CachedExecutionPlan) {
        self.entries.insert(identity, value);
        self.stats.builds = self.stats.builds.saturating_add(1);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Compose cached single-selection plans only if their outputs, source
    /// files and symbol dependency sets are disjoint. The caller supplies keys
    /// in the selected-mod order used for the current request.
    pub fn compose_independent(&mut self, identities: &[String]) -> Option<CachedExecutionPlan> {
        if identities.is_empty() {
            return None;
        }
        let components: Vec<CachedExecutionPlan> = identities
            .iter()
            .map(|identity| self.entries.get(identity).cloned())
            .collect::<Option<Vec<_>>>()?;
        if components.len() != identities.len()
            || components.iter().any(|component| {
                component.scope.defined_symbols.is_none() || component.scope.used_symbols.is_none()
            })
        {
            return None;
        }

        for right_index in 0..components.len() {
            for left_index in 0..right_index {
                if !components_are_independent(&components[left_index], &components[right_index]) {
                    return None;
                }
            }
        }

        let plan = compose_plans(components.iter().map(|component| &component.plan));
        let scopes: Vec<MergeDependencyScope> = components
            .iter()
            .map(|component| component.scope.clone())
            .collect();
        let scope = MergeDependencyScope::compose(&scopes)?;
        let comparisons = unique_saved_comparisons(
            components
                .iter()
                .flat_map(|component| component.comparisons.iter().cloned()),
        );
        let comparison_attempts = unique_ordinal(
            components
                .iter()
                .flat_map(|component| component.comparison_attempts.iter().cloned()),
        );
        self.stats.compositions = self.stats.compositions.saturating_add(1);
        Some(CachedExecutionPlan {
            plan,
            scope,
            comparisons,
            comparison_attempts,
        })
    }
}

/// Inputs that affect the automatic plan identity. The encoding is Rust-cache
/// specific and intentionally not compatible with the C# JSON artifact key.
pub struct PlanIdentityInputs<'a> {
    pub mods_directory: &'a str,
    pub vanilla_directory: &'a str,
    pub inventory_path: Option<&'a str>,
    pub loose_mod_name: &'a str,
    pub selected: &'a [String],
    pub choices: Option<&'a HashMap<String, crate::merge_plan::MergeChoice>>,
    pub overrides: Option<&'a HashMap<String, PlannedFile>>,
}

pub fn plan_identity(inputs: PlanIdentityInputs<'_>) -> Result<String, String> {
    let mut bytes = Vec::new();
    push_string(&mut bytes, "SMR/RustMergePlan/v1");
    push_string(&mut bytes, inputs.mods_directory);
    push_string(&mut bytes, inputs.vanilla_directory);
    push_optional_string(&mut bytes, inputs.inventory_path);
    push_string(&mut bytes, inputs.loose_mod_name);

    let mut selected = inputs.selected.to_vec();
    selected.sort_by(|left, right| ordinal_ignore_case_cmp(left, right));
    push_count(&mut bytes, selected.len());
    for name in selected {
        push_string(&mut bytes, &name);
    }

    let mut choices: Vec<_> = inputs
        .choices
        .into_iter()
        .flat_map(|values| values.iter())
        .collect();
    choices.sort_by(|left, right| utf16_ordinal_cmp(left.0, right.0));
    push_count(&mut bytes, choices.len());
    for (key, choice) in choices {
        push_string(&mut bytes, key);
        push_string(&mut bytes, &choice.option);
        push_optional_string(&mut bytes, choice.edited_source.as_deref());
    }

    let mut overrides: Vec<_> = inputs
        .overrides
        .into_iter()
        .flat_map(|values| values.iter())
        .collect();
    overrides.sort_by(|left, right| utf16_ordinal_cmp(left.0, right.0));
    push_count(&mut bytes, overrides.len());
    for (key, file) in overrides {
        push_string(&mut bytes, key);
        push_string(&mut bytes, &file.path);
        bytes.push(u8::from(file.compile));
        push_count(&mut bytes, file.owners.len());
        for owner in &file.owners {
            push_string(&mut bytes, owner);
        }
        // Include both canonical source and the AST debug representation:
        // binary-only metadata (for example compiled flags/default payloads)
        // must invalidate this Rust-local cache too.
        let source = file.source()?;
        push_string(&mut bytes, &source);
        push_string(&mut bytes, &format!("{:?}", file.items));
    }

    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02X}")).collect())
}

fn components_are_independent(left: &CachedExecutionPlan, right: &CachedExecutionPlan) -> bool {
    let shared_output = left.plan.files.iter().any(|left_file| {
        right
            .plan
            .files
            .iter()
            .any(|right_file| ordinal_ignore_case_eq(&left_file.path, &right_file.path))
    });
    if shared_output {
        return false;
    }

    let shared_source = left
        .plan
        .source_files
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|left_source| {
            right
                .plan
                .source_files
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|right_source| {
                    ordinal_ignore_case_eq(&left_source.mod_name, &right_source.mod_name)
                        && ordinal_ignore_case_eq(&left_source.path, &right_source.path)
                })
        });
    if shared_source {
        return false;
    }

    let left_defined = left.scope.defined_symbols.as_deref().unwrap_or_default();
    let right_defined = right.scope.defined_symbols.as_deref().unwrap_or_default();
    let left_used = left.scope.used_symbols.as_deref().unwrap_or_default();
    let right_used = right.scope.used_symbols.as_deref().unwrap_or_default();
    !intersects_ordinal(left_defined, right_defined)
        && !intersects_ordinal(left_defined, right_used)
        && !intersects_ordinal(right_defined, left_used)
}

fn compose_plans<'a>(plans: impl IntoIterator<Item = &'a MergePlan>) -> MergePlan {
    // The C# composition constructor receives arrays for these optional
    // collections even when every component contributes zero elements.
    let mut result = MergePlan {
        wrappers: Some(Vec::new()),
        source_files: Some(Vec::new()),
        decisions: Some(Vec::new()),
        ..Default::default()
    };
    let mut included_mods = HashSet::new();
    let mut source_files = HashSet::new();
    let mut external_edges = HashSet::new();
    for plan in plans {
        result.files.extend(plan.files.iter().cloned());
        result.conflicts.extend(plan.conflicts.iter().cloned());
        result.notices.extend(plan.notices.iter().cloned());
        for name in &plan.included_mods {
            if included_mods.insert(case_key(name)) {
                result.included_mods.push(name.clone());
            }
        }
        for edge in &plan.external_edges {
            if external_edges.insert(edge.clone()) {
                result.external_edges.push(edge.clone());
            }
        }
        if let Some(wrappers) = &plan.wrappers {
            result
                .wrappers
                .as_mut()
                .expect("composition initializes wrappers")
                .extend(wrappers.iter().cloned());
        }
        if let Some(files) = &plan.source_files {
            for file in files {
                if source_files.insert(file.clone()) {
                    result
                        .source_files
                        .as_mut()
                        .expect("composition initializes source files")
                        .push(file.clone());
                }
            }
        }
        if let Some(decisions) = &plan.decisions {
            result
                .decisions
                .as_mut()
                .expect("composition initializes decisions")
                .extend(decisions.iter().cloned());
        }
    }
    result
}

fn unique_saved_comparisons(
    values: impl IntoIterator<Item = SavedBodyComparison>,
) -> Vec<SavedBodyComparison> {
    let mut positions = HashMap::new();
    let mut result: Vec<SavedBodyComparison> = Vec::new();
    // Preserve first insertion order, while matching dictionary replacement:
    // a later component replaces the value without moving its existing slot.
    for value in values {
        let identity = (value.key.clone(), value.mod_name.clone());
        if let Some(index) = positions.get(&identity).copied() {
            result[index] = value;
        } else {
            positions.insert(identity, result.len());
            result.push(value);
        }
    }
    result
}

fn unique_ordinal(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn unique_case_insensitive(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(case_key(value)))
        .collect()
}

fn unique_source_files(values: impl IntoIterator<Item = MergeSourceFile>) -> Vec<MergeSourceFile> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn intersects_ordinal(left: &[String], right: &[String]) -> bool {
    let right: HashSet<&str> = right.iter().map(String::as_str).collect();
    left.iter().any(|value| right.contains(value.as_str()))
}

fn symbol_name(symbol: &str) -> &str {
    let split = symbol.rfind(':').into_iter().chain(symbol.rfind('.')).max();
    split.map(|index| &symbol[index + 1..]).unwrap_or(symbol)
}

fn case_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(value), None) => value,
                _ => character,
            }
        })
        .collect()
}

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    case_key(left) == case_key(right)
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let left_key = case_key(left);
    let right_key = case_key(right);
    utf16_ordinal_cmp(&left_key, &right_key).then_with(|| utf16_ordinal_cmp(left, right))
}

fn utf16_ordinal_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn push_count(target: &mut Vec<u8>, value: usize) {
    target.extend_from_slice(&(value as u64).to_le_bytes());
}

fn push_string(target: &mut Vec<u8>, value: &str) {
    push_count(target, value.len());
    target.extend_from_slice(value.as_bytes());
}

fn push_optional_string(target: &mut Vec<u8>, value: Option<&str>) {
    match value {
        Some(value) => {
            target.push(1);
            push_string(target, value);
        }
        None => target.push(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_plan::{MergeEdge, MergeNotice, MergeWrapper};

    fn scope(mods: &[&str], defined: &[&str], used: &[&str]) -> MergeDependencyScope {
        MergeDependencyScope {
            mods: mods.iter().map(|value| (*value).into()).collect(),
            defined_symbols: Some(defined.iter().map(|value| (*value).into()).collect()),
            used_symbols: Some(used.iter().map(|value| (*value).into()).collect()),
            ..Default::default()
        }
    }

    fn cached(path: &str, mod_name: &str, defined: &[&str], used: &[&str]) -> CachedExecutionPlan {
        CachedExecutionPlan {
            plan: MergePlan {
                files: vec![PlannedFile {
                    path: path.into(),
                    items: Vec::new(),
                    compile: false,
                    owners: vec![mod_name.into()],
                }],
                included_mods: vec![mod_name.into()],
                notices: vec![MergeNotice {
                    code: "Notice".into(),
                    subject: mod_name.into(),
                    mods: vec![mod_name.into()],
                }],
                external_edges: vec![MergeEdge {
                    consumer: path.into(),
                    provider: "Vanilla".into(),
                    symbol: "type:C".into(),
                }],
                wrappers: Some(vec![MergeWrapper {
                    id: mod_name.into(),
                    target: "C.Run".into(),
                    mod_name: mod_name.into(),
                }]),
                source_files: Some(vec![MergeSourceFile {
                    mod_name: mod_name.into(),
                    path: path.into(),
                }]),
                ..Default::default()
            },
            scope: scope(&[mod_name], defined, used),
            ..Default::default()
        }
    }

    #[test]
    fn dependency_scopes_compose_distinct_values_in_first_seen_order() {
        let composed = MergeDependencyScope::compose(&[
            scope(&["A", "B"], &["type:A"], &["type:V"]),
            scope(&["b", "C"], &["type:C"], &["type:V", "type:A"]),
        ])
        .unwrap();
        assert_eq!(composed.mods, vec!["A", "B", "C"]);
        assert_eq!(composed.defined_symbols.unwrap(), vec!["type:A", "type:C"]);
        assert_eq!(composed.used_symbols.unwrap(), vec!["type:V", "type:A"]);
    }

    #[test]
    fn dependency_scope_declared_names_take_the_final_symbol_component() {
        assert_eq!(
            MergeDependencyScope::declared_names_from_symbols(vec![
                "type:CActor".into(),
                "function:CActor.Run".into(),
                "field:CActor.Health".into(),
            ]),
            vec!["CActor", "Run", "Health"]
        );
    }

    #[test]
    fn scope_composition_refuses_missing_symbol_dependencies() {
        let mut incomplete = scope(&["A"], &["type:A"], &[]);
        incomplete.used_symbols = None;
        assert!(MergeDependencyScope::compose(&[incomplete]).is_none());
    }

    #[test]
    fn plan_identity_sorts_selected_mods_and_choice_keys_deterministically() {
        let choices_a: HashMap<String, crate::merge_plan::MergeChoice> = [
            (
                "z".into(),
                crate::merge_plan::MergeChoice {
                    option: "2".into(),
                    edited_source: None,
                },
            ),
            (
                "a".into(),
                crate::merge_plan::MergeChoice {
                    option: "1".into(),
                    edited_source: Some("source".into()),
                },
            ),
        ]
        .into_iter()
        .collect();
        let choices_b: HashMap<String, crate::merge_plan::MergeChoice> = [
            (
                "a".into(),
                crate::merge_plan::MergeChoice {
                    option: "1".into(),
                    edited_source: Some("source".into()),
                },
            ),
            (
                "z".into(),
                crate::merge_plan::MergeChoice {
                    option: "2".into(),
                    edited_source: None,
                },
            ),
        ]
        .into_iter()
        .collect();
        let selected_a = vec!["B".into(), "A".into()];
        let selected_b = vec!["A".into(), "B".into()];
        let first = plan_identity(PlanIdentityInputs {
            mods_directory: "mods",
            vanilla_directory: "vanilla",
            inventory_path: Some("inventory"),
            loose_mod_name: "merged",
            selected: &selected_a,
            choices: Some(&choices_a),
            overrides: None,
        })
        .unwrap();
        let second = plan_identity(PlanIdentityInputs {
            mods_directory: "mods",
            vanilla_directory: "vanilla",
            inventory_path: Some("inventory"),
            loose_mod_name: "merged",
            selected: &selected_b,
            choices: Some(&choices_b),
            overrides: None,
        })
        .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn plan_identity_changes_when_a_manual_choice_changes() {
        let first_choices: HashMap<String, crate::merge_plan::MergeChoice> = [(
            "type:C".into(),
            crate::merge_plan::MergeChoice {
                option: "A".into(),
                edited_source: None,
            },
        )]
        .into_iter()
        .collect();
        let second_choices: HashMap<String, crate::merge_plan::MergeChoice> = [(
            "type:C".into(),
            crate::merge_plan::MergeChoice {
                option: "B".into(),
                edited_source: None,
            },
        )]
        .into_iter()
        .collect();
        let selected = vec!["A".to_owned()];
        let first = PlanIdentityInputs {
            mods_directory: "mods",
            vanilla_directory: "vanilla",
            inventory_path: None,
            loose_mod_name: "merged",
            selected: &selected,
            choices: Some(&first_choices),
            overrides: None,
        };
        let second = PlanIdentityInputs {
            mods_directory: "mods",
            vanilla_directory: "vanilla",
            inventory_path: None,
            loose_mod_name: "merged",
            selected: &selected,
            choices: Some(&second_choices),
            overrides: None,
        };
        assert_ne!(
            plan_identity(first).unwrap(),
            plan_identity(second).unwrap()
        );
    }

    #[test]
    fn independent_cached_plans_compose_and_restore_comparison_state() {
        let mut cache = MergePlanCache::default();
        cache.insert(
            "A".into(),
            cached("a.ws", "A", &["type:A"], &["type:Vanilla"]),
        );
        cache.insert(
            "B".into(),
            cached("b.ws", "B", &["type:B"], &["type:Vanilla"]),
        );
        let mut composed = cache
            .compose_independent(&["A".into(), "B".into()])
            .unwrap();
        composed.comparisons.push(SavedBodyComparison {
            key: "type:C/method:Run".into(),
            mod_name: "A".into(),
            value: MergeBodyComparison {
                input: "i".into(),
                source: "s".into(),
                contract: "c".into(),
            },
        });
        assert_eq!(composed.plan.files.len(), 2);
        assert_eq!(composed.plan.included_mods, vec!["A", "B"]);
        assert_eq!(composed.plan.external_edges.len(), 2);
        assert_eq!(composed.plan.wrappers.as_ref().unwrap().len(), 2);
        assert_eq!(composed.comparisons.len(), 1);
        assert_eq!(cache.stats().compositions, 1);
    }

    #[test]
    fn cache_get_returns_a_snapshot_and_updates_hit_count() {
        let mut cache = MergePlanCache::default();
        cache.insert("one".into(), cached("a.ws", "A", &["type:A"], &[]));
        let value = cache.get("one").unwrap();
        assert_eq!(value.plan.included_mods, vec!["A"]);
        assert_eq!(cache.stats().hits, 1);
        assert_eq!(cache.stats().builds, 1);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn cached_plans_with_shared_outputs_cannot_be_composed() {
        let mut cache = MergePlanCache::default();
        cache.insert("A".into(), cached("same.ws", "A", &["type:A"], &[]));
        cache.insert("B".into(), cached("SAME.ws", "B", &["type:B"], &[]));
        assert!(cache
            .compose_independent(&["A".into(), "B".into()])
            .is_none());
    }

    #[test]
    fn cached_plans_with_shared_source_files_cannot_be_composed() {
        let mut cache = MergePlanCache::default();
        cache.insert("A".into(), cached("a.ws", "A", &["type:A"], &[]));
        let mut second = cached("b.ws", "B", &["type:B"], &[]);
        second.plan.source_files.as_mut().unwrap()[0].path = "A.WS".into();
        second.plan.source_files.as_mut().unwrap()[0].mod_name = "a".into();
        cache.insert("B".into(), second);
        assert!(cache
            .compose_independent(&["A".into(), "B".into()])
            .is_none());
    }

    #[test]
    fn cached_plans_with_definition_use_dependencies_cannot_be_composed() {
        let mut cache = MergePlanCache::default();
        cache.insert("A".into(), cached("a.ws", "A", &["type:A"], &["type:B"]));
        cache.insert("B".into(), cached("b.ws", "B", &["type:B"], &[]));
        assert!(cache
            .compose_independent(&["A".into(), "B".into()])
            .is_none());
    }

    #[test]
    fn missing_cached_component_prevents_partial_composition() {
        let mut cache = MergePlanCache::default();
        cache.insert("A".into(), cached("a.ws", "A", &["type:A"], &[]));
        assert!(cache
            .compose_independent(&["A".into(), "B".into()])
            .is_none());
    }
}
