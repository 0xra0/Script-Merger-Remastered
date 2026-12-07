//! Safe compiled-body comparison for script merge planning.
//!
//! Ported from `WitcherScriptMerger.Engine/BlobMerging/BlobBodyComparisons.cs`.
//! A recovered body is offered to merge planning only after every version in
//! the conflict (including Vanilla) recompiles and preserves both its function
//! contract and normalized control-flow graph.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use crate::artifacts::BlobMergeArtifactCache;
use crate::compiler_references::ResolvedCompilerReferences;
pub use crate::merge_plan::{MergeConflict, MergeModule, MergeOption, MergePlan};
use crate::merge_plan_cache::SavedBodyComparison;

use wscompiler_core::ast::{ClassDecl, EnumDecl, FunctionDecl, Item, SourceFile};
use wscompiler_core::recovery::{
    function_contract, write_source, BlobDecompiler, ControlFlowComparison, ControlFlowContext,
    EnumResolver,
};
use wscompiler_core::script_blob::ScriptBlob;
use wscompiler_core::{CompilationReferences, Compiler, Symbols};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeInputFile {
    pub path: String,
    pub sha256: String,
}

/// Inputs used to prepare comparable function bodies.
///
/// `reference_paths` and `reference_sources` are the Rust equivalent of the
/// path/declaration pair returned by the original `BlobMergeBuilder.CompilerReferences`.
/// The caller is responsible for resolving active blobs, disabled source files
/// and retained loose merges into these two collections.
#[derive(Debug, Clone)]
pub struct BlobBodyComparisonRequest {
    pub modules: Vec<MergeModule>,
    pub vanilla: Vec<SourceFile>,
    pub snapshot: Vec<MergeInputFile>,
    pub vanilla_directory: PathBuf,
    pub reference_paths: Vec<PathBuf>,
    pub reference_sources: Vec<SourceFile>,
}

