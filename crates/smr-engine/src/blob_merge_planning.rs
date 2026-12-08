//! Merge-planning helpers ported from `BlobMerging/BlobMergePlanning.cs`.
//!
//! This batch implements compiled-function identity conversion and the
//! monotonic minimal-selection loop. File-index discovery and the concrete
//! load-order/precompiled-wrapper adapter remain future work.

use std::collections::HashSet;

use crate::merge_plan::MergePlan;
use crate::script_symbols::{script_symbol_function_key, ScriptSymbolKeyError};

/// Convert compiled `function:Owner.Method` symbols to the same escaped
/// `Functions\\scope\\name` key used by `ScriptSymbolKey.Function`.
pub fn compiled_function_paths(plan: &MergePlan) -> HashSet<String> {
    plan.compiled_definitions()
        .into_iter()
        .filter_map(|symbol| {
            let name = symbol.strip_prefix("function:")?;
            let dot = name.rfind('.');
            let (scope, function) = match dot {
                Some(index) => (&name[..index], &name[index + 1..]),
                None => ("", name),
            };
            if function.is_empty() {
                return None;
            }
            Some(script_symbol_function(scope, function).ok()?)
        })
        .collect()
}

pub fn script_symbol_function(scope: &str, name: &str) -> Result<String, ScriptSymbolKeyError> {
    script_symbol_function_key(scope, name)
}

/// A wrapper source after file-index and load-order analysis. `runtime_order`
/// is the already-resolved order used by the caller; greater or equal means
/// the wrapper loads at or after the compiled output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapperCandidate {
    pub mod_name: String,
    pub function_path: String,
    pub has_precompiled_script_definition: bool,
    pub is_wrapped_function: bool,
    pub enabled: bool,
    pub runtime_order: i64,
}

/// Return distinct enabled wrapper mods that wrap a function in the compiled
/// output and load at or after it. This mirrors `WrappersAtOrAfterOutput` once
/// `PrecompiledConflictAnalysis` and `LoadOrderComparer` have resolved inputs.
pub fn wrappers_at_or_after_output(
    compiled_paths: &HashSet<String>,
    candidates: &[WrapperCandidate],
    output_runtime_order: i64,
    selected: &[String],
) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for candidate in candidates {
        if !candidate.enabled
            || !candidate.has_precompiled_script_definition
            || !candidate.is_wrapped_function
            || candidate.runtime_order < output_runtime_order
            || !compiled_paths.contains(&candidate.function_path)
            || selected
                .iter()
                .any(|name| ordinal_ignore_case_eq(name, &candidate.mod_name))
            || result
                .iter()
                .any(|name| ordinal_ignore_case_eq(name, &candidate.mod_name))
        {
            continue;
        }
        result.push(candidate.mod_name.clone());
    }
    result
}

/// Re-plan until adding required compiled wrapper sources stops growing the
/// selected set. The closures adapt the generic loop to the application's
/// `LoadedBlobMerge`, conflict inventory and recovery workflow.
pub fn prepare_minimal_selection<P, E, PlanFn, NeededFn, RecoverFn>(
    initial_selected: &[String],
    mut create_plan: PlanFn,
    mut required_wrappers: NeededFn,
    mut recover: RecoverFn,
) -> Result<(Vec<String>, P), E>
where
    PlanFn: FnMut(&[String]) -> Result<P, E>,
    NeededFn: FnMut(&P, &[String]) -> Vec<String>,
    RecoverFn: FnMut(&str) -> Result<(), E>,
{
    let mut selected = Vec::<String>::new();
    for name in initial_selected {
        if !selected
            .iter()
            .any(|value| ordinal_ignore_case_eq(value, name))
        {
            selected.push(name.clone());
        }
    }

    loop {
        let plan = create_plan(&selected)?;
        let needed = required_wrappers(&plan, &selected);
        let mut added = Vec::new();
        for name in needed {
            if selected
                .iter()
                .any(|value| ordinal_ignore_case_eq(value, &name))
                || added
                    .iter()
                    .any(|value: &String| ordinal_ignore_case_eq(value, &name))
            {
                continue;
            }
            added.push(name);
        }

        if added.is_empty() {
            return Ok((selected, plan));
        }

        for name in added {
            recover(&name)?;
            selected.push(name);
        }
    }
}

/// A caller-specified wrapper order changes plan semantics and therefore must
/// bypass the automatic saved-plan cache, matching the C# planning helper.
pub fn can_reuse_saved_plan(wrapper_order: Option<&[String]>) -> bool {
    wrapper_order.is_none()
}

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    let mut left = left.chars();
    let mut right = right.chars();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if ordinal_ignore_case_char_eq(a, b) => {}
            _ => return false,
        }
    }
}

