//! Readiness evaluation for a resolved blob-merge selection.
//!
//! This ports the deterministic selection-failure, output-collision and
//! readiness-projection portions of
//! `BlobMerging/BlobMergePreflight.cs`, plus
//! `BlobMerging/BlobMergeSymbolOutputs.cs`.
//!
//! The Windows file-index scanner, live `LoadedBlobMerge` preparation,
//! connected-source recovery, linked conflict grouping and persisted scope
//! invalidation are not implemented here. The platform/scanner adapter must
//! provide a resolved `MergePlan`, source states and an input fingerprint.
//! The fingerprint must change whenever any input that can affect the plan or
//! its output checks changes.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use wscompiler_core::ast::{Expr, ExprKind, Item};
use wscompiler_core::script_blob::ScriptDefaultNode;

use crate::blob_merge_check_cache::{BlobMergeReadiness, DeferredText};
use crate::merge_build::{safe_path, BlobMergeManifest};
use crate::merge_inventory::MergeInventorySnapshot;
use crate::merge_plan::MergePlan;
use crate::script_symbols::{script_symbol_function_key, script_symbol_key};

const LOAD_ORDER_UNAVAILABLE: &str =
    "Load order is unavailable. Check the Game Documents and mod.io folders, then refresh.";
const SELECTION_NOT_CHECKED: &str =
    "The selected source was not checked. Refresh conflicts before merging.";
const CACHES_CLEARED: &str = "Caches were cleared. Refresh conflicts before merging.";
const EDITED_COMPILED_OUTPUT: &str = "The compiled merge was edited outside Script Merger. Preserve those changes before rebuilding it.";

/// Scanner facts needed to decide whether a selected source is a conventional
/// installed blob. A mod.io blob is deliberately not a selectable recovery
/// source, matching C# `BlobMergePreflight.IsConventionalBlob`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightSourceState {
    pub name: String,
    pub is_blob: bool,
    pub is_mod_io: bool,
}

/// Inputs supplied by the scanner and planner after source loading/recovery.
/// `input_fingerprint` is the caller's identity for all mutable scan inputs;
/// omitting a dependency from it can make this in-memory cache stale.
pub struct BlobMergePreflightRequest<'a> {
    pub selection: &'a [String],
    pub input_fingerprint: &'a str,
    pub order_known: bool,
    pub failure: Option<&'a str>,
    pub recovery_failures: &'a HashMap<String, DeferredText>,
    pub loaded: bool,
    pub sources: &'a [PreflightSourceState],
    pub plan: &'a MergePlan,
    pub mods_directory: &'a Path,
    pub loose_mod_name: &'a str,
    pub compiled_placement_name: &'a str,
    pub inventory: &'a MergeInventorySnapshot,
    /// Paths are Mods-root-relative; values are the currently observed SHA-256
    /// hashes of previously installed outputs.
    pub previous_outputs: &'a HashMap<String, String>,
    pub previous_manifest: Option<&'a BlobMergeManifest>,
}

/// Result plus the output-presence observations used by the C# scope cache.
/// Keys are normalized Mods-root-relative paths in the Rust implementation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreflightInspection {
    pub readiness: BlobMergeReadiness,
    pub checked_outputs: BTreeMap<String, bool>,
}

/// Per-scan memoization for resolved preflight requests.
///
/// This cache is intentionally in-memory and conservative. Persistent cache
/// validation remains the responsibility of `BlobMergeCheckCache`; callers
/// should call `refresh` after a scan refresh or change of source snapshot.
#[derive(Debug, Default)]
pub struct BlobMergePreflight {
    invalidated: bool,
    results: HashMap<String, PreflightInspection>,
}

impl BlobMergePreflight {
    pub fn new() -> Self {
        Self::default()
    }

    /// Invalidate all results. Until `refresh` is called, inspection fails
    /// closed just like C# `BlobMergePreflight.Invalidate`.
    pub fn invalidate(&mut self) {
        self.invalidated = true;
        self.results.clear();
    }

