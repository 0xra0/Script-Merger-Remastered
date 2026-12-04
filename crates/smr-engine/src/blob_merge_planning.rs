//! Merge-planning helpers ported from `BlobMerging/BlobMergePlanning.cs`.
//!
//! This batch implements compiled-function identity conversion and the
//! monotonic minimal-selection loop. File-index discovery and the concrete
//! load-order/precompiled-wrapper adapter remain future work.

use std::collections::HashSet;

use crate::merge_plan::MergePlan;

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
            Some(script_symbol_function(scope, function))
        })
        .collect()
}

pub fn script_symbol_function(scope: &str, name: &str) -> String {
    let scope = if scope.trim().is_empty() {
        "Global"
    } else {
        scope
    };
    format!(
        "Functions\\{}\\{}",
        escape_component(scope),
        escape_component(name)
    )
}

fn escape_component(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\\', "%5C")
        .replace('/', "%2F")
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