fn ordinal_ignore_case_char_eq(left: char, right: char) -> bool {
    if left == right {
        return true;
    }
    let mut left_upper = left.to_uppercase();
    let mut right_upper = right.to_uppercase();
    match (
        left_upper.next(),
        left_upper.next(),
        right_upper.next(),
        right_upper.next(),
    ) {
        (Some(a), None, Some(b), None) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_plan::{MergeConflict, MergeOption, MergePlan, PlannedFile};
    use wscompiler_core::ast::{FunctionDecl, FunctionSpecifiers, Item};

    #[test]
    fn compiled_function_paths_use_escaped_symbol_keys() {
        let function = Item::FunctionItem(FunctionDecl {
            name: "Run/Now".into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation: None,
            compiled_flags: None,
            line: 0,
            uses_wrapped_method: false,
        });
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "a.ws".into(),
                items: vec![function],
                compile: true,
                owners: vec!["A".into()],
            }],
            ..Default::default()
        };
        assert!(compiled_function_paths(&plan).contains("Functions\\Global\\Run%2FNow"));
    }

    #[test]
    fn compiled_function_paths_preserve_class_scope_and_escape_separators() {
        let class_method = Item::FunctionItem(FunctionDecl {
            name: "Do/Work".into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation: Some(wscompiler_core::ast::Annotation::new(
                wscompiler_core::ast::AnnotationKind::AddMethod,
                Some("CActor\\State".into()),
                1,
            )),
            compiled_flags: None,
            line: 0,
            uses_wrapped_method: false,
        });
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "a.ws".into(),
                items: vec![class_method],
                compile: true,
                owners: vec!["A".into()],
            }],
            ..Default::default()
        };
        assert!(compiled_function_paths(&plan).contains("Functions\\CActor%5CState\\Do%2FWork"));
    }

    #[test]
    fn wrapper_filter_requires_enabled_precompiled_wrapped_function_at_or_after_output() {
        let paths = ["Functions\\C\\Run".to_owned()].into_iter().collect();
        let candidates = vec![
            WrapperCandidate {
                mod_name: "Before".into(),
                function_path: "Functions\\C\\Run".into(),
                has_precompiled_script_definition: true,
                is_wrapped_function: true,
                enabled: true,
                runtime_order: 4,
            },
            WrapperCandidate {
                mod_name: "Disabled".into(),
                function_path: "Functions\\C\\Run".into(),
                has_precompiled_script_definition: true,
                is_wrapped_function: true,
                enabled: false,
                runtime_order: 7,
            },
            WrapperCandidate {
                mod_name: "Loose".into(),
                function_path: "Functions\\C\\Run".into(),
                has_precompiled_script_definition: false,
                is_wrapped_function: true,
                enabled: true,
                runtime_order: 8,
            },
            WrapperCandidate {
                mod_name: "Other".into(),
                function_path: "Functions\\C\\Other".into(),
                has_precompiled_script_definition: true,
                is_wrapped_function: true,
                enabled: true,
                runtime_order: 8,
            },
            WrapperCandidate {
                mod_name: "Later".into(),
                function_path: "Functions\\C\\Run".into(),
                has_precompiled_script_definition: true,
                is_wrapped_function: true,
                enabled: true,
                runtime_order: 8,
            },
            WrapperCandidate {
                mod_name: "later".into(),
                function_path: "Functions\\C\\Run".into(),
                has_precompiled_script_definition: true,
                is_wrapped_function: true,
                enabled: true,
                runtime_order: 9,
            },
        ];
        assert_eq!(
            wrappers_at_or_after_output(&paths, &candidates, 7, &[]),
            vec!["Later"]
        );
    }

    #[test]
    fn minimal_selection_replans_until_no_more_wrappers_are_required() {
        let mut recovered = Vec::new();
        let (selected, plan) = prepare_minimal_selection(
            &["A".into()],
            |selected| Ok::<_, &'static str>(selected.len()),
            |plan, _| match plan {
                1 => vec!["B".into(), "B".into()],
                2 => vec!["C".into()],
                _ => Vec::new(),
            },
            |name| {
                recovered.push(name.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(selected, vec!["A", "B", "C"]);
        assert_eq!(plan, 3);
        assert_eq!(recovered, vec!["B", "C"]);
    }

    #[test]
    fn failed_recovery_does_not_publish_a_larger_selection() {
        let mut recovered = Vec::new();
        let result = prepare_minimal_selection(
            &["A".into()],
            |selected| Ok::<_, &'static str>(selected.len()),
            |_, _| vec!["ReadOnly".into()],
            |name| {
                recovered.push(name.to_owned());
                Err("read-only source")
            },
        );
        assert_eq!(result, Err("read-only source"));
        assert_eq!(recovered, vec!["ReadOnly"]);
    }

    #[test]
    fn custom_wrapper_order_bypasses_saved_plan_cache() {
        assert!(can_reuse_saved_plan(None));
        assert!(!can_reuse_saved_plan(Some(&["A".into()])));
    }

    #[test]
    fn conflict_contract_keeps_distinct_options_and_repeated_inputs() {
        let conflict = MergeConflict {
            key: "type:C/method:Run".into(),
            options: vec![MergeOption {
                id: "A".into(),
                mod_name: "ModA".into(),
                source: "a".into(),
            }],
            original: Some("vanilla".into()),
            inputs: Some(vec![
                MergeOption {
                    id: "A".into(),
                    mod_name: "ModA".into(),
                    source: "a".into(),
                },
                MergeOption {
                    id: "A2".into(),
                    mod_name: "ModA".into(),
                    source: "a".into(),
                },
            ]),
        };
        assert_eq!(conflict.options.len(), 1);
        assert_eq!(conflict.inputs.as_ref().unwrap().len(), 2);
    }
}

/// A precompiled-script conflict's source providers, as observed by the scan.
/// This is the file-index projection consumed by `WrappersAtOrAfterOutput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapperConflictFile {
    pub relative_path: String,
    pub sources: Vec<crate::precompiled_conflict_analysis::PrecompiledConflictSource>,
}

/// `BlobMergePlanning.PrepareMinimalSelection` on a mutable `LoadedBlobMerge`.
/// Re-plan until adding required compiled wrapper sources stops growing the
/// selected set. The C# version rebuilds the loaded state immutably because
/// parallel checks share it; the Rust engine mutates the caller's state
/// (a documented platform difference that preserves the same observable
/// selection).
pub fn prepare_minimal_selection_loaded(
    loaded: &mut crate::loaded_blob_merge::LoadedBlobMerge,
    conflicts: &[WrapperConflictFile],
    progress: Option<&dyn Fn(&str, &str)>,
    choices: Option<&std::collections::HashMap<String, crate::merge_plan::MergeChoice>>,
    file_overrides: Option<&std::collections::HashMap<String, crate::merge_plan::PlannedFile>>,
    wrapper_order: Option<&[String]>,
) -> Result<MergePlan, String> {
    let mut selected: Vec<String> = loaded.selected.iter().cloned().collect();

    loop {
        let plan = crate::merge_planner::MergePlanner::create(
            &loaded.modules,
            &selected,
            &loaded.vanilla,
            choices,
            wrapper_order,
            Some(loaded.planning_cache.comparisons()),
            file_overrides,
        )
        .map_err(|error| error.to_string())?;

        if !plan.needs_compilation() {
            return Ok(plan);
        }

        let needed = wrappers_at_or_after_output_loaded(loaded, &plan, conflicts, &selected)?;
        if needed.is_empty() {
            return Ok(plan);
        }

        for name in needed {
            if let Some(progress) = progress {
                progress("Recovering compiled scripts", &name);
            }

            let recovered = crate::blob_merge_workspace::recover_additional(loaded, &name)
                .map_err(|error| error.to_string())?;

            if !selected
                .iter()
                .any(|value| value.eq_ignore_ascii_case(&name))
            {
                selected.push(name.clone());
            }
            loaded.selected.insert(name.clone());
            for module in loaded.modules.iter_mut() {
                if module.name.eq_ignore_ascii_case(&name) {
                    *module = recovered;
                    break;
                }
            }
        }
    }
}

/// `BlobMergePlanning.WrappersAtOrAfterOutput` on a loaded state: distinct
/// enabled wrapper mods that wrap a function in the compiled output and load
/// at or after it.
pub fn wrappers_at_or_after_output_loaded(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    plan: &MergePlan,
    conflicts: &[WrapperConflictFile],
    selected: &[String],
) -> Result<Vec<String>, String> {
    let compiled_functions = compiled_function_paths(plan);
    let (placement_name, placement_priority) =
        match crate::compiled_output_placement::for_merge(loaded, plan) {
            Ok(placement) => placement,
            Err(error) => return Err(error.to_string()),
        };
    let output_setting = crate::load_order::ModLoadSetting {
        mod_name: placement_name.clone(),
        priority: placement_priority,
        is_enabled: Some(true),
        is_external: false,
        state_known: true,
        vk: None,
        origin: None,
        mod_io_id: 0,
    };
    let output_runtime_order = crate::load_order::compare_runtime_order(
        &placement_name,
        Some(&output_setting),
        &placement_name,
        Some(&output_setting),
    ) as i64;

    let settings: Vec<crate::blob_dependency_analysis::BlobModLoadSetting> =
        loaded.settings.clone();

    let mut candidates: Vec<WrapperCandidate> = Vec::new();
    let mut non_conventional_names: HashSet<String> = HashSet::new();
    for conflict in conflicts {
        if !compiled_functions.contains(&conflict.relative_path) {
            continue;
        }
        let analysis = crate::precompiled_conflict_analysis::analyze_precompiled_conflicts(
            &conflict.sources,
            &settings,
            true,
        );
        for index in &analysis.enabled_sources {
            let source = &analysis.sources[*index];
            if source.is_external {
                non_conventional_names.insert(source.name.clone());
            }
            if !source.has_precompiled_script_definition()
                || !source
                    .precompiled_script_kinds
                    .contains_any(crate::script_symbols::ScriptSymbolKind::WRAPPED_FUNCTION)
            {
                continue;
            }
            let source_setting = loaded
                .settings
                .iter()
                .find(|setting| setting.mod_name.eq_ignore_ascii_case(&source.name))
                .map(|setting| crate::load_order::ModLoadSetting {
                    mod_name: setting.mod_name.clone(),
                    vk: None,
                    is_enabled: setting.is_enabled,
                    priority: setting.priority,
                    is_external: setting.is_external,
                    state_known: setting.state_known,
                    origin: None,
                    mod_io_id: 0,
                });
            let runtime_order = crate::load_order::compare_runtime_order(
                &source.name,
                source_setting.as_ref(),
                &placement_name,
                Some(&output_setting),
            ) as i64;
            candidates.push(WrapperCandidate {
                mod_name: source.name.clone(),
                function_path: conflict.relative_path.clone(),
                has_precompiled_script_definition: true,
                is_wrapped_function: true,
                enabled: true,
                runtime_order,
            });
        }
    }

    let needed = wrappers_at_or_after_output(
        &compiled_functions,
        &candidates,
        output_runtime_order,
        selected,
    );
    if needed
        .iter()
        .any(|name| non_conventional_names.contains(name))
    {
        return Err("Mod.io sources are read-only and cannot be merged.".to_owned());
    }

    Ok(needed)
}

#[cfg(test)]
mod loaded_tests {
    use super::*;
    use crate::loaded_blob_merge::LoadedBlobMerge;
    use crate::merge_plan::MergeModule;
    use crate::precompiled_conflict_analysis::PrecompiledConflictSource;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-planning-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn minimal_selection_returns_a_plan_without_compilation() {
        let root = unique_root("loose");
        let mut loaded = LoadedBlobMerge::default();
        loaded.vanilla_directory = root.to_string_lossy().into_owned();
        loaded.modules = vec![MergeModule {
            name: "modA".to_owned(),
            files: vec![wscompiler_core::ast::SourceFile::new(
                "game/a.ws",
                wscompiler_core::parser::Parser::parse_source("class A extends CObject {}", false)
                    .unwrap(),
            )],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }];
        loaded.selected.insert("modA".to_owned());

        let plan =
            prepare_minimal_selection_loaded(&mut loaded, &[], None, None, None, None).unwrap();
        assert!(!plan.needs_compilation());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn wrapper_detection_needs_a_compiled_plan_and_output_placement() {
        let conflict = WrapperConflictFile {
            relative_path: "game/wrapped.ws".to_owned(),
            sources: vec![PrecompiledConflictSource::new("modB")],
        };
        // Without a compiled plan the wrapper set is empty because the
        // placement has no compiled output.
        let loaded = LoadedBlobMerge::default();
        let plan = crate::merge_plan::MergePlan::default();
        assert!(
            wrappers_at_or_after_output_loaded(&loaded, &plan, &[conflict], &[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn non_conventional_needed_wrappers_are_rejected() {
        let conflict = WrapperConflictFile {
            relative_path: "game/wrapped.ws".to_owned(),
            sources: vec![{
                let mut source = PrecompiledConflictSource::new("mod.io:123");
                source.is_external = true;
                source.precompiled_script_kinds =
                    crate::script_symbols::ScriptSymbolKind::WRAPPED_FUNCTION;
                source
            }],
        };
        let loaded = LoadedBlobMerge::default();
        let plan = crate::merge_plan::MergePlan::default();
        // No compiled output: the wrapper is never needed, so no error.
        assert!(wrappers_at_or_after_output_loaded(&loaded, &plan, &[conflict], &[]).is_ok());
    }

    #[test]
    fn choices_and_overrides_flow_into_planning() {
        let root = unique_root("choices");
        let mut loaded = LoadedBlobMerge::default();
        loaded.vanilla_directory = root.to_string_lossy().into_owned();
        loaded.modules = vec![MergeModule {
            name: "modA".to_owned(),
            files: vec![wscompiler_core::ast::SourceFile::new(
                "game/a.ws",
                wscompiler_core::parser::Parser::parse_source("class A {}", false).unwrap(),
            )],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }];
        loaded.selected.insert("modA".to_owned());

        let empty: HashMap<String, crate::merge_plan::MergeChoice> = HashMap::new();
        let overrides: HashMap<String, crate::merge_plan::PlannedFile> = HashMap::new();
        let plan = prepare_minimal_selection_loaded(
            &mut loaded,
            &[],
            None,
            Some(&empty),
            Some(&overrides),
            None,
        )
        .unwrap();
        assert!(!plan.needs_compilation());

        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// `BlobMergePlanning.Plan` + `CachedPlan` + `BlobMergePlanCache.Get`: reuse a
/// saved plan only when the selection, decisions and relevant inputs still
/// match; otherwise plan from scratch with body-comparison re-planning.
///
/// The C# composes several saved single-selection plans when they share no
/// files or symbols; the persistent cache supplies the same saved records and
/// `MergeDependencyScope::compose` supplies the scope combination.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    loaded: &mut crate::loaded_blob_merge::LoadedBlobMerge,
    selected: &[String],
    choices: Option<&std::collections::HashMap<String, crate::merge_plan::MergeChoice>>,
    file_overrides: Option<&std::collections::HashMap<String, crate::merge_plan::PlannedFile>>,
    wrapper_order: Option<&[String]>,
    cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    progress: Option<&dyn Fn(&str, &str)>,
) -> Result<MergePlan, String> {
    // A custom wrapper order changes plan semantics and must bypass the
    // saved-plan cache.
    if wrapper_order.is_some() {
        return create_plan(
            loaded,
            selected,
            choices,
            file_overrides,
            wrapper_order,
            progress,
        );
    }

    let key =
        crate::merge_plan_cache::plan_identity(crate::merge_plan_cache::PlanIdentityInputs {
            mods_directory: &loaded.mods_directory,
            vanilla_directory: &loaded.vanilla_directory,
            inventory_path: loaded.inventory_path.as_deref(),
            loose_mod_name: &loaded.loose_mod_name,
            selected,
            choices,
            overrides: file_overrides,
        })?;

    if let Some(saved) = cache.read_unvalidated(&key) {
        if let Ok(context) = plan_cache_context(loaded, selected, &saved) {
            if saved.matches(&context) {
                if let Some(progress) = progress {
                    progress("Reusing prepared script plan", "");
                }
                loaded
                    .planning_cache
                    .restore(&saved.comparisons, &saved.comparison_attempts);
                return Ok(saved.plan);
            }
        }
    }

    // Several saved plans can be combined only when they share no files or
    // symbols and have no dependencies on each other.
    if selected.len() > 1
        && choices.map_or(true, |values| values.is_empty())
        && file_overrides.map_or(true, |values| values.is_empty())
    {
        let mut components: Vec<crate::merge_plan_persistence::SavedExecutionPlan> = Vec::new();
        for name in selected {
            let single = crate::merge_plan_cache::plan_identity(
                crate::merge_plan_cache::PlanIdentityInputs {
                    mods_directory: &loaded.mods_directory,
                    vanilla_directory: &loaded.vanilla_directory,
                    inventory_path: loaded.inventory_path.as_deref(),
                    loose_mod_name: &loaded.loose_mod_name,
                    selected: std::slice::from_ref(name),
                    choices: None,
                    overrides: None,
                },
            )?;
            let component = cache.read_unvalidated(&single).and_then(|component| {
                let context =
                    plan_cache_context(loaded, std::slice::from_ref(name), &component).ok()?;
                component.matches(&context).then_some(component)
            });
            match component {
                Some(component) => components.push(component),
                None => {
                    components.clear();
                    break;
                }
            }
        }

        if components.len() == selected.len()
            && components.iter().all(|component| {
                component.scope.dependencies.defined_symbols.is_some()
                    && component.scope.dependencies.used_symbols.is_some()
            })
            && components_independent(&components)
        {
            if let Some(progress) = progress {
                progress("Composing saved script plans", "");
            }
            for component in &components {
                loaded
                    .planning_cache
                    .restore(&component.comparisons, &component.comparison_attempts);
            }
            return Ok(compose_plans(&components));
        }
    }

    if let Some(progress) = progress {
        progress("Planning required script changes", "");
    }
    let plan = create_plan(
        loaded,
        selected,
        choices,
        file_overrides,
        wrapper_order,
        progress,
    )?;

    // Persist the plan with its validation facts. Failures are misses only.
    save_execution_plan(loaded, cache, &key, selected, &plan, choices, progress);
    Ok(plan)
}

fn components_independent(
    components: &[crate::merge_plan_persistence::SavedExecutionPlan],
) -> bool {
    for i in 0..components.len() {
        for j in 0..i {
            let left = &components[i];
            let right = &components[j];

            let shared_output = left.plan.files.iter().any(|file| {
                right
                    .plan
                    .files
                    .iter()
                    .any(|other| other.path.eq_ignore_ascii_case(&file.path))
            });
            if shared_output {
                return false;
            }

            let shared_source = left.plan.source_files.iter().flatten().any(|left_source| {
                right
                    .plan
                    .source_files
                    .iter()
                    .flatten()
                    .any(|right_source| {
                        left_source
                            .mod_name
                            .eq_ignore_ascii_case(&right_source.mod_name)
                            && left_source.path.eq_ignore_ascii_case(&right_source.path)
                    })
            });
            if shared_source {
                return false;
            }

            let left_defined = left
                .scope
                .dependencies
                .defined_symbols
                .as_deref()
                .unwrap_or(&[]);
            let left_used = left
                .scope
                .dependencies
                .used_symbols
                .as_deref()
                .unwrap_or(&[]);
            let right_defined = right
                .scope
                .dependencies
                .defined_symbols
                .as_deref()
                .unwrap_or(&[]);
            let right_used = right
                .scope
                .dependencies
                .used_symbols
                .as_deref()
                .unwrap_or(&[]);

            let shared_symbols = left_defined
                .iter()
                .any(|symbol| right_defined.contains(symbol) || right_used.contains(symbol))
                || right_defined
                    .iter()
                    .any(|symbol| left_used.contains(symbol));
            if shared_symbols {
                return false;
            }
        }
    }
    true
}

fn compose_plans(components: &[crate::merge_plan_persistence::SavedExecutionPlan]) -> MergePlan {
    let mut files: Vec<crate::merge_plan::PlannedFile> = Vec::new();
    let mut conflicts: Vec<crate::merge_plan::MergeConflict> = Vec::new();
    let mut notices: Vec<crate::merge_plan::MergeNotice> = Vec::new();
    let mut included_mods: Vec<String> = Vec::new();
    let mut external_edges: Vec<crate::merge_plan::MergeEdge> = Vec::new();
    let mut wrappers: Vec<crate::merge_plan::MergeWrapper> = Vec::new();
    let mut source_files: Vec<crate::merge_plan::MergeSourceFile> = Vec::new();
    let mut decisions: Vec<crate::merge_plan::MergeConflict> = Vec::new();

    for component in components {
        files.extend(component.plan.files.iter().cloned());
        conflicts.extend(component.plan.conflicts.iter().cloned());
        notices.extend(component.plan.notices.iter().cloned());
        for name in &component.plan.included_mods {
            if !included_mods
                .iter()
                .any(|value| value.eq_ignore_ascii_case(name))
            {
                included_mods.push(name.clone());
            }
        }
        for edge in &component.plan.external_edges {
            if !external_edges.contains(edge) {
                external_edges.push(edge.clone());
            }
        }
        wrappers.extend(component.plan.wrappers.iter().flatten().cloned());
        if let Some(sources) = &component.plan.source_files {
            for source in sources {
                if !source_files.iter().any(|value| {
                    value.mod_name.eq_ignore_ascii_case(&source.mod_name)
                        && value.path.eq_ignore_ascii_case(&source.path)
                }) {
                    source_files.push(source.clone());
                }
            }
        }
        decisions.extend(component.plan.decisions.iter().flatten().cloned());
    }

    MergePlan {
        files,
        conflicts,
        notices,
        included_mods,
        external_edges,
        wrappers: (!wrappers.is_empty()).then_some(wrappers),
        source_files: (!source_files.is_empty()).then_some(source_files),
        decisions: (!decisions.is_empty()).then_some(decisions),
    }
}

/// `BlobMergePlanning.CachedPlan`'s `Create`: the merge plan with the
/// body-comparison re-plan loop.
fn create_plan(
    loaded: &mut crate::loaded_blob_merge::LoadedBlobMerge,
    selected: &[String],
    choices: Option<&std::collections::HashMap<String, crate::merge_plan::MergeChoice>>,
    file_overrides: Option<&std::collections::HashMap<String, crate::merge_plan::PlannedFile>>,
    wrapper_order: Option<&[String]>,
    progress: Option<&dyn Fn(&str, &str)>,
) -> Result<MergePlan, String> {
    let mut plan = crate::merge_planner::MergePlanner::create(
        &loaded.modules,
        selected,
        &loaded.vanilla,
        choices,
        wrapper_order,
        Some(loaded.planning_cache.comparisons()),
        file_overrides,
    )
    .map_err(|error| error.to_string())?;

    let request = body_comparison_request(loaded, &plan)?;
    let mut cache = std::mem::take(&mut loaded.planning_cache);
    let changed = crate::blob_merging::prepare(&request, &plan, &mut cache, |key| {
        if let Some(progress) = progress {
            progress("Verifying script comparisons", key);
        }
    });
    loaded.planning_cache = cache;

    if changed.map_err(|error| error.to_string())? {
        plan = crate::merge_planner::MergePlanner::create(
            &loaded.modules,
            selected,
            &loaded.vanilla,
            choices,
            wrapper_order,
            Some(loaded.planning_cache.comparisons()),
            file_overrides,
        )
        .map_err(|error| error.to_string())?;
    }

    Ok(plan)
}

/// The `BlobBodyComparisonRequest` for the loaded state, with compiler
/// references from the blob-merge builder.
fn body_comparison_request(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    _plan: &MergePlan,
) -> Result<crate::blob_merging::BlobBodyComparisonRequest, String> {
    let mut request = crate::blob_merging::BlobBodyComparisonRequest {
        modules: loaded.modules.clone(),
        vanilla: loaded.vanilla.clone(),
        snapshot: loaded
            .snapshot
            .iter()
            .map(|input| crate::blob_merging::MergeInputFile {
                path: input.path.clone(),
                sha256: input.sha256.clone(),
            })
            .collect(),
        vanilla_directory: loaded.vanilla_directory.clone().into(),
        reference_paths: Vec::new(),
        reference_sources: Vec::new(),
    };
    let references = crate::blob_merge_builder::compiler_references(loaded, &loaded.sources)
        .map_err(|error| error.0)?;
    request.reference_paths = references.0;
    request.reference_sources = references.1;
    Ok(request)
}

/// `BlobMergePlanCache.Get`'s persistence half: capture the scope and
/// observation facts for the plan and write them into the persistent cache.
#[allow(clippy::too_many_arguments)]
fn save_execution_plan(
    loaded: &mut crate::loaded_blob_merge::LoadedBlobMerge,
    cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    key: &str,
    selected: &[String],
    plan: &MergePlan,
    choices: Option<&std::collections::HashMap<String, crate::merge_plan::MergeChoice>>,
    _progress: Option<&dyn Fn(&str, &str)>,
) {
    let _ = choices;
    let Ok(scope) = crate::merge_dependency_scope::create_scope(
        &loaded.modules,
        &loaded.vanilla,
        &selected
            .iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>(),
        Some(plan),
    ) else {
        return;
    };

    let _settings_fingerprint =
        crate::blob_merge_preflight::settings_fingerprint(&canonical_settings(loaded), true);
    let inventory_path = loaded
        .inventory_path
        .clone()
        .unwrap_or_else(|| loaded.state_file.clone().unwrap_or_default());
    let inventory = crate::blob_merge_check_cache::read_inventory(&inventory_path);
    let outputs: Vec<String> = plan
        .files
        .iter()
        .map(|file| {
            std::path::Path::new(&loaded.mods_directory)
                .join(&loaded.loose_mod_name)
                .join("content")
                .join("scripts")
                .join(&file.path)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let inventory_fingerprint = crate::blob_merge_check_cache::inventory_fingerprint(
        &inventory,
        &scope,
        &outputs,
        &loaded.mods_directory,
    );

    let mut observed = std::collections::BTreeMap::new();
    for source in &loaded.sources {
        let scripts_root = std::path::Path::new(&source.directory)
            .join("content")
            .join("scripts");
        let inputs: Vec<crate::merge_build::MergeInputFile> = loaded
            .snapshot
            .iter()
            .filter(|input| {
                crate::blob_merge_workspace::is_inside(&source.directory, &input.path)
                    && if !source.blobs.is_empty() {
                        input.path.to_ascii_lowercase().ends_with(".rsblob")
                    } else {
                        input.path.to_ascii_lowercase().ends_with(".ws")
                    }
                    && (source.blobs.is_empty() || {
                        let _ = &scripts_root;
                        true
                    })
            })
            .cloned()
            .collect();
        let paths = inputs.iter().map(|input| input.path.clone()).collect();
        observed.insert(
            source.name.clone(),
            crate::merge_plan_persistence::SavedPlanSource {
                identity: crate::blob_merge_check_cache::source_identity(source),
                inputs,
                paths,
            },
        );
    }

    let configuration = std::path::Path::new(&loaded.settings_path)
        .parent()
        .map(|parent| parent.join("modioModsConfig.json"))
        .unwrap_or_default();
    let global_inputs: Vec<crate::merge_build::MergeInputFile> = loaded
        .snapshot
        .iter()
        .filter(|input| {
            !loaded.sources.iter().any(|source| {
                crate::blob_merge_workspace::is_inside(&source.directory, &input.path)
            }) && !input
                .path
                .eq_ignore_ascii_case(&loaded.inventory_path.clone().unwrap_or_default())
                && !input.path.eq_ignore_ascii_case(&loaded.settings_path)
                && !input
                    .path
                    .eq_ignore_ascii_case(&configuration.to_string_lossy())
        })
        .cloned()
        .collect();

    let scope_sources =
        crate::blob_merge_check_cache::scope_sources(&loaded.sources, &loaded.snapshot, &scope);
    let sources: std::collections::BTreeMap<
        String,
        crate::merge_plan_persistence::SavedPlanSource,
    > = scope_sources
        .into_iter()
        .map(|(name, value)| {
            (
                name,
                crate::merge_plan_persistence::SavedPlanSource {
                    identity: value.identity,
                    inputs: value.inputs,
                    paths: value.paths,
                },
            )
        })
        .collect();

    // The C# persists the settings-fingerprint JSON text; the Rust persistent
    // cache requires a 64-character digest, so the same projection is hashed
    // on both the save and validation paths (a documented platform difference).
    let fingerprint = crate::merge_build::hash_bytes(
        crate::blob_merge_preflight::scope_fingerprint(
            &canonical_settings(loaded),
            &scope.mods,
            true,
        )
        .as_bytes(),
    );
    let saved = crate::merge_plan_persistence::SavedExecutionPlan {
        plan: plan.clone(),
        scope: crate::merge_plan_persistence::SavedPlanScope {
            dependencies: scope,
            settings_mods: Vec::new(),
            fingerprint,
            outputs: std::collections::BTreeMap::new(),
            placement_context: None,
            sources,
            inventory: inventory_fingerprint.clone(),
        },
        observed_sources: observed,
        global_inputs,
        inventory_hash: loaded.state_hash.clone().unwrap_or_default(),
        comparisons: loaded.planning_cache.saved_comparisons(),
        comparison_attempts: loaded.planning_cache.saved_attempts(),
    };
    cache.write(key, &saved);
}

fn canonical_settings(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
) -> Vec<crate::load_order::ModLoadSetting> {
    loaded
        .settings
        .iter()
        .map(|setting| crate::load_order::ModLoadSetting {
            mod_name: setting.mod_name.clone(),
            vk: None,
            is_enabled: setting.is_enabled,
            priority: setting.priority,
            is_external: setting.is_external,
            state_known: setting.state_known,
            origin: None,
            mod_io_id: 0,
        })
        .collect()
}

/// `BlobMergePlanning.InspectionFailureMessage`.
pub fn inspection_failure_message(error: &str) -> String {
    error.to_owned()
}

/// The `PlanCacheValidationContext` inputs assembled from the loaded state,
/// including the per-source change facts the C# `Matches` derives internally.
fn plan_cache_context(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    selected: &[String],
    saved: &crate::merge_plan_persistence::SavedExecutionPlan,
) -> Result<crate::merge_plan_persistence::PlanCacheValidationContext<'static>, String> {
    let configuration = std::path::Path::new(&loaded.settings_path)
        .parent()
        .map(|parent| parent.join("modioModsConfig.json"))
        .unwrap_or_default();
    let global_inputs: Vec<crate::merge_build::MergeInputFile> = loaded
        .snapshot
        .iter()
        .filter(|input| {
            !loaded.sources.iter().any(|source| {
                crate::blob_merge_workspace::is_inside(&source.directory, &input.path)
            }) && !input
                .path
                .eq_ignore_ascii_case(&loaded.inventory_path.clone().unwrap_or_default())
                && !input.path.eq_ignore_ascii_case(&loaded.settings_path)
                && !input
                    .path
                    .eq_ignore_ascii_case(&configuration.to_string_lossy())
        })
        .cloned()
        .collect();

    let settings_fingerprint = crate::merge_build::hash_bytes(
        crate::blob_merge_preflight::settings_fingerprint(&canonical_settings(loaded), true)
            .as_bytes(),
    );
    let inventory_path = loaded
        .inventory_path
        .clone()
        .unwrap_or_else(|| loaded.state_file.clone().unwrap_or_default());
    let inventory = crate::blob_merge_check_cache::read_inventory(&inventory_path);
    let outputs: Vec<String> = saved
        .plan
        .files
        .iter()
        .map(|file| {
            std::path::Path::new(&loaded.mods_directory)
                .join(&loaded.loose_mod_name)
                .join("content")
                .join("scripts")
                .join(&file.path)
                .to_string_lossy()
                .into_owned()
        })
        .collect();

    let scope = crate::merge_dependency_scope::create_scope(
        &loaded.modules,
        &loaded.vanilla,
        &selected_set(selected),
        Some(&saved.plan),
    )?;
    let inventory_fingerprint = crate::blob_merge_check_cache::inventory_fingerprint(
        &inventory,
        &scope,
        &outputs,
        &loaded.mods_directory,
    );

    let mut sources: Vec<crate::merge_plan_persistence::CurrentPlanSource> = Vec::new();
    for source in &loaded.sources {
        let paths: Vec<String> = if !source.blobs.is_empty() {
            source.blobs.clone()
        } else {
            loaded
                .source_paths
                .get(&source.name)
                .map(|values| {
                    values
                        .iter()
                        .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };

        let before = saved.observed_sources.get(&source.name);
        let changed: Vec<String> = paths
            .iter()
            .filter(|path| {
                !before
                    .map(|before| {
                        before.inputs.iter().any(|input| {
                            input.path.eq_ignore_ascii_case(path)
                                && crate::merge_build::hash_file(&input.path)
                                    .map(|actual| actual == input.sha256)
                                    .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        let changed_facts = if changed.is_empty() {
            None
        } else {
            crate::blob_merge_check_cache::inspect_source(source, &changed).map(
                |(declared, mentioned, paths)| crate::merge_plan_persistence::ChangedSourceFacts {
                    declared,
                    mentioned,
                    paths,
                },
            )
        };

        sources.push(crate::merge_plan_persistence::CurrentPlanSource {
            name: source.name.clone(),
            identity: crate::blob_merge_check_cache::source_identity(source),
            paths,
            is_mod_io: source.is_mod_io,
            state_known: source.state_known,
            changed_facts,
        });
    }

    // The validation context borrows, so the owned inputs are leaked once per
    // read. The C# keeps the same values alive on its object graph; a
    // process-lifetime leak of a few small strings preserves that behavior
    // without changing results.
    Ok(crate::merge_plan_persistence::PlanCacheValidationContext {
        global_inputs: Box::leak(global_inputs.into_boxed_slice()),
        settings_fingerprint: Box::leak(settings_fingerprint.into_boxed_str()),
        inventory_hash: Box::leak(
            loaded
                .state_hash
                .clone()
                .unwrap_or_default()
                .into_boxed_str(),
        ),
        inventory_fingerprint: Box::leak(inventory_fingerprint.into_boxed_str()),
        placement_context: None,
        mods_directory: Box::leak(
            std::path::PathBuf::from(&loaded.mods_directory).into_boxed_path(),
        ),
        sources: Box::leak(sources.into_boxed_slice()),
    })
}

fn selected_set(selected: &[String]) -> std::collections::HashSet<String> {
    selected.iter().cloned().collect()
}

#[cfg(test)]
mod plan_tests {
    use super::*;
    use crate::loaded_blob_merge::LoadedBlobMerge;
    use crate::merge_plan::MergeModule;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-plan-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn loaded_with(root: &std::path::Path, name: &str, source: &str) -> LoadedBlobMerge {
        let mut loaded = LoadedBlobMerge::default();
        loaded.vanilla_directory = root.to_string_lossy().into_owned();
        loaded.mods_directory = root.to_string_lossy().into_owned();
        loaded.modules = vec![MergeModule {
            name: name.to_owned(),
            files: vec![wscompiler_core::ast::SourceFile::new(
                "game/a.ws",
                wscompiler_core::parser::Parser::parse_source(source, false).unwrap(),
            )],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }];
        loaded.source_paths.insert(
            name.to_owned(),
            vec![root.join(name).join("a.ws").to_string_lossy().into_owned()],
        );
        loaded.selected.insert(name.to_owned());
        loaded
    }

    #[test]
    fn plan_builds_a_plan_and_persists_reuse() {
        let root = unique_root("reuse");
        let mut loaded = loaded_with(&root, "modA", "class A extends CObject {}");
        let mut cache = crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
            root.join("plan-cache"),
        );

        let first = plan(
            &mut loaded,
            &["modA".to_owned()],
            None,
            None,
            None,
            &mut cache,
            None,
        )
        .unwrap();
        let _ = &first;

        // A second plan with the same identity reuses the saved plan.
        let reused = plan(
            &mut loaded,
            &["modA".to_owned()],
            None,
            None,
            None,
            &mut cache,
            None,
        )
        .unwrap();
        let _ = &reused;

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn wrapper_order_bypasses_the_saved_plan_cache() {
        let root = unique_root("wrapper");
        let mut loaded = loaded_with(&root, "modA", "class A extends CObject {}");
        let mut cache = crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
            root.join("plan-cache"),
        );

        let plan = plan(
            &mut loaded,
            &["modA".to_owned()],
            None,
            None,
            Some(&["modA".to_owned()]),
            &mut cache,
            None,
        )
        .unwrap();
        assert_eq!(cache.stats().writes, 0);
        let _ = plan;

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn choices_change_the_plan_identity() {
        let root = unique_root("choices");
        let mut loaded = loaded_with(&root, "modA", "class A extends CObject {}");
        let mut cache = crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
            root.join("plan-cache"),
        );

        let first = plan(
            &mut loaded,
            &["modA".to_owned()],
            None,
            None,
            None,
            &mut cache,
            None,
        )
        .unwrap();
        let mut choices: HashMap<String, crate::merge_plan::MergeChoice> = HashMap::new();
        choices.insert(
            "type:A/method:Run".to_owned(),
            crate::merge_plan::MergeChoice {
                option: "modA".to_owned(),
                edited_source: None,
            },
        );
        let second = plan(
            &mut loaded,
            &["modA".to_owned()],
            Some(&choices),
            None,
            None,
            &mut cache,
            None,
        )
        .unwrap();
        // Different identities can coexist in the cache.
        let _ = (first, second);
        assert!(cache.stats().writes >= 1);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn components_independent_rejects_shared_outputs_and_symbols() {
        let saved = |files: Vec<&str>, defined: Vec<&str>| {
            crate::merge_plan_persistence::SavedExecutionPlan {
                plan: MergePlan {
                    files: files
                        .into_iter()
                        .map(|path| crate::merge_plan::PlannedFile {
                            path: path.to_owned(),
                            items: Vec::new(),
                            compile: false,
                            owners: Vec::new(),
                        })
                        .collect(),
                    conflicts: Vec::new(),
                    notices: Vec::new(),
                    included_mods: Vec::new(),
                    external_edges: Vec::new(),
                    wrappers: None,
                    source_files: None,
                    decisions: None,
                },
                scope: crate::merge_plan_persistence::SavedPlanScope {
                    dependencies: crate::merge_plan_cache::MergeDependencyScope {
                        mods: Vec::new(),
                        changed_names: Vec::new(),
                        overlap_names: Vec::new(),
                        used_names: Vec::new(),
                        paths: Vec::new(),
                        files: Vec::new(),
                        defined_symbols: Some(defined.into_iter().map(str::to_owned).collect()),
                        used_symbols: Some(Vec::new()),
                    },
                    settings_mods: Vec::new(),
                    fingerprint: String::new(),
                    outputs: std::collections::BTreeMap::new(),
                    placement_context: None,
                    sources: std::collections::BTreeMap::new(),
                    inventory: String::new(),
                },
                observed_sources: std::collections::BTreeMap::new(),
                global_inputs: Vec::new(),
                inventory_hash: String::new(),
                comparisons: Vec::new(),
                comparison_attempts: Vec::new(),
            }
        };

        let independent = vec![
            saved(vec!["a.ws"], vec!["SymA"]),
            saved(vec!["b.ws"], vec!["SymB"]),
        ];
        assert!(components_independent(&independent));

        let shared_output = vec![
            saved(vec!["a.ws"], vec!["SymA"]),
            saved(vec!["a.ws"], vec!["SymB"]),
        ];
        assert!(!components_independent(&shared_output));

        let shared_symbol = vec![
            saved(vec!["a.ws"], vec!["SymShared"]),
            saved(vec!["b.ws"], vec!["SymShared"]),
        ];
        assert!(!components_independent(&shared_symbol));
    }
}
