//! Dependency-scope graph construction ported from
//! `WitcherScriptMerger.Engine/Merging/MergeDependencyScope.cs`.
//!
//! Loose modules are represented per source file; compiled blob modules are
//! indivisible nodes. Ordered vectors retain first-seen source order while
//! hash sets provide ordinal membership checks.

use std::collections::HashSet;

use wscompiler_core::ast::SourceFile;

use crate::declaration_catalog::{declares, defines, DeclarationCatalog};
use crate::merge_plan::{MergeModule, MergePlan, MergeSourceFile};
use crate::merge_plan_cache::MergeDependencyScope;

#[derive(Debug)]
struct ScopeNode {
    module: MergeModule,
    changes: Vec<String>,
    uses: Vec<String>,
    provides: HashSet<String>,
    paths: Vec<String>,
    path_keys: HashSet<String>,
}

/// Free-function entry point matching the C# `MergeDependencyScope.Create`.
pub fn create_scope(
    modules: &[MergeModule],
    vanilla: &[SourceFile],
    selected: &HashSet<String>,
    plan: Option<&MergePlan>,
) -> Result<crate::merge_plan_cache::MergeDependencyScope, String> {
    MergeDependencyScope::create(modules, vanilla, selected, plan)
}

impl MergeDependencyScope {
    /// Build the invalidation/dependency scope for a selected merge.
    ///
    /// `selected` is compared with .NET-style ordinal-ignore-case semantics,
    /// regardless of the comparer used by the caller's Rust set.
    pub fn create(
        modules: &[MergeModule],
        vanilla: &[SourceFile],
        selected: &HashSet<String>,
        plan: Option<&MergePlan>,
    ) -> Result<Self, String> {
        let catalog = DeclarationCatalog::new(vanilla, modules)?;

        let mut original = HashSet::new();
        for item in vanilla.iter().flat_map(|file| file.items.iter()) {
            original.extend(declares(item));
        }

        let mut split_modules = Vec::new();
        for module in modules {
            if module.is_blob || module.files.is_empty() {
                split_modules.push(module.clone());
            } else {
                for file in &module.files {
                    let mut split = module.clone();
                    split.files = vec![file.clone()];
                    split_modules.push(split);
                }
            }
        }

        let mut nodes = Vec::with_capacity(split_modules.len());
        for module in split_modules {
            let items: Vec<_> = module
                .files
                .iter()
                .flat_map(|file| file.items.iter())
                .collect();

            let mut changes = Vec::new();
            let mut change_set = HashSet::new();
            for item in &items {
                for symbol in defines(item) {
                    if change_set.insert(symbol.clone()) {
                        changes.push(symbol);
                    }
                }
            }

            let mut uses = Vec::new();
            let mut use_set = HashSet::new();
            for item in &items {
                for symbol in catalog.phase_dependencies(item)? {
                    if use_set.insert(symbol.clone()) {
                        uses.push(symbol);
                    }
                }
            }
            if let Some(linked) = &module.linked_symbols {
                for symbol in linked {
                    if use_set.insert(symbol.clone()) {
                        uses.push(symbol.clone());
                    }
                }
            }

            let method_symbols: Vec<String> = uses
                .iter()
                .filter(|symbol| symbol.starts_with("method:"))
                .cloned()
                .collect();
            let owner_symbols: Vec<String> = module
                .linked_symbols
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|symbol| symbol.starts_with("owner:"))
                .cloned()
                .collect();
            for method in method_symbols {
                for owner in &owner_symbols {
                    let resolved = catalog.resolve_method(&owner[6..], &method[7..]);
                    if use_set.insert(resolved.clone()) {
                        uses.push(resolved);
                    }
                }
            }

            let raw_paths: Vec<String> = if module.is_blob {
                vanilla
                    .iter()
                    .filter(|file| {
                        file.items
                            .iter()
                            .flat_map(declares)
                            .any(|symbol| change_set.contains(&symbol))
                    })
                    .map(|file| file.path.clone())
                    .collect()
            } else {
                module
                    .files
                    .iter()
                    .map(|file| file.path.clone())
                    .chain(module.unparsed_paths.clone().unwrap_or_default())
                    .collect()
            };
            let mut paths = Vec::new();
            let mut path_keys = HashSet::new();
            for path in raw_paths.into_iter().map(|path| normalize_path(&path)) {
                if path_keys.insert(ordinal_ignore_case_key(&path)) {
                    paths.push(path);
                }
            }

            nodes.push(ScopeNode {
                module,
                changes,
                uses,
                provides: change_set,
                paths,
                path_keys,
            });
        }

