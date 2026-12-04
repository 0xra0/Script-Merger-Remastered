//! Duplicate top-level declaration checks ported from `Standalone/Duplicates.cs`.

use crate::ast::{Item, SourceFile};
use crate::compile_problem::CompileProblem;
use crate::symbols::Symbols;
use std::collections::HashMap;

pub struct Duplicates;

impl Duplicates {
    /// Report duplicate non-import class and unannotated global function declarations.
    /// The first declaration wins, and diagnostics are emitted in source traversal order.
    pub fn check(files: &[SourceFile]) -> Vec<CompileProblem> {
        let mut declarations: HashMap<String, String> = HashMap::new();
        let mut problems = Vec::new();

        for file in files {
            for item in &file.items {
                let key = match item {
                    Item::ClassItem(decl) if !decl.is_import => {
                        Some(format!("type:{}", Symbols::class_key(decl)))
                    }
                    Item::FunctionItem(decl)
                        if decl.annotation.is_none() && !decl.specifiers.is_import =>
                    {
                        Some(format!("function:{}", decl.name))
                    }
                    _ => None,
                };

                let Some(key) = key else { continue };
                if let Some(previous_file) = declarations.get(&key) {
                    let name = key.split_once(':').map(|(_, name)| name).unwrap_or(&key);
                    problems.push(CompileProblem::new(
                        Some(file.path.clone()),
                        1,
                        format!("Duplicate declaration '{name}' (also in {previous_file})."),
                    ));
                } else {
                    declarations.insert(key, file.path.clone());
                }
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{ClassDecl, FunctionDecl, FunctionSpecifiers};

    fn function(name: &str, is_import: bool) -> FunctionDecl {
        FunctionDecl {
            name: name.to_owned(),
            specifiers: FunctionSpecifiers {
                is_import,
                ..FunctionSpecifiers::default()
            },
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation: None,
            compiled_flags: None,
            line: 7,
            uses_wrapped_method: false,
        }
    }

    #[test]
    fn reports_second_duplicate_with_original_path_and_line_one() {
        let first = SourceFile::new(
            "a.ws",
            vec![Item::ClassItem(ClassDecl {
                name: "Player".into(),
                ..ClassDecl::default()
            })],
        );
        let second = SourceFile::new(
            "b.ws",
            vec![Item::ClassItem(ClassDecl {
                name: "Player".into(),
                ..ClassDecl::default()
            })],
        );
        let problems = Duplicates::check(&[first, second]);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].file.as_deref(), Some("b.ws"));
        assert_eq!(problems[0].line, 1);
        assert_eq!(
            problems[0].text,
            "Duplicate declaration 'Player' (also in a.ws)."
        );
    }

    #[test]
    fn imported_and_annotated_functions_are_not_global_duplicates() {
        let mut annotated = function("Run", false);
        annotated.annotation = Some(crate::ast::Annotation::new(
            crate::ast::AnnotationKind::ReplaceMethod,
            None,
            3,
        ));
        let files = [
            SourceFile::new("a.ws", vec![Item::FunctionItem(function("Run", true))]),
            SourceFile::new("b.ws", vec![Item::FunctionItem(function("Run", false))]),
            SourceFile::new("c.ws", vec![Item::FunctionItem(annotated)]),
        ];
        assert!(Duplicates::check(&files).is_empty());
    }
}