    /// Start a new scan epoch and permit new inspections.
    pub fn refresh(&mut self) {
        self.invalidated = false;
        self.results.clear();
    }

    pub fn cached_result_count(&self) -> usize {
        self.results.len()
    }

    /// Inspect a resolved selection. A cached result is reused only when the
    /// selection and caller-supplied input fingerprint are identical.
    pub fn inspect(&mut self, request: &BlobMergePreflightRequest<'_>) -> PreflightInspection {
        if self.invalidated {
            return failed(CACHES_CLEARED, None);
        }

        let key = cache_key(request.input_fingerprint, request.selection);
        if let Some(value) = self.results.get(&key) {
            return value.clone();
        }

        let value = inspect_uncached(request);
        self.results.insert(key, value.clone());
        value
    }
}

fn inspect_uncached(request: &BlobMergePreflightRequest<'_>) -> PreflightInspection {
    if !request.order_known {
        return failed(LOAD_ORDER_UNAVAILABLE, None);
    }
    if let Some(error) = request.failure {
        return failed(error, None);
    }
    if let Some(error) = &request.inventory.load_error {
        return failed(
            &format!("The merge inventory could not be read safely: {error}"),
            None,
        );
    }

    let selected = distinct_ignore_ascii_case(request.selection);
    if let Some(name) = selected.iter().find(|name| {
        request
            .recovery_failures
            .keys()
            .any(|failed| failed.eq_ignore_ascii_case(name))
    }) {
        let failure = request
            .recovery_failures
            .iter()
            .find(|(failed, _)| failed.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| DeferredText::new(SELECTION_NOT_CHECKED));
        return failed_deferred(failure, None);
    }

    if !request.loaded
        || selected.is_empty()
        || selected.iter().any(|name| {
            !request.sources.iter().any(|source| {
                source.is_blob && !source.is_mod_io && source.name.eq_ignore_ascii_case(name)
            })
        })
    {
        return failed(SELECTION_NOT_CHECKED, None);
    }

    let mut checked_outputs = BTreeMap::new();
    if let Err(message) = check_output_paths(request, &mut checked_outputs) {
        return failed(&message, None);
    }
    if has_edited_compiled_output(request) {
        return failed(EDITED_COMPILED_OUTPUT, None);
    }

    match ready_result(request) {
        Ok(readiness) => PreflightInspection {
            readiness,
            checked_outputs,
        },
        Err(message) => failed(&message, None),
    }
}

fn check_output_paths(
    request: &BlobMergePreflightRequest<'_>,
    checked: &mut BTreeMap<String, bool>,
) -> Result<(), String> {
    if request.plan.needs_compilation() {
        let relative = normalize_separators(request.compiled_placement_name);
        let physical = safe_path(request.mods_directory, Path::new(&relative))
            .map_err(|error| error.to_string())?;
        let occupied = file_or_directory_exists(&physical).map_err(|error| error.to_string())?;
        checked.insert(relative, occupied);
    }

    for file in request.plan.files.iter().filter(|file| !file.compile) {
        let relative_file = normalize_separators(&file.path);
        let relative = format!(
            "{}/content/scripts/{}",
            request.loose_mod_name, relative_file
        );
        // A planned script path is relative to content/scripts, not merely to
        // the Mods root. Keep it inside that directory even if a malformed
        // plan contains parent components.
        let scripts_root_relative = format!("{}/content/scripts", request.loose_mod_name);
        let scripts_root = safe_path(request.mods_directory, Path::new(&scripts_root_relative))
            .map_err(|error| error.to_string())?;
        safe_path(&scripts_root, Path::new(&relative_file)).map_err(|error| error.to_string())?;
        let physical = safe_path(request.mods_directory, Path::new(&relative))
            .map_err(|error| error.to_string())?;

        // Existing outputs from the previous blob merge are replaceable and
        // must not be treated as collisions.
        if contains_path_key(request.previous_outputs, &relative) {
            continue;
        }

        let occupied = file_or_directory_exists(&physical).map_err(|error| error.to_string())?;
        checked.insert(relative.clone(), occupied);
        if occupied && !is_registered_loose_merge_output(request, &relative) {
            return Err(format!(
                "An existing merge already owns {relative}. Remove that merge before rebuilding."
            ));
        }
    }

    Ok(())
}

