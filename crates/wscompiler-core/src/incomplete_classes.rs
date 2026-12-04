//! Missing inherited method checks ported from `Standalone/IncompleteClasses.cs`.

use crate::ast::{ClassDecl, Item, SourceFile};
use crate::compile_problem::CompileProblem;
use crate::symbols::Symbols;
use std::collections::{HashMap, HashSet};

pub struct IncompleteClasses;

impl IncompleteClasses {
    /// Check only the selected project files, while resolving declarations against
    /// the combined checked/all-files view. Earlier declarations take precedence.
    pub fn check(
        symbols: &Symbols,
        checked_files: &[SourceFile],
        all_files: &[SourceFile],
    ) -> Vec<CompileProblem> {
        let mut declarations: HashMap<String, &ClassDecl> = HashMap::new();
        for file in checked_files.iter().chain(all_files.iter()) {
            for item in &file.items {
                if let Item::ClassItem(decl) = item {
                    declarations.entry(Symbols::class_key(decl)).or_insert(decl);
                }
            }
        }

        let mut warnings = Vec::new();
        for file in checked_files {
            for item in &file.items {
                let Item::ClassItem(decl) = item else {
                    continue;
                };
                if decl.is_abstract || decl.is_struct || decl.name == "CCommonGame" {
                    continue;
                }
                let key = Symbols::class_key(decl);
                let missing = missing(symbols, &declarations, &key);
                if missing.is_empty() {
                    continue;
                }
                let line = decl.line.max(1);
                let mut message = format!(
                    "Class {} is not marked as abstract, but has missing functions!",
                    decl.name
                );
                for (function, owner) in missing {
                    message.push_str(&format!("\n - '{function}' in base class '{owner}'"));
                }
                warnings.push(CompileProblem::new(Some(file.path.clone()), line, message));
            }
        }
        warnings
    }
}

fn missing(
    symbols: &Symbols,
    declarations: &HashMap<String, &ClassDecl>,
    key: &str,
) -> Vec<(String, String)> {
    let mut implemented = HashSet::<String>::new();
    let mut by_class: Vec<Vec<(String, String)>> = Vec::new();

    if let Some(own) = declarations.get(key) {
        for function in &own.methods {
            if function.body.is_some() || function.specifiers.is_import {
                implemented.insert(function.name.clone());
            }
        }
    }

    let mut current = symbols
        .classes
        .get(key)
        .and_then(|class| class.parent.clone());
    for _depth in 0..=64 {
        let Some(class_key) = current else { break };
        let Some(decl) = declarations.get(&class_key) else {
            break;
        };
        let mut class_missing = Vec::new();
        for function in &decl.methods {
            if function.body.is_none()
                && !function.specifiers.is_import
                && !implemented.contains(&function.name)
            {
                class_missing.push((function.name.clone(), decl.name.clone()));
            }
            implemented.insert(function.name.clone());
        }
        by_class.push(class_missing);
        current = symbols
            .classes
            .get(&class_key)
            .and_then(|class| class.parent.clone());
    }

    by_class.reverse();
    by_class.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{FunctionDecl, FunctionSpecifiers};
    use crate::symbols::ClassInfo;

    fn method(name: &str, has_body: bool) -> FunctionDecl {
        FunctionDecl {
            name: name.to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: has_body.then(Vec::new),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        }
    }

    #[test]
    fn reports_unimplemented_ancestor_methods_in_base_to_derived_order() {
        let base = ClassDecl {
            name: "Base".into(),
            methods: vec![method("A", false)],
            ..ClassDecl::default()
        };
        let middle = ClassDecl {
            name: "Middle".into(),
            parent: Some("Base".into()),
            methods: vec![method("B", false)],
            ..ClassDecl::default()
        };
        let child = ClassDecl {
            name: "Child".into(),
            parent: Some("Middle".into()),
            methods: vec![method("A", true)],
            ..ClassDecl::default()
        };
        let files = vec![
            SourceFile::new("base.ws", vec![Item::ClassItem(base)]),
            SourceFile::new("middle.ws", vec![Item::ClassItem(middle)]),
            SourceFile::new("child.ws", vec![Item::ClassItem(child)]),
        ];
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Child",
            ClassInfo::new(
                "Child".into(),
                "Child".into(),
                Some("Middle".into()),
                false,
                0,
            ),
        );
        symbols.classes.insert(
            "Middle",
            ClassInfo::new(
                "Middle".into(),
                "Middle".into(),
                Some("Base".into()),
                false,
                1,
            ),
        );
        symbols.classes.insert(
            "Base",
            ClassInfo::new("Base".into(), "Base".into(), None, false, 2),
        );
        let warnings = IncompleteClasses::check(&symbols, &files[2..], &files);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].text.contains("'B' in base class 'Middle'"));
        assert!(!warnings[0].text.contains("'A' in base class 'Base'"));
    }

    #[test]
    fn skips_abstract_struct_and_engine_exception_classes() {
        let files = [
            SourceFile::new(
                "a.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "Abstract".into(),
                    is_abstract: true,
                    ..ClassDecl::default()
                })],
            ),
            SourceFile::new(
                "b.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "Struct".into(),
                    is_struct: true,
                    ..ClassDecl::default()
                })],
            ),
            SourceFile::new(
                "c.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "CCommonGame".into(),
                    ..ClassDecl::default()
                })],
            ),
        ];
        assert!(IncompleteClasses::check(&Symbols::default(), &files, &files).is_empty());
    }
}
