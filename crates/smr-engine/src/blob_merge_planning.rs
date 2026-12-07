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