fn is_registered_loose_merge_output(
    request: &BlobMergePreflightRequest<'_>,
    output_path: &str,
) -> bool {
    let prefix = format!("{}/content/scripts/", request.loose_mod_name);
    let Some(relative_path) = strip_prefix_ignore_ascii_case(output_path, &prefix) else {
        return false;
    };

    request.inventory.merges.iter().any(|merge| {
        !merge.is_blob_merge()
            && merge
                .merged_mod_name
                .eq_ignore_ascii_case(request.loose_mod_name)
            && normalize_separators(&merge.relative_path).eq_ignore_ascii_case(relative_path)
    })
}

fn has_edited_compiled_output(request: &BlobMergePreflightRequest<'_>) -> bool {
    let Some(previous) = request.previous_manifest else {
        return false;
    };

    previous
        .outputs
        .iter()
        .filter(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"))
        .any(|output| {
            find_path_value(request.previous_outputs, &output.path)
                .is_some_and(|actual| !actual.is_empty() && actual != output.sha256.as_str())
        })
}

fn ready_result(request: &BlobMergePreflightRequest<'_>) -> Result<BlobMergeReadiness, String> {
    let mut output_paths = Vec::new();
    for file in &request.plan.files {
        if !output_paths
            .iter()
            .any(|path: &String| path.eq_ignore_ascii_case(&file.path))
        {
            output_paths.push(file.path.clone());
        }
    }

    let included = &request.plan.included_mods;
    let blob_inputs = request
        .sources
        .iter()
        .filter(|source| {
            source.is_blob
                && included
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&source.name))
        })
        .map(|source| source.name.clone())
        .collect();

    Ok(BlobMergeReadiness {
        available: true,
        failure: None,
        blocking_enum: None,
        merge_inputs: Some(included.clone()),
        blob_inputs: Some(blob_inputs),
        source_files: request.plan.source_files.clone(),
        output_paths: Some(output_paths),
        needs_compilation: request.plan.needs_compilation(),
        symbol_outputs: Some(symbol_outputs(request.plan)?),
    })
}

/// Port of `BlobMergeSymbolOutputs.Create`. Keys are upper-invariant symbol
/// paths, while output paths retain their first-seen spelling and order.
pub fn symbol_outputs(plan: &MergePlan) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut result = BTreeMap::<String, Vec<String>>::new();
    for file in &plan.files {
        for item in &file.items {
            for key in item_symbol_keys(item)? {
                let key = key.to_uppercase();
                let paths = result.entry(key).or_default();
                if !paths
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&file.path))
                {
                    paths.push(file.path.clone());
                }
            }
        }
    }
    Ok(result)
}

