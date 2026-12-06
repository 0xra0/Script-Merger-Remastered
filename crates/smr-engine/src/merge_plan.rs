//! Merge-plan data contracts ported from `Merging/MergePlan.cs`.
//!
//! Merge-plan records and declaration identity helpers. The executable
//! `MergePlanner` implementation lives in `merge_planner.rs`; live scanner
//! integration for saved-plan validation and transactional preflight remain
//! follow-up work.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use wscompiler_core::ast::{Item, SourceFile};
use wscompiler_core::recovery::write_source;
use wscompiler_core::symbols::Symbols;

use crate::declaration_catalog;

#[derive(Debug, Clone, PartialEq)]
pub struct MergeModule {
    pub name: String,
    pub files: Vec<SourceFile>,
    pub is_blob: bool,
    pub is_mod_io: bool,
    pub order: i32,
    pub linked_symbols: Option<Vec<String>>,
    pub unparsed_files: Option<Vec<String>>,
    pub unparsed_identifiers: Option<Vec<String>>,
    pub unparsed_paths: Option<Vec<String>>,
    pub inspected_unparsed_paths: Option<Vec<String>>,
}

impl MergeModule {
    pub fn new(name: impl Into<String>, files: Vec<SourceFile>) -> Self {
        Self {
            name: name.into(),
            files,
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeOption {
    pub id: String,
    pub mod_name: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeConflict {
    pub key: String,
    pub options: Vec<MergeOption>,
    pub original: Option<String>,
    /// Repeated copies are retained for comparison-attempt identity.
    pub inputs: Option<Vec<MergeOption>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeChoice {
    pub option: String,
    pub edited_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeNotice {
    pub code: String,
    pub subject: String,
    pub mods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeWrapper {
    pub id: String,
    pub target: String,
    pub mod_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeEdge {
    pub consumer: String,
    pub provider: String,
    pub symbol: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeSourceFile {
    pub mod_name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlannedFile {
    pub path: String,
    pub items: Vec<Item>,
    pub compile: bool,
    pub owners: Vec<String>,
}

impl PlannedFile {
    pub fn source(&self) -> Result<String, String> {
        write_source(&self.items).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergePlan {
    pub files: Vec<PlannedFile>,
    pub conflicts: Vec<MergeConflict>,
    pub notices: Vec<MergeNotice>,
    pub included_mods: Vec<String>,
    pub external_edges: Vec<MergeEdge>,
    pub wrappers: Option<Vec<MergeWrapper>>,
    pub source_files: Option<Vec<MergeSourceFile>>,
    pub decisions: Option<Vec<MergeConflict>>,
}

impl MergePlan {
    pub fn needs_compilation(&self) -> bool {
        self.files.iter().any(|file| file.compile)
    }

    pub fn compiled_definitions(&self) -> HashSet<String> {
        self.files
            .iter()
            .filter(|file| file.compile)
            .flat_map(|file| file.items.iter())
            .flat_map(declaration_catalog::defines)
            .collect()
    }
}

/// Stable item keys used by merge planning. Annotated functions are separate
/// identities so wrappers/replacements do not collide with the base method.
pub fn item_key(item: &Item) -> Result<String, String> {
    let key = match item {
        Item::ClassItem(class) => format!("type:{}", Symbols::class_key(class)),
        Item::EnumItem(enumeration) => format!("enum:{}", enumeration.name),
        Item::FieldItem(field) => {
            if field.names.len() != 1 {
                return Err(format!(
                    "Expected one field name after expansion, found {}.",
                    field.names.len()
                ));
            }
            let prefix = if field.annotation.is_some() {
                "addfield:"
            } else {
                "field:"
            };
            let owner = field
                .annotation
                .as_ref()
                .and_then(|value| value.class.as_deref())
                .unwrap_or("");
            format!("{prefix}{owner}.{}", field.names[0].as_str())
        }
        Item::FunctionItem(function) => {
            let prefix = match function.annotation.as_ref().map(|value| value.kind) {
                Some(wscompiler_core::ast::AnnotationKind::WrapMethod) => "wrap:",
                Some(wscompiler_core::ast::AnnotationKind::ReplaceMethod) => "replace:",
                Some(wscompiler_core::ast::AnnotationKind::AddMethod) => "add:",
                _ => "function:",
            };
            let owner = function
                .annotation
                .as_ref()
                .and_then(|value| value.class.as_deref())
                .filter(|value| !value.is_empty());
            match owner {
                Some(owner) => format!("{prefix}{owner}.{}", function.name),
                None => format!("{prefix}{}", function.name),
            }
        }
    };
    Ok(key)
}

/// C# `MergePlan.CompiledDefinitions` uses `DeclarationCatalog.Defines`.
pub fn compiled_definitions(plan: &MergePlan) -> HashSet<String> {
    plan.compiled_definitions()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wscompiler_core::ast::{
        Annotation, AnnotationKind, ClassDecl, EnumDecl, FieldDecl, FieldSpecifiers, FunctionDecl,
        FunctionSpecifiers, TypeRef,
    };

    fn function(name: &str, annotation: Option<Annotation>) -> FunctionDecl {
        FunctionDecl {
            name: name.into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation,
            compiled_flags: None,
            line: 0,
            uses_wrapped_method: false,
        }
    }

    #[test]
    fn merge_item_keys_keep_annotation_kinds_separate() {
        assert_eq!(
            item_key(&Item::FunctionItem(function("Run", None))).unwrap(),
            "function:Run"
        );
        assert_eq!(
            item_key(&Item::FunctionItem(function(
                "Run",
                Some(Annotation::new(
                    AnnotationKind::WrapMethod,
                    Some("C".into()),
                    1
                ))
            )))
            .unwrap(),
            "wrap:C.Run"
        );
        assert_eq!(
            item_key(&Item::FunctionItem(function(
                "Run",
                Some(Annotation::new(
                    AnnotationKind::ReplaceMethod,
                    Some("C".into()),
                    1
                ))
            )))
            .unwrap(),
            "replace:C.Run"
        );
    }

    #[test]
    fn field_and_state_type_keys_match_merge_contract() {
        let field = Item::FieldItem(FieldDecl {
            names: vec!["Health".into()],
            type_ref: TypeRef::new("Int32"),
            specifiers: FieldSpecifiers::default(),
            annotation: Some(Annotation::new(
                AnnotationKind::AddField,
                Some("CActor".into()),
                1,
            )),
            initializer: None,
            line: 0,
            is_binding: false,
            binding: None,
        });
        assert_eq!(item_key(&field).unwrap(), "addfield:CActor.Health");
        let class = Item::ClassItem(ClassDecl {
            name: "Combat".into(),
            state_machine_of: Some("CActor".into()),
            ..Default::default()
        });
        assert_eq!(item_key(&class).unwrap(), "type:CActorStateCombat");
    }

    #[test]
    fn compiled_definitions_include_only_compiled_files() {
        let compiled = PlannedFile {
            path: "compiled.ws".into(),
            items: vec![Item::EnumItem(EnumDecl {
                name: "E".into(),
                members: vec![("A".into(), None)],
                lines: vec![1],
            })],
            compile: true,
            owners: vec!["ModA".into()],
        };
        let loose = PlannedFile {
            path: "loose.ws".into(),
            items: vec![Item::EnumItem(EnumDecl {
                name: "F".into(),
                members: vec![("B".into(), None)],
                lines: vec![1],
            })],
            compile: false,
            owners: vec!["ModB".into()],
        };
        let plan = MergePlan {
            files: vec![compiled, loose],
            ..Default::default()
        };
        assert!(plan.needs_compilation());
        assert_eq!(
            plan.compiled_definitions(),
            ["enum:E", "member:A"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
    }
}