        let mut affected = vec![false; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            let selected_module = selected
                .iter()
                .any(|name| ordinal_ignore_case_eq(name, &node.module.name));
            let planned_source = plan
                .and_then(|value| value.source_files.as_deref())
                .is_some_and(|source_files| {
                    source_files.iter().any(|source| {
                        ordinal_ignore_case_eq(&source.mod_name, &node.module.name)
                            && node.module.files.iter().any(|file| {
                                ordinal_ignore_case_eq(
                                    &normalize_path(&file.path),
                                    &normalize_path(&source.path),
                                )
                            })
                    })
                });
            affected[index] = selected_module || planned_source;
        }

        if let Some(plan) = plan {
            if plan.source_files.is_none() {
                for (index, node) in nodes.iter().enumerate() {
                    if plan
                        .included_mods
                        .iter()
                        .any(|name| ordinal_ignore_case_eq(name, &node.module.name))
                    {
                        affected[index] = true;
                    }
                }
            }
        } else {
            let mut symbols = Vec::new();
            let mut symbol_set = HashSet::new();
            for (index, node) in nodes.iter().enumerate() {
                if affected[index] {
                    for symbol in &node.changes {
                        if symbol_set.insert(symbol.clone()) {
                            symbols.push(symbol.clone());
                        }
                    }
                }
            }
            let names: HashSet<String> = symbols
                .iter()
                .map(|symbol| symbol_name(symbol).to_owned())
                .collect();
            let paths: HashSet<String> = nodes
                .iter()
                .enumerate()
                .filter(|(index, _)| affected[*index])
                .flat_map(|(_, node)| node.path_keys.iter().cloned())
                .collect();

            for (index, node) in nodes.iter().enumerate() {
                if affected[index] {
                    continue;
                }
                let overlaps_changes = node
                    .changes
                    .iter()
                    .any(|symbol| symbol_set.contains(symbol));
                let overlaps_uses = node.uses.iter().any(|symbol| symbol_set.contains(symbol));
                let overlaps_paths = node.path_keys.iter().any(|path| paths.contains(path));
                let possible_unparsed_dependency = node
                    .module
                    .unparsed_files
                    .as_ref()
                    .is_some_and(|files| !files.is_empty())
                    && match &node.module.unparsed_identifiers {
                        None => true,
                        Some(identifiers) => identifiers.iter().any(|name| names.contains(name)),
                    };
                if overlaps_changes
                    || overlaps_uses
                    || overlaps_paths
                    || possible_unparsed_dependency
                {
                    affected[index] = true;
                }
            }
        }

        let mut scope = affected.clone();
        if let Some(plan) = plan {
            let mut external_mods = HashSet::new();
            for edge in &plan.external_edges {
                external_mods.insert(ordinal_ignore_case_key(&edge.consumer));
                external_mods.insert(ordinal_ignore_case_key(&edge.provider));
            }
            for (index, node) in nodes.iter().enumerate() {
                if node.module.is_blob
                    && external_mods.contains(&ordinal_ignore_case_key(&node.module.name))
                {
                    scope[index] = true;
                }
            }
        }