impl BlobBodyComparisonRequest {
    /// Attach the paths and declaration-only inputs selected by
    /// `resolve_compiler_references`, matching the C# builder's pair of lists.
    pub fn set_compiler_references(&mut self, references: ResolvedCompilerReferences) {
        self.reference_paths = references.paths;
        self.reference_sources = references.sources;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeBodyComparison {
    /// Canonical identity of the original function declaration.
    pub input: String,
    /// Recovered source used only after successful round-trip validation.
    pub source: String,
    /// Compiled function signature/flags/locals contract.
    pub contract: String,
}

impl MergeBodyComparison {
    /// Matches `MergeBodyComparison.Identity(Item)` in the C# implementation.
    pub fn identity(item: &Item) -> Result<String, BodyComparisonError> {
        let mut identity = write_source(std::slice::from_ref(item))
            .map_err(|error| BodyComparisonError(error.to_string()))?;
        if let Item::FunctionItem(function) = item {
            if let Some(flags) = function.compiled_flags {
                identity.push_str("\ncompiled-flags:");
                identity.push_str(&flags.to_string());
            }
        }
        Ok(identity)
    }
}

/// Scan-local cache shared by planning and merge execution.
///
/// `artifacts` is an in-memory equivalent of the C# body-comparison artifact
/// cache. Persistent, compressed disk artifacts are intentionally separate so
/// cache failures can never affect merge correctness.
#[derive(Debug, Default, Clone)]
pub struct BlobPlanningCache {
    comparisons: HashMap<(String, String), MergeBodyComparison>,
    comparison_order: Vec<(String, String)>,
    attempts: HashSet<String>,
    artifacts: HashMap<String, MergeBodyComparison>,
}

impl BlobPlanningCache {
    pub fn comparisons(&self) -> &HashMap<(String, String), MergeBodyComparison> {
        &self.comparisons
    }

    pub fn try_get(&self, key: &str, mod_name: &str) -> Option<&MergeBodyComparison> {
        self.comparisons.get(&(key.to_owned(), mod_name.to_owned()))
    }

    pub fn was_attempted(&self, attempt: &str) -> bool {
        self.attempts.contains(attempt)
    }

    pub fn record_attempt(&mut self, attempt: String) {
        self.attempts.insert(attempt);
    }

    pub fn attempt_count(&self) -> usize {
        self.attempts.len()
    }

    pub fn store(&mut self, key: String, mod_name: String, comparison: MergeBodyComparison) {
        let identity = (key, mod_name);
        if !self.comparisons.contains_key(&identity) {
            self.comparison_order.push(identity.clone());
        }
        self.comparisons.insert(identity, comparison);
    }

    /// Restore comparison observations from a cached execution plan.
    pub fn restore(&mut self, saved: &[SavedBodyComparison], saved_attempts: &[String]) {
        for comparison in saved {
            self.store(
                comparison.key.clone(),
                comparison.mod_name.clone(),
                comparison.value.clone(),
            );
        }
        self.attempts.extend(saved_attempts.iter().cloned());
    }

    pub fn saved_comparisons(&self) -> Vec<SavedBodyComparison> {
        self.comparison_order
            .iter()
            .filter_map(|(key, mod_name)| {
                self.comparisons
                    .get(&(key.clone(), mod_name.clone()))
                    .map(|value| SavedBodyComparison {
                        key: key.clone(),
                        mod_name: mod_name.clone(),
                        value: value.clone(),
                    })
            })
            .collect()
    }

    pub fn saved_attempts(&self) -> Vec<String> {
        let mut values: Vec<_> = self.attempts.iter().cloned().collect();
        values.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
        values
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyComparisonError(pub String);

impl fmt::Display for BodyComparisonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for BodyComparisonError {}

/// Prepare body comparisons and return `true` when the merge plan must be
/// rebuilt with the newly verified recovered-source forms.
pub fn prepare<F>(
    request: &BlobBodyComparisonRequest,
    plan: &MergePlan,
    cache: &mut BlobPlanningCache,
    progress: F,
) -> Result<bool, BodyComparisonError>
where
    F: FnMut(&str),
{
    prepare_inner(request, plan, cache, None, progress)
}

/// Prepare body comparisons with the persistent compressed artifact cache.
/// A cache read/write failure is a miss only and never changes merge safety.
pub fn prepare_with_artifact_cache<F>(
    request: &BlobBodyComparisonRequest,
    plan: &MergePlan,
    cache: &mut BlobPlanningCache,
    artifacts: &mut BlobMergeArtifactCache,
    progress: F,
) -> Result<bool, BodyComparisonError>
where
    F: FnMut(&str),
{
    prepare_inner(request, plan, cache, Some(artifacts), progress)
}

fn prepare_inner<F>(
    request: &BlobBodyComparisonRequest,
    plan: &MergePlan,
    cache: &mut BlobPlanningCache,
    artifacts: Option<&mut BlobMergeArtifactCache>,
    mut progress: F,
) -> Result<bool, BodyComparisonError>
where
    F: FnMut(&str),
{
    let mut artifacts = artifacts;
    let conflicts: Vec<&MergeConflict> = plan
        .conflicts
        .iter()
        .filter(|conflict| {
            conflict.original.is_some()
                && conflict.key.starts_with("type:")
                && conflict.key.contains("/method:")
                && !cache.was_attempted(&attempt_identity(conflict))
        })
        .collect();

    if conflicts.is_empty() {
        return Ok(false);
    }

    progress(&conflicts[0].key);

    let declarations = all_declarations(request);
    let enum_declarations: Vec<EnumDecl> = declarations
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            Item::EnumItem(declaration) => Some(declaration.clone()),
            _ => None,
        })
        .collect();
    let enums = EnumResolver::read_enums(&enum_declarations)
        .map_err(|error| BodyComparisonError(error.to_string()))?;
    let environment = environment_identity(&request.snapshot, &enums);

    let mut prepared_references: Option<CompilationReferences> = None;
    let mut control_flow_context: Option<ControlFlowContext> = None;
    let mut changed = false;

    for conflict in conflicts {
        progress(&conflict.key);
        cache.record_attempt(attempt_identity(conflict));

        let Some((owner, method)) = split_method_key(&conflict.key) else {
            continue;
        };

        let inputs = conflict.inputs.as_ref().unwrap_or(&conflict.options);
        let mut mod_names = Vec::with_capacity(inputs.len() + 1);
        let mut seen_mods = HashSet::new();
        for mod_name in
            std::iter::once("Vanilla").chain(inputs.iter().map(|option| option.mod_name.as_str()))
        {
            if seen_mods.insert(mod_name.to_owned()) {
                mod_names.push(mod_name.to_owned());
            }
        }

        let mut compared: Vec<(String, MergeBodyComparison)> = Vec::new();
        let mut conflict_succeeded = true;

        for mod_name in mod_names {
            let files = if mod_name == "Vanilla" {
                &request.vanilla
            } else {
                match unique_module(&request.modules, &mod_name) {
                    Ok(module) => &module.files,
                    Err(_) => {
                        conflict_succeeded = false;
                        break;
                    }
                }
            };

            let class = match unique_class(files, owner) {
                Ok(value) => value,
                Err(_) => {
                    conflict_succeeded = false;
                    break;
                }
            };
            let function = match unique_method(class, method) {
                Ok(value) => value,
                Err(_) => {
                    conflict_succeeded = false;
                    break;
                }
            };

            // Annotated add/replace/wrap methods do not have ordinary body forms.
            if function.annotation.is_some() {
                conflict_succeeded = false;
                break;
            }

            let partial = partial_class(class, function);
            let artifact_key = format!(
                "{}{}",
                length_prefixed(&environment),
                length_prefixed(&format!("{partial:?}")),
            );

            if let Some(cached) = cache.artifacts.get(&artifact_key).cloned() {
                compared.push((mod_name, cached));
                continue;
            }
            if let Some(persistent) = artifacts.as_deref_mut() {
                if let Some(cached) =
                    persistent.read_body_comparison("body-comparison", &artifact_key)
                {
                    cache.artifacts.insert(artifact_key.clone(), cached.clone());
                    compared.push((mod_name, cached));
                    continue;
                }
            }

            if prepared_references.is_none() {
                match Compiler::prepare_references(
                    &request.vanilla_directory,
                    &request.reference_paths,
                    None,
                    &request.reference_sources,
                ) {
                    Ok(references) => prepared_references = Some(references),
                    Err(_) => {
                        conflict_succeeded = false;
                        break;
                    }
                }
            }

            if let Some(persistent) = artifacts.as_deref_mut() {
                persistent.record_build();
            }
            let references = prepared_references
                .as_ref()
                .expect("references prepared above");
            let comparison = match compare_partial(
                partial,
                function,
                references,
                &declarations,
                &enums,
                &mut control_flow_context,
            ) {
                Ok(value) => value,
                Err(_) => {
                    conflict_succeeded = false;
                    break;
                }
            };

            cache
                .artifacts
                .insert(artifact_key.clone(), comparison.clone());
            if let Some(persistent) = artifacts.as_deref_mut() {
                let _ =
                    persistent.write_body_comparison("body-comparison", &artifact_key, &comparison);
            }
            compared.push((mod_name, comparison));
        }

        // Do not publish a partial set: every side, including Vanilla, must pass.
        if !conflict_succeeded {
            continue;
        }

        for (mod_name, comparison) in compared {
            cache.store(conflict.key.clone(), mod_name, comparison);
        }
        changed = true;
    }

    Ok(changed)
}

pub fn prepare_without_progress(
    request: &BlobBodyComparisonRequest,
    plan: &MergePlan,
    cache: &mut BlobPlanningCache,
) -> Result<bool, BodyComparisonError> {
    prepare(request, plan, cache, |_| {})
}

pub fn prepare_with_artifact_cache_without_progress(
    request: &BlobBodyComparisonRequest,
    plan: &MergePlan,
    cache: &mut BlobPlanningCache,
    artifacts: &mut BlobMergeArtifactCache,
) -> Result<bool, BodyComparisonError> {
    prepare_with_artifact_cache(request, plan, cache, artifacts, |_| {})
}

fn compare_partial(
    partial: ClassDecl,
    original_function: &FunctionDecl,
    references: &CompilationReferences,
    declarations: &[SourceFile],
    enums: &wscompiler_core::recovery::EnumMap,
    context: &mut Option<ControlFlowContext>,
) -> Result<MergeBodyComparison, BodyComparisonError> {
    let before = Compiler::compile_sources(
        vec![SourceFile::new(
            "comparison.ws",
            vec![Item::ClassItem(partial)],
        )],
        references,
    );
    if !before.success() {
        return Err(BodyComparisonError(
            "The original comparison source did not compile.".into(),
        ));
    }
    let before_bytes = before.blob.as_deref().ok_or_else(|| {
        BodyComparisonError("The original comparison source produced no blob.".into())
    })?;

    let recovered =
        BlobDecompiler::recover_with_enums(before_bytes, "comparison", enums.clone(), declarations)
            .map_err(|error| BodyComparisonError(error.to_string()))?;
    if !recovered.can_merge() {
        return Err(BodyComparisonError(
            "The comparison source could not be recovered safely.".into(),
        ));
    }

    let after = Compiler::compile_sources(recovered.sources(), references);
    if !after.success() {
        return Err(BodyComparisonError(
            "The reconstructed comparison source did not compile.".into(),
        ));
    }
    let after_bytes = after.blob.as_deref().ok_or_else(|| {
        BodyComparisonError("The reconstructed comparison source produced no blob.".into())
    })?;

    let left = ScriptBlob::from_bytes(before_bytes, "comparison before")
        .map_err(|error| BodyComparisonError(error.to_string()))?;
    let right = ScriptBlob::from_bytes(after_bytes, "comparison after")
        .map_err(|error| BodyComparisonError(error.to_string()))?;
    let left_functions = left.all_functions();
    let right_functions = right.all_functions();
    if left_functions.len() != 1 || right_functions.len() != 1 {
        return Err(BodyComparisonError(
            "The comparison blob did not contain exactly one function.".into(),
        ));
    }
    let left_method = left_functions[0];
    let right_method = right_functions[0];

    if context.is_none() {
        *context = Some(
            ControlFlowContext::from_declarations(declarations)
                .map_err(|error| BodyComparisonError(error.to_string()))?,
        );
    }
    let context = context.as_ref().expect("context initialized above");
    let contract = function_contract(&left, left_method);
    if contract != function_contract(&right, right_method) {
        return Err(BodyComparisonError(
            "The comparison form changed the function contract.".into(),
        ));
    }

    let left_flow =
        ControlFlowComparison::read_with_context(&left, left_method, Some(context), None)
            .map_err(|error| BodyComparisonError(error.to_string()))?;
    let right_flow =
        ControlFlowComparison::read_with_context(&right, right_method, Some(context), None)
            .map_err(|error| BodyComparisonError(error.to_string()))?;
    if left_flow.graph != right_flow.graph {
        return Err(BodyComparisonError(
            "The comparison form changed qualified control flow.".into(),
        ));
    }

    let recovered_function = recovered_function(&recovered.files)?;
    let source = write_source(&[Item::FunctionItem(recovered_function)])
        .map_err(|error| BodyComparisonError(error.to_string()))?;
    let input = MergeBodyComparison::identity(&Item::FunctionItem(original_function.clone()))?;

    Ok(MergeBodyComparison {
        input,
        source,
        contract,
    })
}

fn recovered_function(
    files: &[wscompiler_core::RecoveredFile],
) -> Result<FunctionDecl, BodyComparisonError> {
    let classes: Vec<_> = files
        .iter()
        .flat_map(|file| file.declarations.iter())
        .filter_map(|item| match item {
            Item::ClassItem(class) => Some(class),
            _ => None,
        })
        .collect();
    if classes.len() != 1 || classes[0].methods.len() != 1 {
        return Err(BodyComparisonError(
            "Recovered comparison source did not contain exactly one class method.".into(),
        ));
    }
    Ok(classes[0].methods[0].clone())
}

fn partial_class(class: &ClassDecl, function: &FunctionDecl) -> ClassDecl {
    ClassDecl {
        name: class.name.clone(),
        line: 0,
        has_auto_state_default: false,
        parent: class.parent.clone(),
        state_machine_of: class.state_machine_of.clone(),
        is_import: class.is_import,
        is_abstract: class.is_abstract,
        is_state_machine: class.is_state_machine,
        is_struct: class.is_struct,
        fields: Vec::new(),
        methods: vec![function.clone()],
        defaults: Vec::new(),
        hints: Vec::new(),
        binary_defaults: Vec::new(),
        requires_binary_defaults: false,
    }
}

fn all_declarations(request: &BlobBodyComparisonRequest) -> Vec<SourceFile> {
    request
        .vanilla
        .iter()
        .cloned()
        .chain(
            request
                .modules
                .iter()
                .flat_map(|module| module.files.iter().cloned()),
        )
        .collect()
}

fn unique_module<'a>(modules: &'a [MergeModule], name: &str) -> Result<&'a MergeModule, ()> {
    let mut matches = modules.iter().filter(|module| module.name == name);
    let value = matches.next().ok_or(())?;
    if matches.next().is_some() {
        return Err(());
    }
    Ok(value)
}