fn item_symbol_keys(item: &Item) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    match item {
        Item::ClassItem(class) => {
            let scope = class
                .state_machine_of
                .as_deref()
                .filter(|machine| !machine.is_empty())
                .map(|machine| format!("{machine}State{}", class.name))
                .unwrap_or_else(|| class.name.clone());

            if class.state_machine_of.is_none() {
                keys.push(create_symbol_key(&["Types", &class.name])?);
            }

            for field in class
                .fields
                .iter()
                .filter(|field| !field.specifiers.is_import)
            {
                for name in &field.names {
                    keys.push(create_symbol_key(&["Fields", &scope, name])?);
                }
            }

            for default in &class.binary_defaults {
                default_member_keys(&scope, &default.property, &default.children, &mut keys)?;
            }

            // C# GroupBy(field).Select(group => group.Last()) retains the first
            // group position but uses the last value for each default field.
            let mut grouped: Vec<(&str, &Expr)> = Vec::new();
            for default in &class.defaults {
                if let Some(index) = grouped
                    .iter()
                    .position(|(field, _)| *field == default.field.as_str())
                {
                    grouped[index].1 = &default.value;
                } else {
                    grouped.push((&default.field, &default.value));
                }
            }
            for (property, value) in grouped {
                let children = default_expression_children(value);
                default_member_keys(&scope, property, &children, &mut keys)?;
            }

            for method in &class.methods {
                keys.push(function_symbol_key(&scope, &method.name)?);
            }
        }
        Item::FunctionItem(function) => {
            let scope = function
                .annotation
                .as_ref()
                .and_then(|annotation| annotation.class.as_deref())
                .unwrap_or("");
            keys.push(function_symbol_key(scope, &function.name)?);
        }
        Item::FieldItem(field) => {
            if let Some(owner) = field
                .annotation
                .as_ref()
                .and_then(|annotation| annotation.class.as_deref())
            {
                for name in &field.names {
                    keys.push(create_symbol_key(&["Fields", owner, name])?);
                }
            }
        }
        Item::EnumItem(enumeration) => {
            keys.push(create_symbol_key(&["Enums", &enumeration.name])?);
        }
    }
    Ok(keys)
}