        loop {
            let mut used = HashSet::new();
            for (index, node) in nodes.iter().enumerate() {
                if scope[index] {
                    used.extend(
                        node.uses
                            .iter()
                            .filter(|symbol| !original.contains(*symbol))
                            .cloned(),
                    );
                }
            }

            let mut changed = false;
            for (index, node) in nodes.iter().enumerate() {
                if !scope[index] && node.provides.iter().any(|symbol| used.contains(symbol)) {
                    scope[index] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut affected_changes = Vec::new();
        let mut affected_change_set = HashSet::new();
        let mut scoped_uses = Vec::new();
        let mut scoped_use_set = HashSet::new();
        for (index, node) in nodes.iter().enumerate() {
            if affected[index] {
                for symbol in &node.changes {
                    if affected_change_set.insert(symbol.clone()) {
                        affected_changes.push(symbol.clone());
                    }
                }
            }
            if scope[index] {
                for symbol in &node.uses {
                    if scoped_use_set.insert(symbol.clone()) {
                        scoped_uses.push(symbol.clone());
                    }
                }
            }
        }

        let mods = unique_case_insensitive(
            nodes
                .iter()
                .enumerate()
                .filter(|(index, _)| scope[*index])
                .map(|(_, node)| node.module.name.clone()),
        );
        let mut sorted_mods = mods;
        sorted_mods.sort_by(|left, right| ordinal_ignore_case_cmp(left, right));

        let changed_names = unique_ordinal(
            affected_changes
                .iter()
                .filter(|symbol| !original.contains(*symbol))
                .map(|symbol| symbol_name(symbol).to_owned()),
        );
        let overlap_names = unique_ordinal(
            affected_changes
                .iter()
                .map(|symbol| symbol_name(symbol).to_owned()),
        );
        let used_names = unique_ordinal(
            scoped_uses
                .iter()
                .filter(|symbol| !original.contains(*symbol))
                .map(|symbol| symbol_name(symbol).to_owned()),
        );
        let paths = unique_case_insensitive(
            nodes
                .iter()
                .enumerate()
                .filter(|(index, _)| affected[*index])
                .flat_map(|(_, node)| node.paths.iter().cloned()),
        );
        let files = unique_source_files(
            nodes
                .iter()
                .enumerate()
                .filter(|(index, _)| scope[*index])
                .flat_map(|(_, node)| {
                    node.module.files.iter().map(|file| MergeSourceFile {
                        mod_name: node.module.name.clone(),
                        path: normalize_path(&file.path),
                    })
                }),
        );
        let defined_symbols = affected_changes;
        let used_symbols = scoped_uses;

        Ok(Self {
            mods: sorted_mods,
            changed_names,
            overlap_names,
            used_names,
            paths,
            files,
            defined_symbols: Some(defined_symbols),
            used_symbols: Some(used_symbols),
        })
    }

    pub fn declared_names<'a>(
        items: impl IntoIterator<Item = &'a wscompiler_core::ast::Item>,
    ) -> Vec<String> {
        unique_ordinal(
            items
                .into_iter()
                .flat_map(defines)
                .map(|symbol| symbol_name(&symbol).to_owned()),
        )
    }
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn symbol_name(symbol: &str) -> &str {
    let split = symbol.rfind(':').into_iter().chain(symbol.rfind('.')).max();
    split.map(|index| &symbol[index + 1..]).unwrap_or(symbol)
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
        .filter(|value| seen.insert(ordinal_ignore_case_key(value)))
        .collect()
}

fn unique_source_files(values: impl IntoIterator<Item = MergeSourceFile>) -> Vec<MergeSourceFile> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn ordinal_ignore_case_key(value: &str) -> String {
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
    ordinal_ignore_case_key(left) == ordinal_ignore_case_key(right)
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    ordinal_ignore_case_key(left)
        .encode_utf16()
        .cmp(ordinal_ignore_case_key(right).encode_utf16())
        .then_with(|| left.encode_utf16().cmp(right.encode_utf16()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wscompiler_core::ast::{
        Annotation, AnnotationKind, ClassDecl, EnumDecl, FieldDecl, FieldSpecifiers, FunctionDecl,
        FunctionSpecifiers, TypeRef,
    };

    fn file(path: &str, items: Vec<wscompiler_core::ast::Item>) -> SourceFile {
        SourceFile::new(path, items)
    }

    fn class(name: &str, parent: Option<&str>, field: Option<&str>) -> wscompiler_core::ast::Item {
        wscompiler_core::ast::Item::ClassItem(ClassDecl {
            name: name.into(),
            parent: parent.map(str::to_owned),
            fields: field
                .into_iter()
                .map(|name| FieldDecl {
                    names: vec![name.into()],
                    type_ref: TypeRef::new("Int32"),
                    specifiers: FieldSpecifiers::default(),
                    annotation: None,
                    initializer: None,
                    line: 0,
                    is_binding: false,
                    binding: None,
                })
                .collect(),
            ..Default::default()
        })
    }

    #[test]
    fn scope_includes_selected_loose_files_and_transitive_symbol_providers() {
        let vanilla = vec![file("vanilla.ws", vec![class("CVanilla", None, None)])];
        let modules = vec![
            MergeModule::new(
                "Selected",
                vec![file(
                    "selected.ws",
                    vec![class("CSelected", None, Some("Health"))],
                )],
            ),
            MergeModule::new(
                "Provider",
                vec![file(
                    "provider.ws",
                    vec![class("CProvider", None, Some("Armor"))],
                )],
            ),
        ];
        // Make the selected module consume the provider's symbol through a
        // class default initializer dependency represented by linked metadata.
        let mut modules = modules;
        modules[0].linked_symbols = Some(vec!["field:CProvider.Armor".into()]);
        let selected = ["selected".to_owned()].into_iter().collect();
        let scope = MergeDependencyScope::create(&modules, &vanilla, &selected, None).unwrap();
        assert!(scope.mods.iter().any(|name| name == "Selected"));
        assert!(scope.mods.iter().any(|name| name == "Provider"));
        assert!(scope
            .used_symbols
            .as_ref()
            .unwrap()
            .contains(&"field:CProvider.Armor".to_owned()));
    }

    #[test]
    fn loose_modules_are_scoped_per_file_when_a_saved_plan_names_one_file() {
        let modules = vec![MergeModule::new(
            "Mod",
            vec![
                file("one.ws", vec![class("COne", None, None)]),
                file("two.ws", vec![class("CTwo", None, None)]),
            ],
        )];
        let plan = MergePlan {
            source_files: Some(vec![MergeSourceFile {
                mod_name: "mod".into(),
                path: "one.ws".into(),
            }]),
            ..Default::default()
        };
        let selected = HashSet::new();
        let scope = MergeDependencyScope::create(&modules, &[], &selected, Some(&plan)).unwrap();
        assert_eq!(
            scope.files,
            vec![MergeSourceFile {
                mod_name: "Mod".into(),
                path: "one.ws".into()
            }]
        );
    }

    #[test]
    fn compiled_blob_scope_is_indivisible_and_maps_changes_to_vanilla_paths() {
        let vanilla = vec![file(
            "vanilla.ws",
            vec![class("CBase", None, Some("Health"))],
        )];
        let mut blob = MergeModule::new(
            "Compiled",
            vec![file(
                "compiled.ws",
                vec![class("CBase", None, Some("Health"))],
            )],
        );
        blob.is_blob = true;
        blob.files
            .push(file("other.ws", vec![class("COther", None, None)]));
        let selected = ["Compiled".to_owned()].into_iter().collect();
        let scope = MergeDependencyScope::create(&[blob], &vanilla, &selected, None).unwrap();
        assert!(scope.paths.iter().any(|path| path == "vanilla.ws"));
        assert_eq!(scope.files.len(), 2);
    }

    #[test]
    fn external_edges_add_only_matching_blob_modules_to_scope() {
        let mut blob = MergeModule::new(
            "ExternalBlob",
            vec![file("blob.ws", vec![class("CBlob", None, None)])],
        );
        blob.is_blob = true;
        let loose = MergeModule::new(
            "Loose",
            vec![file("loose.ws", vec![class("CLoose", None, None)])],
        );
        let plan = MergePlan {
            external_edges: vec![crate::merge_plan::MergeEdge {
                consumer: "file:loose.ws".into(),
                provider: "externalblob".into(),
                symbol: "type:CBlob".into(),
            }],
            source_files: Some(vec![MergeSourceFile {
                mod_name: "Loose".into(),
                path: "loose.ws".into(),
            }]),
            ..Default::default()
        };
        let selected = HashSet::new();
        let scope =
            MergeDependencyScope::create(&[blob, loose], &[], &selected, Some(&plan)).unwrap();
        assert!(scope.mods.iter().any(|name| name == "ExternalBlob"));
        assert!(scope.mods.iter().any(|name| name == "Loose"));
    }

    #[test]
    fn unparsed_module_without_identifiers_is_conservatively_affected() {
        let selected_module = MergeModule::new(
            "Selected",
            vec![file("a.ws", vec![class("CChanged", None, None)])],
        );
        let mut unparsed = MergeModule::new("Unparsed", Vec::new());
        unparsed.unparsed_files = Some(vec!["bad.ws".into()]);
        unparsed.unparsed_identifiers = None;
        let selected = ["Selected".to_owned()].into_iter().collect();
        let scope =
            MergeDependencyScope::create(&[selected_module, unparsed], &[], &selected, None)
                .unwrap();
        assert!(scope.mods.iter().any(|name| name == "Unparsed"));
    }

    #[test]
    fn declared_names_strip_the_symbol_prefix_and_owner() {
        let item = wscompiler_core::ast::Item::EnumItem(EnumDecl {
            name: "EState".into(),
            members: vec![("Ready".into(), None)],
            lines: vec![1],
        });
        assert_eq!(
            MergeDependencyScope::declared_names([&item]),
            vec!["EState", "Ready"]
        );
    }

    #[test]
    fn method_link_symbols_are_resolved_against_each_linked_owner() {
        let method = FunctionDecl {
            name: "Run".into(),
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
        let module = MergeModule {
            linked_symbols: Some(vec!["owner:CActor".into(), "method:Run".into()]),
            ..MergeModule::new(
                "Blob",
                vec![file(
                    "blob.ws",
                    vec![wscompiler_core::ast::Item::FunctionItem(method)],
                )],
            )
        };
        let selected = ["Blob".to_owned()].into_iter().collect();
        let scope = MergeDependencyScope::create(&[module], &[], &selected, None).unwrap();
        assert!(scope
            .used_symbols
            .as_ref()
            .unwrap()
            .contains(&"function:CActor.Run".to_owned()));
    }
}

/// `BlobMergePlanCache.Dependencies`: the dependency scope for a prepared
/// plan. The C# memoizes per plan object through a `ConditionalWeakTable`;
/// the Rust engine recomputes the scope because plan identity is not
/// pointer-stable across deserialization (a documented platform difference
/// that cannot change results).
pub fn plan_dependencies(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    plan: &crate::merge_plan::MergePlan,
    selected: &HashSet<String>,
) -> Result<crate::merge_plan_cache::MergeDependencyScope, String> {
    MergeDependencyScope::create(&loaded.modules, &loaded.vanilla, selected, Some(plan))
}