fn unique_class<'a>(files: &'a [SourceFile], owner: &str) -> Result<&'a ClassDecl, ()> {
    let mut matches = files
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| {
            if let Item::ClassItem(class) = item {
                (Symbols::class_key(class) == owner).then_some(class)
            } else {
                None
            }
        });
    let value = matches.next().ok_or(())?;
    if matches.next().is_some() {
        return Err(());
    }
    Ok(value)
}

fn unique_method<'a>(class: &'a ClassDecl, name: &str) -> Result<&'a FunctionDecl, ()> {
    let mut matches = class
        .methods
        .iter()
        .filter(|function| function.name == name);
    let value = matches.next().ok_or(())?;
    if matches.next().is_some() {
        return Err(());
    }
    Ok(value)
}

fn split_method_key(key: &str) -> Option<(&str, &str)> {
    if !key.starts_with("type:") {
        return None;
    }
    let separator = key.find("/method:")?;
    Some((&key[5..separator], &key[separator + 8..]))
}

fn attempt_identity(conflict: &MergeConflict) -> String {
    let inputs = conflict.inputs.as_ref().unwrap_or(&conflict.options);
    let mut ordered: Vec<&MergeOption> = inputs.iter().collect();
    // Stable sorting preserves the original order among repeated entries for one mod.
    ordered.sort_by(|left, right| ordinal_cmp(&left.mod_name, &right.mod_name));

    let mut result = String::new();
    push_component(&mut result, &conflict.key);
    for option in ordered {
        push_component(&mut result, &option.mod_name);
        push_component(&mut result, &option.id);
    }
    result
}