fn default_expression_children(expression: &Expr) -> Vec<ScriptDefaultNode> {
    match &expression.kind {
        ExprKind::DefaultArray(values) => values
            .iter()
            .map(|value| ScriptDefaultNode {
                key: String::new(),
                value: String::new(),
                children: default_expression_children(value),
            })
            .collect(),
        ExprKind::DefaultStruct(fields) => fields
            .iter()
            .map(|field| ScriptDefaultNode {
                key: field.field.clone(),
                value: String::new(),
                children: default_expression_children(&field.value),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn default_member_keys(
    owner: &str,
    property: &str,
    children: &[ScriptDefaultNode],
    output: &mut Vec<String>,
) -> Result<(), String> {
    if !children.is_empty() && children.iter().all(|child| !child.key.is_empty()) {
        for child in children {
            let nested = format!("{property}.{}", child.key);
            default_member_keys(owner, &nested, &child.children, output)?;
        }
    } else {
        output.push(create_symbol_key(&["Defaults", owner, property])?);
    }
    Ok(())
}

fn function_symbol_key(scope: &str, name: &str) -> Result<String, String> {
    script_symbol_function_key(scope, name).map_err(|error| error.to_string())
}

fn create_symbol_key(components: &[&str]) -> Result<String, String> {
    script_symbol_key(components).map_err(|error| error.to_string())
}

fn failed(message: &str, blocking_enum: Option<String>) -> PreflightInspection {
    failed_deferred(DeferredText::new(message), blocking_enum)
}

fn failed_deferred(failure: DeferredText, blocking_enum: Option<String>) -> PreflightInspection {
    PreflightInspection {
        readiness: BlobMergeReadiness {
            available: false,
            failure: Some(failure),
            blocking_enum,
            ..BlobMergeReadiness::default()
        },
        checked_outputs: BTreeMap::new(),
    }
}

fn file_or_directory_exists(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.is_file() || metadata.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn cache_key(fingerprint: &str, selection: &[String]) -> String {
    let mut names = distinct_ignore_ascii_case(selection);
    names.sort_by(|left, right| {
        left.to_ascii_lowercase()
            .cmp(&right.to_ascii_lowercase())
            .then_with(|| left.cmp(right))
    });
    // Mod names are matched case-insensitively everywhere else, so the cache
    // key must not depend on the casing used by the caller's selection.
    format!(
        "{fingerprint}\n{}",
        names
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join("\n")
    )
}

fn distinct_ignore_ascii_case(values: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if !result
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(value))
        {
            result.push(value.clone());
        }
    }
    result
}

fn normalize_separators(path: &str) -> String {
    path.replace('\\', "/")
}

fn normalized_path_key(path: &str) -> String {
    normalize_separators(path).to_ascii_lowercase()
}

fn contains_path_key(values: &HashMap<String, String>, path: &str) -> bool {
    let wanted = normalized_path_key(path);
    values
        .keys()
        .any(|candidate| normalized_path_key(candidate) == wanted)
}

fn find_path_value<'a>(values: &'a HashMap<String, String>, path: &str) -> Option<&'a str> {
    let wanted = normalized_path_key(path);
    values
        .iter()
        .find(|(candidate, _)| normalized_path_key(candidate) == wanted)
        .map(|(_, value)| value.as_str())
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    value
        .get(..prefix.len())
        .filter(|candidate| candidate.eq_ignore_ascii_case(prefix))
        .map(|_| &value[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_build::{MergeInputFile, MergeOutputFile};
    use crate::merge_inventory::InventoryMerge;
    use crate::merge_plan::{MergeSourceFile, PlannedFile};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use wscompiler_core::ast::{
        Annotation, AnnotationKind, ClassDecl, DefaultAssignment, EnumDecl, Expr, ExprKind,
        FieldDecl, FieldSpecifiers, FunctionDecl, FunctionSpecifiers, Item, TypeRef,
    };

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "smr-preflight-{label}-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn source(name: &str, is_blob: bool, is_mod_io: bool) -> PreflightSourceState {
        PreflightSourceState {
            name: name.into(),
            is_blob,
            is_mod_io,
        }
    }

    fn basic_request<'a>(
        selection: &'a [String],
        sources: &'a [PreflightSourceState],
        plan: &'a MergePlan,
        mods: &'a Path,
        inventory: &'a MergeInventorySnapshot,
        recovery: &'a HashMap<String, DeferredText>,
        previous_outputs: &'a HashMap<String, String>,
    ) -> BlobMergePreflightRequest<'a> {
        BlobMergePreflightRequest {
            selection,
            input_fingerprint: "scan-1",
            order_known: true,
            failure: None,
            recovery_failures: recovery,
            loaded: true,
            sources,
            plan,
            mods_directory: mods,
            loose_mod_name: "mod0000_MergedFiles",
            compiled_placement_name: "modzzSMR_MergedCompiled",
            inventory,
            previous_outputs,
            previous_manifest: None,
        }
    }

    fn loose_plan(path: &str) -> MergePlan {
        MergePlan {
            files: vec![PlannedFile {
                path: path.into(),
                items: vec![Item::EnumItem(EnumDecl {
                    name: "E".into(),
                    members: vec![("A".into(), None)],
                    lines: vec![1],
                })],
                compile: false,
                owners: vec!["A".into()],
            }],
            included_mods: vec!["A".into()],
            source_files: Some(vec![MergeSourceFile {
                mod_name: "A".into(),
                path: path.into(),
            }]),
            ..MergePlan::default()
        }
    }

    #[test]
    fn unavailable_load_order_fails_closed() {
        let root = temp_dir("load-order");
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let mut request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        request.order_known = false;
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(!result.readiness.available);
        assert_eq!(
            result.readiness.failure.unwrap().text,
            LOAD_ORDER_UNAVAILABLE
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_and_mod_io_sources_are_not_selectable() {
        let root = temp_dir("source-kind");
        let selected = vec!["A".into()];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        for candidate in [source("A", false, false), source("A", true, true)] {
            let sources = vec![candidate];
            let request = basic_request(
                &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
            );
            assert!(
                !BlobMergePreflight::new()
                    .inspect(&request)
                    .readiness
                    .available
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_failure_is_returned_for_the_selected_source() {
        let root = temp_dir("recovery-failure");
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::from([("a".into(), DeferredText::new("source recovery failed"))]);
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert_eq!(
            result.readiness.failure.unwrap().text,
            "source recovery failed"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unregistered_existing_loose_output_blocks_readiness() {
        let root = temp_dir("loose-collision");
        let output = root.join("mod0000_MergedFiles/content/scripts/a.ws");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, "not ours").unwrap();
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(!result.readiness.available);
        assert!(result
            .readiness
            .failure
            .unwrap()
            .text
            .contains("already owns"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registered_ordinary_merge_output_can_be_replaced() {
        let root = temp_dir("registered-output");
        let output = root.join("mod0000_MergedFiles/content/scripts/a.ws");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, "old merge").unwrap();
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot {
            merges: vec![InventoryMerge {
                relative_path: "a.ws".into(),
                merged_mod_name: "MOD0000_MERGEDFILES".into(),
                ..InventoryMerge::default()
            }],
            ..MergeInventorySnapshot::default()
        };
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(result.readiness.available, "{:?}", result.readiness.failure);
        assert_eq!(
            result
                .checked_outputs
                .get("mod0000_MergedFiles/content/scripts/a.ws"),
            Some(&true)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn previous_blob_merge_output_is_not_treated_as_collision() {
        let root = temp_dir("previous-output");
        let output = root.join("mod0000_MergedFiles/content/scripts/a.ws");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, "previous output").unwrap();
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::from([(
            "mod0000_MergedFiles\\content\\scripts\\a.ws".into(),
            "old-hash".into(),
        )]);
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(result.readiness.available, "{:?}", result.readiness.failure);
        assert!(result.checked_outputs.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compiled_placement_is_observed_but_not_blocked_by_presence_alone() {
        let root = temp_dir("compiled-presence");
        fs::create_dir_all(root.join("modzzSMR_MergedCompiled")).unwrap();
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "compiled.ws".into(),
                items: vec![Item::EnumItem(EnumDecl {
                    name: "E".into(),
                    members: vec![("A".into(), None)],
                    lines: vec![1],
                })],
                compile: true,
                owners: vec!["A".into()],
            }],
            included_mods: vec!["A".into()],
            ..MergePlan::default()
        };
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(result.readiness.available, "{:?}", result.readiness.failure);
        assert_eq!(
            result.checked_outputs.get("modzzSMR_MergedCompiled"),
            Some(&true)
        );
        assert!(result.readiness.needs_compilation);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn edited_previous_compiled_blob_blocks_rebuild() {
        let root = temp_dir("edited-compiled");
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::from([(
            "modzzSMR_MergedCompiled/content/scripts.ws.rsblob".into(),
            "CHANGED".into(),
        )]);
        let manifest = BlobMergeManifest {
            id: "id".into(),
            mods_root: root.to_string_lossy().into_owned(),
            loose_mod: "mod0000_MergedFiles".into(),
            compiled_mod: "modzzSMR_MergedCompiled".into(),
            compiled_priority: None,
            inputs: Vec::<MergeInputFile>::new(),
            outputs: vec![MergeOutputFile {
                path: "modzzSMR_MergedCompiled/content/scripts.ws.rsblob".into(),
                sha256: "EXPECTED".into(),
                mods: None,
            }],
            mods: vec!["A".into()],
            settings_sha256: None,
            schema: 4,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        let mut request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        request.previous_manifest = Some(&manifest);
        let result = BlobMergePreflight::new().inspect(&request);
        assert_eq!(
            result.readiness.failure.unwrap().text,
            EDITED_COMPILED_OUTPUT
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn readiness_projects_plan_inputs_sources_and_distinct_paths() {
        let root = temp_dir("ready-projection");
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false), source("B", false, false)];
        let mut plan = loose_plan("a.ws");
        let duplicate = plan.files[0].clone();
        plan.files.push(duplicate);
        plan.included_mods.push("B".into());
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(result.readiness.available);
        assert_eq!(result.readiness.merge_inputs.unwrap(), vec!["A", "B"]);
        assert_eq!(result.readiness.blob_inputs.unwrap(), vec!["A"]);
        assert_eq!(result.readiness.source_files.unwrap()[0].mod_name, "A");
        assert_eq!(result.readiness.output_paths.unwrap(), vec!["a.ws"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cache_key_is_selection_order_independent_and_fingerprint_sensitive() {
        let root = temp_dir("cache-key");
        let sources = vec![source("A", true, false), source("B", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let selected_ab = vec!["A".into(), "B".into()];
        let selected_ba = vec!["b".into(), "a".into()];
        let mut cache = BlobMergePreflight::new();
        let first = basic_request(
            &selected_ab,
            &sources,
            &plan,
            &root,
            &inventory,
            &recovery,
            &previous,
        );
        let _ = cache.inspect(&first);
        let second = basic_request(
            &selected_ba,
            &sources,
            &plan,
            &root,
            &inventory,
            &recovery,
            &previous,
        );
        let _ = cache.inspect(&second);
        assert_eq!(cache.cached_result_count(), 1);
        let mut third = basic_request(
            &selected_ab,
            &sources,
            &plan,
            &root,
            &inventory,
            &recovery,
            &previous,
        );
        third.input_fingerprint = "scan-2";
        let _ = cache.inspect(&third);
        assert_eq!(cache.cached_result_count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalidation_requires_explicit_refresh() {
        let root = temp_dir("invalidate");
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("a.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let mut cache = BlobMergePreflight::new();
        cache.invalidate();
        assert_eq!(
            cache.inspect(&request).readiness.failure.unwrap().text,
            CACHES_CLEARED
        );
        cache.refresh();
        assert!(cache.inspect(&request).readiness.available);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn path_traversal_in_plan_is_rejected() {
        let root = temp_dir("traversal");
        let selected = vec!["A".into()];
        let sources = vec![source("A", true, false)];
        let plan = loose_plan("../outside.ws");
        let inventory = MergeInventorySnapshot::default();
        let recovery = HashMap::new();
        let previous = HashMap::new();
        let request = basic_request(
            &selected, &sources, &plan, &root, &inventory, &recovery, &previous,
        );
        let result = BlobMergePreflight::new().inspect(&request);
        assert!(!result.readiness.available);
        assert!(result.readiness.failure.unwrap().text.contains("escapes"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symbol_outputs_include_class_methods_fields_defaults_and_enums() {
        let class = ClassDecl {
            name: "Actor".into(),
            fields: vec![FieldDecl {
                names: vec!["Health".into()],
                type_ref: TypeRef::new("Int32"),
                specifiers: FieldSpecifiers::default(),
                annotation: None,
                initializer: None,
                line: 1,
                is_binding: false,
                binding: None,
            }],
            methods: vec![FunctionDecl {
                name: "Run".into(),
                specifiers: FunctionSpecifiers::default(),
                params: Vec::new(),
                return_type: None,
                body: None,
                annotation: None,
                compiled_flags: None,
                line: 1,
                uses_wrapped_method: false,
            }],
            defaults: vec![
                DefaultAssignment {
                    field: "Health".into(),
                    value: Expr {
                        kind: ExprKind::IntLit(10),
                        line: 1,
                    },
                },
                DefaultAssignment {
                    field: "Config".into(),
                    value: Expr {
                        kind: ExprKind::DefaultStruct(vec![DefaultAssignment {
                            field: "Nested".into(),
                            value: Expr {
                                kind: ExprKind::IntLit(2),
                                line: 1,
                            },
                        }]),
                        line: 1,
                    },
                },
            ],
            ..ClassDecl::default()
        };
        let added_function = FunctionDecl {
            name: "Added".into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation: Some(Annotation::new(
                AnnotationKind::AddMethod,
                Some("CActor".into()),
                1,
            )),
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let added_field = FieldDecl {
            names: vec!["Bonus".into()],
            type_ref: TypeRef::new("Int32"),
            specifiers: FieldSpecifiers::default(),
            annotation: Some(Annotation::new(
                AnnotationKind::AddField,
                Some("CActor".into()),
                1,
            )),
            initializer: None,
            line: 1,
            is_binding: false,
            binding: None,
        };
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "actor.ws".into(),
                items: vec![
                    Item::ClassItem(class),
                    Item::FunctionItem(added_function),
                    Item::FieldItem(added_field),
                    Item::EnumItem(EnumDecl {
                        name: "ActorMode".into(),
                        members: vec![("Idle".into(), None)],
                        lines: vec![1],
                    }),
                ],
                compile: true,
                owners: vec!["A".into()],
            }],
            ..MergePlan::default()
        };
        let symbols = symbol_outputs(&plan).unwrap();
        assert!(symbols.contains_key("TYPES\\ACTOR"));
        assert!(symbols.contains_key("FIELDS\\ACTOR\\HEALTH"));
        assert!(symbols.contains_key("DEFAULTS\\ACTOR\\HEALTH"));
        assert!(symbols.contains_key("DEFAULTS\\ACTOR\\CONFIG.NESTED"));
        assert!(symbols.contains_key("FUNCTIONS\\ACTOR\\RUN"));
        assert!(symbols.contains_key("FUNCTIONS\\CACTOR\\ADDED"));
        assert!(symbols.contains_key("FIELDS\\CACTOR\\BONUS"));
        assert!(symbols.contains_key("ENUMS\\ACTORMODE"));
    }

    #[test]
    fn symbol_outputs_escape_components_and_map_state_machine_scope() {
        let class = ClassDecl {
            name: "Idle/State".into(),
            state_machine_of: Some("Actor\\Main".into()),
            fields: vec![FieldDecl {
                names: vec!["Health".into()],
                type_ref: TypeRef::new("Int32"),
                specifiers: FieldSpecifiers::default(),
                annotation: None,
                initializer: None,
                line: 1,
                is_binding: false,
                binding: None,
            }],
            ..ClassDecl::default()
        };
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "state.ws".into(),
                items: vec![Item::ClassItem(class)],
                compile: true,
                owners: Vec::new(),
            }],
            ..MergePlan::default()
        };
        let symbols = symbol_outputs(&plan).unwrap();
        assert!(symbols.contains_key("FIELDS\\ACTOR%5CMAINSTATEIDLE%2FSTATE\\HEALTH"));
        assert!(!symbols.contains_key("TYPES\\IDLE%2FSTATE"));
    }

    #[test]
    fn symbol_outputs_reject_empty_symbol_components() {
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "bad.ws".into(),
                items: vec![Item::EnumItem(EnumDecl {
                    name: "  ".into(),
                    members: Vec::new(),
                    lines: Vec::new(),
                })],
                compile: false,
                owners: Vec::new(),
            }],
            ..MergePlan::default()
        };
        assert!(symbol_outputs(&plan).is_err());
    }
}

/// `BlobMergePreflight.SettingsFingerprint`: the C# JSON projection of the
/// settings ordered by mod name plus the validity flag.
pub fn settings_fingerprint(settings: &[crate::load_order::ModLoadSetting], valid: bool) -> String {
    let mut ordered: Vec<&crate::load_order::ModLoadSetting> = settings.iter().collect();
    ordered.sort_by(|left, right| {
        left.mod_name
            .to_ascii_lowercase()
            .cmp(&right.mod_name.to_ascii_lowercase())
    });
    let entries: Vec<serde_json::Value> = ordered
        .iter()
        .map(|setting| {
            serde_json::json!({
                "ModName": setting.mod_name,
                "Priority": setting.priority,
                "IsEnabled": setting.is_enabled,
                "IsExternal": setting.is_external,
                "StateKnown": setting.state_known,
            })
        })
        .collect();
    format!(
        "{}{}",
        serde_json::to_string(&entries).unwrap_or_default(),
        if valid { "True" } else { "False" }
    )
}

/// `BlobMergeCheckCache.ScopeFingerprint`: hash only the settings this
/// selection uses so unrelated priority edits do not force a recheck.
pub fn scope_fingerprint(
    settings: &[crate::load_order::ModLoadSetting],
    names: &[String],
    valid: bool,
) -> String {
    let selected: std::collections::HashSet<String> =
        names.iter().map(|name| name.to_ascii_lowercase()).collect();
    let used: Vec<crate::load_order::ModLoadSetting> = settings
        .iter()
        .filter(|setting| selected.contains(&setting.mod_name.to_ascii_lowercase()))
        .cloned()
        .collect();
    settings_fingerprint(&used, valid)
}