fn environment_identity(
    snapshot: &[MergeInputFile],
    enums: &wscompiler_core::recovery::EnumMap,
) -> String {
    let mut result = String::new();
    for input in snapshot.iter().filter(|input| {
        input.path.to_ascii_lowercase().ends_with(".ws")
            || input.path.to_ascii_lowercase().ends_with(".rsblob")
    }) {
        push_component(&mut result, &input.path);
        push_component(&mut result, &input.sha256);
    }

    let mut enum_names: Vec<_> = enums.iter().collect();
    enum_names.sort_by(|left, right| ordinal_cmp(left.0, right.0));
    for (enum_name, members) in enum_names {
        push_component(&mut result, enum_name);
        let mut values: Vec<_> = members.iter().collect();
        values.sort_by(|left, right| left.0.cmp(right.0));
        for (number, member) in values {
            push_component(&mut result, &number.to_string());
            push_component(&mut result, member);
        }
    }
    result
}

/// Match `StringComparer.Ordinal`, which compares UTF-16 code units rather
/// than UTF-8 bytes (the order differs for some supplementary-plane text).
fn ordinal_cmp(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn push_component(target: &mut String, value: &str) {
    target.push_str(&value.len().to_string());
    target.push(':');
    target.push_str(value);
}

fn length_prefixed(value: &str) -> String {
    format!("{}:{value}", value.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wscompiler_core::ast::{FunctionSpecifiers, TypeRef};

    fn option(id: &str, mod_name: &str) -> MergeOption {
        MergeOption {
            id: id.into(),
            mod_name: mod_name.into(),
            source: String::new(),
        }
    }

    fn empty_request() -> BlobBodyComparisonRequest {
        BlobBodyComparisonRequest {
            modules: Vec::new(),
            vanilla: Vec::new(),
            snapshot: Vec::new(),
            vanilla_directory: PathBuf::from("vanilla"),
            reference_paths: Vec::new(),
            reference_sources: Vec::new(),
        }
    }

    #[test]
    fn ignores_non_method_and_new_declaration_conflicts() {
        let plan = MergePlan {
            conflicts: vec![
                MergeConflict {
                    key: "type:C/field:x".into(),
                    options: vec![option("1", "A")],
                    original: Some("old".into()),
                    inputs: None,
                },
                MergeConflict {
                    key: "type:C/method:Run".into(),
                    options: vec![option("2", "A")],
                    original: None,
                    inputs: None,
                },
            ],
            ..Default::default()
        };
        let mut cache = BlobPlanningCache::default();
        let mut progress_calls = 0;
        let changed =
            prepare(&empty_request(), &plan, &mut cache, |_| progress_calls += 1).unwrap();
        assert!(!changed);
        assert_eq!(progress_calls, 0);
        assert_eq!(cache.attempt_count(), 0);
    }

    #[test]
    fn skips_conflicts_that_were_already_attempted_for_the_same_inputs() {
        let conflict = MergeConflict {
            key: "type:C/method:Run".into(),
            options: vec![option("2", "A")],
            original: Some("old".into()),
            inputs: None,
        };
        let plan = MergePlan {
            conflicts: vec![conflict.clone()],
            ..Default::default()
        };
        let mut cache = BlobPlanningCache::default();
        cache.record_attempt(attempt_identity(&conflict));
        let changed = prepare(&empty_request(), &plan, &mut cache, |_| {
            panic!("no eligible conflict")
        });
        assert_eq!(changed.unwrap(), false);
        assert_eq!(cache.attempt_count(), 1);
    }

    #[test]
    fn attempt_identity_keeps_repeated_inputs_but_sorts_by_mod() {
        let first = MergeConflict {
            key: "type:C/method:Run".into(),
            options: vec![option("2", "B"), option("1", "A"), option("3", "A")],
            original: Some("old".into()),
            inputs: None,
        };
        let reordered = MergeConflict {
            key: first.key.clone(),
            options: vec![option("1", "A"), option("2", "B"), option("3", "A")],
            original: first.original.clone(),
            inputs: None,
        };
        let changed = MergeConflict {
            key: first.key.clone(),
            options: vec![option("1", "A"), option("2", "B")],
            original: first.original.clone(),
            inputs: None,
        };
        assert_eq!(attempt_identity(&first), attempt_identity(&reordered));
        assert_ne!(attempt_identity(&first), attempt_identity(&changed));
    }

    #[test]
    fn function_identity_includes_compiled_flags_not_written_to_source() {
        let function = FunctionDecl {
            name: "Run".into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: Some(TypeRef::new("Int32")),
            body: Some(Vec::new()),
            annotation: None,
            compiled_flags: Some(17),
            line: 0,
            uses_wrapped_method: false,
        };
        let identity = MergeBodyComparison::identity(&Item::FunctionItem(function)).unwrap();
        assert!(identity.ends_with("\ncompiled-flags:17"));
    }

    #[test]
    fn planning_cache_restores_saved_comparisons_and_attempts() {
        let saved = vec![SavedBodyComparison {
            key: "type:C/method:Run".into(),
            mod_name: "ModA".into(),
            value: MergeBodyComparison {
                input: "i".into(),
                source: "s".into(),
                contract: "c".into(),
            },
        }];
        let attempts = vec!["attempt-1".into()];
        let mut cache = BlobPlanningCache::default();
        cache.restore(&saved, &attempts);
        assert_eq!(
            cache.try_get("type:C/method:Run", "ModA"),
            Some(&saved[0].value)
        );
        assert!(cache.was_attempted("attempt-1"));
        assert_eq!(cache.saved_comparisons(), saved);
        assert_eq!(cache.saved_attempts(), attempts);
    }

    #[test]
    fn planning_cache_replacement_preserves_comparison_insertion_order() {
        let mut cache = BlobPlanningCache::default();
        cache.store(
            "first".into(),
            "A".into(),
            MergeBodyComparison {
                input: "1".into(),
                source: "old".into(),
                contract: "c".into(),
            },
        );
        cache.store(
            "second".into(),
            "B".into(),
            MergeBodyComparison {
                input: "2".into(),
                source: "s".into(),
                contract: "c".into(),
            },
        );
        cache.store(
            "first".into(),
            "A".into(),
            MergeBodyComparison {
                input: "1".into(),
                source: "new".into(),
                contract: "c".into(),
            },
        );
        let saved = cache.saved_comparisons();
        assert_eq!(
            saved
                .iter()
                .map(|value| value.key.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
        assert_eq!(saved[0].value.source, "new");
    }

    #[test]
    fn method_key_split_preserves_owner_and_method_names() {
        assert_eq!(
            split_method_key("type:CStateRun/method:Execute"),
            Some(("CStateRun", "Execute"))
        );
        assert_eq!(split_method_key("type:C/field:x"), None);
    }

    #[test]
    fn ordinal_sort_matches_dotnet_utf16_code_unit_order() {
        // U+10000 sorts before U+E000 in UTF-16 because its high surrogate is
        // D800, even though UTF-8/code-point order places U+E000 first.
        assert_eq!(
            ordinal_cmp("\u{10000}", "\u{E000}"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn snapshot_identity_ignores_non_script_inputs() {
        let snapshot = vec![
            MergeInputFile {
                path: "mod/content/scripts/a.ws".into(),
                sha256: "aa".into(),
            },
            MergeInputFile {
                path: "mod/content/texture.xbm".into(),
                sha256: "bb".into(),
            },
        ];
        let enums = HashMap::new();
        let first = environment_identity(&snapshot, &enums);
        let second = environment_identity(&snapshot[..1], &enums);
        assert_eq!(first, second);
    }
}
