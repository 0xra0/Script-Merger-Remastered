//! Script annotation validation ported from `Standalone/Extensions.cs`.
//!
//! Pass order is significant: added fields, added methods, global replacements,
//! class replacements, then wrappers. Validation stops at the first failing pass.

use crate::ast::{AnnotationKind, FieldDecl, FunctionDecl, Item, SourceFile};
use crate::compile_problem::CompileProblem;
use crate::symbols::{CompileException, FunctionInfo, Symbols};
use crate::unknown_types::UnknownTypes;
use std::collections::HashSet;

pub struct Extensions;

impl Extensions {
    pub fn check(
        symbols: &Symbols,
        files: &[SourceFile],
    ) -> Result<Vec<CompileProblem>, CompileException> {
        let mut fields: Vec<(&SourceFile, &FieldDecl)> = Vec::new();
        let mut functions: Vec<(&SourceFile, &FunctionDecl)> = Vec::new();
        for file in files {
            for item in &file.items {
                match item {
                    Item::FieldItem(field) => fields.push((file, field)),
                    Item::FunctionItem(function) if function.annotation.is_some() => {
                        functions.push((file, function))
                    }
                    _ => {}
                }
            }
        }

        let problems = add_fields(symbols, &fields)?;
        if !problems.is_empty() {
            return Ok(problems);
        }

        let add_method_functions = annotated(&functions, AnnotationKind::AddMethod);
        let problems = add_methods(symbols, &add_method_functions);
        if !problems.is_empty() {
            return Ok(problems);
        }

        let global_replacements: Vec<_> = annotated(&functions, AnnotationKind::ReplaceMethod)
            .into_iter()
            .filter(|(_, function)| {
                function
                    .annotation
                    .as_ref()
                    .is_some_and(|annotation| annotation.class.is_none())
            })
            .collect();
        let problems = replace_globals(symbols, &global_replacements);
        if !problems.is_empty() {
            return Ok(problems);
        }

        let class_replacements: Vec<_> = annotated(&functions, AnnotationKind::ReplaceMethod)
            .into_iter()
            .filter(|(_, function)| {
                function
                    .annotation
                    .as_ref()
                    .is_some_and(|annotation| annotation.class.is_some())
            })
            .collect();
        let problems = replace_methods(symbols, &class_replacements);
        if !problems.is_empty() {
            return Ok(problems);
        }

        let wrappers = annotated(&functions, AnnotationKind::WrapMethod);
        let problems = wrap_methods(symbols, &wrappers);
        if !problems.is_empty() {
            return Ok(problems);
        }
        Ok(Vec::new())
    }
}

fn annotated<'a>(
    functions: &[(&'a SourceFile, &'a FunctionDecl)],
    kind: AnnotationKind,
) -> Vec<(&'a SourceFile, &'a FunctionDecl)> {
    functions
        .iter()
        .copied()
        .filter(|(_, function)| {
            function
                .annotation
                .as_ref()
                .is_some_and(|annotation| annotation.kind == kind)
        })
        .collect()
}

fn at(function: &FunctionDecl) -> i32 {
    function
        .annotation
        .as_ref()
        .map(|annotation| annotation.line)
        .filter(|line| *line > 0)
        .unwrap_or(function.line)
}

fn problem(file: &SourceFile, line: i32, message: impl Into<String>) -> CompileProblem {
    CompileProblem::new(Some(file.path.clone()), line, message)
}

fn subject(function: &FunctionDecl) -> String {
    function
        .annotation
        .as_ref()
        .and_then(|annotation| annotation.class.as_deref())
        .map(|class| format!("{class}::{}", function.name))
        .unwrap_or_else(|| function.name.clone())
}

fn add_fields(
    symbols: &Symbols,
    fields: &[(&SourceFile, &FieldDecl)],
) -> Result<Vec<CompileProblem>, CompileException> {
    let mut problems = Vec::new();
    for (file, field) in fields {
        match field
            .annotation
            .as_ref()
            .and_then(|annotation| annotation.class.as_deref())
        {
            None => {
                for name in &field.names {
                    problems.push(problem(
                        file,
                        field
                            .annotation
                            .as_ref()
                            .map(|a| a.line)
                            .filter(|line| *line > 0)
                            .unwrap_or(field.line),
                        format!("@addField of property '{name}' has no target class."),
                    ));
                }
            }
            Some(class) if !symbols.classes.contains_key(class) => {
                for name in &field.names {
                    problems.push(problem(file, field.annotation.as_ref().map(|a| a.line).filter(|line| *line > 0).unwrap_or(field.line),
                        format!("@addField cannot add '{class}::{name}' because the class '{class}' is not defined.")));
                }
            }
            Some(_) => {}
        }
    }
    if !problems.is_empty() {
        return Ok(problems);
    }
    for (file, field) in fields {
        if let Some(class) = field
            .annotation
            .as_ref()
            .and_then(|annotation| annotation.class.as_deref())
        {
            if symbols.classes.contains_key(class) {
                let mut found = UnknownTypes::check_added_field(symbols, &file.path, field, class)?;
                problems.append(&mut found);
            }
        }
    }
    Ok(problems)
}

fn add_methods(
    symbols: &Symbols,
    functions: &[(&SourceFile, &FunctionDecl)],
) -> Vec<CompileProblem> {
    let mut problems = Vec::new();
    for (file, function) in functions {
        let owner = function
            .annotation
            .as_ref()
            .and_then(|annotation| annotation.class.as_deref());
        let target = subject(function);
        match owner {
            None => problems.push(problem(
                file,
                at(function),
                format!("@addMethod of class function '{target}' has no target class."),
            )),
            Some(class) if !symbols.classes.contains_key(class) => problems.push(problem(
                file,
                at(function),
                format!(
                    "@addMethod cannot add '{target}' because the class '{class}' is not defined."
                ),
            )),
            Some(_) => {}
        }
    }
    problems
}

fn replace_globals(
    symbols: &Symbols,
    functions: &[(&SourceFile, &FunctionDecl)],
) -> Vec<CompileProblem> {
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    for (file, function) in functions {
        if !seen.insert(function.name.as_str()) {
            problems.push(problem(
                file,
                at(function),
                format!("@replaceMethod duplicate found for '{}'.", function.name),
            ));
        } else if function.specifiers.is_import || function.body.is_none() {
            problems.push(problem(
                file,
                at(function),
                format!(
                    "@replaceMethod cannot replace an import ('{}').",
                    function.name
                ),
            ));
        } else if let Some(target) = symbols.functions.get(&function.name) {
            if target.is_opaque || target.specifiers.is_import {
                problems.push(problem(
                    file,
                    at(function),
                    format!(
                        "@replaceMethod cannot replace '{}' because it is a native function.",
                        function.name
                    ),
                ));
            }
        } else {
            problems.push(problem(
                file,
                at(function),
                format!(
                    "@replaceMethod cannot replace '{}' because it has no previous definition.",
                    function.name
                ),
            ));
        }
    }
    problems
}

fn replace_methods(
    symbols: &Symbols,
    functions: &[(&SourceFile, &FunctionDecl)],
) -> Vec<CompileProblem> {
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    for (file, function) in functions {
        let class = function
            .annotation
            .as_ref()
            .and_then(|annotation| annotation.class.as_deref())
            .unwrap_or_default();
        let target_name = subject(function);
        if !seen.insert(format!("{class}::{}", function.name)) {
            problems.push(problem(
                file,
                at(function),
                format!("@replaceMethod duplicate found for '{target_name}'."),
            ));
        } else if function.specifiers.is_import || function.body.is_none() {
            problems.push(problem(
                file,
                at(function),
                format!("@replaceMethod cannot replace an import ('{target_name}')."),
            ));
        } else if let Some(info) = symbols.classes.get(class) {
            if let Some(target) = info.methods.get(&function.name) {
                if target.is_opaque || target.specifiers.is_import {
                    problems.push(problem(file, at(function), format!("@replaceMethod cannot replace '{target_name}' because it is a native class function.")));
                }
            } else if let Some(inherited) = symbols.find_method(class, &function.name) {
                problems.push(problem(file, at(function), format!("@replaceMethod cannot replace '{target_name}' because it is a definition inherited from '{}'.", inherited.owner.as_deref().unwrap_or(""))));
            } else {
                problems.push(problem(file, at(function), format!("@replaceMethod cannot replace '{target_name}' because it has no previous definition.")));
            }
        } else {
            problems.push(problem(file, at(function), format!("@replaceMethod cannot replace '{target_name}' because the class '{class}' is not defined.")));
        }
    }
    problems
}

fn wrap_methods(
    symbols: &Symbols,
    functions: &[(&SourceFile, &FunctionDecl)],
) -> Vec<CompileProblem> {
    let mut problems = Vec::new();
    for (file, function) in functions {
        let target_name = subject(function);
        let target: Option<&FunctionInfo> = if let Some(class) = function
            .annotation
            .as_ref()
            .and_then(|annotation| annotation.class.as_deref())
        {
            let Some(info) = symbols.classes.get(class) else {
                problems.push(problem(file, at(function), format!("@wrapMethod cannot wrap '{target_name}' because the class '{class}' is not defined.")));
                continue;
            };
            if let Some(target) = info.methods.get(&function.name) {
                Some(target)
            } else {
                let message = if let Some(inherited) = symbols.find_method(class, &function.name) {
                    format!("@wrapMethod cannot wrap '{target_name}' because it is a definition inherited from '{}'.", inherited.owner.as_deref().unwrap_or(""))
                } else {
                    format!("@wrapMethod cannot wrap '{target_name}' because it is not defined.")
                };
                problems.push(problem(file, at(function), message));
                continue;
            }
        } else if let Some(target) = symbols.functions.get(&function.name) {
            Some(target)
        } else {
            problems.push(problem(
                file,
                at(function),
                format!("@wrapMethod cannot wrap '{target_name}' because it is not defined."),
            ));
            continue;
        };
        let _target_exists = target.is_some();
        if !function.body.as_ref().is_some_and(|body| !body.is_empty()) {
            problems.push(problem(
                file,
                at(function),
                format!("@wrapMethod Wrapper code cannot be empty ('{target_name}')."),
            ));
        } else if !function.uses_wrapped_method {
            problems.push(problem(
                file,
                at(function),
                format!(
                    "@wrapMethod Wrapper '{target_name}' must contain a 'wrappedMethod' token."
                ),
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Annotation, FunctionSpecifiers, Stmt, StmtKind};
    use crate::symbols::{ClassInfo, FunctionInfo, Ty};

    fn function(name: &str, annotation: Annotation, body: bool) -> FunctionDecl {
        FunctionDecl {
            name: name.into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: body.then(|| {
                vec![Stmt {
                    kind: StmtKind::EmptyStmt,
                    line: 1,
                }]
            }),
            annotation: Some(annotation),
            compiled_flags: None,
            line: 10,
            uses_wrapped_method: false,
        }
    }

    fn target(name: &str, owner: Option<&str>) -> FunctionInfo {
        FunctionInfo {
            name: name.into(),
            owner: owner.map(str::to_owned),
            params: Vec::new(),
            return_type: Ty::void(),
            specifiers: FunctionSpecifiers::default(),
            is_opaque: false,
        }
    }

    #[test]
    fn validates_annotation_passes_in_order_and_stops_at_first_error() {
        let add = function(
            "Extra",
            Annotation::new(AnnotationKind::AddMethod, None, 4),
            true,
        );
        let replace = function(
            "Missing",
            Annotation::new(AnnotationKind::ReplaceMethod, None, 5),
            true,
        );
        let files = [SourceFile::new(
            "a.ws",
            vec![Item::FunctionItem(add), Item::FunctionItem(replace)],
        )];
        let problems = Extensions::check(&Symbols::default(), &files).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].text.starts_with("@addMethod"));
    }

    #[test]
    fn rejects_replacing_inherited_methods_but_accepts_direct_target_lookup() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Base",
            ClassInfo::new("Base".into(), "Base".into(), None, false, 0),
        );
        symbols.classes.insert(
            "Child",
            ClassInfo::new(
                "Child".into(),
                "Child".into(),
                Some("Base".into()),
                false,
                1,
            ),
        );
        symbols
            .classes
            .get_mut("Base")
            .unwrap()
            .methods
            .insert("Run", target("Run", Some("Base")));
        let replace = function(
            "Run",
            Annotation::new(AnnotationKind::ReplaceMethod, Some("Child".into()), 6),
            true,
        );
        let files = [SourceFile::new(
            "child.ws",
            vec![Item::FunctionItem(replace)],
        )];
        let problems = Extensions::check(&symbols, &files).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].text.contains("inherited from 'Base'"));
    }

    #[test]
    fn wrapper_requires_nonempty_body_and_wrapped_method_token() {
        let mut symbols = Symbols::default();
        symbols.functions.insert("Run", target("Run", None));
        let wrapper = function(
            "Run",
            Annotation::new(AnnotationKind::WrapMethod, None, 2),
            true,
        );
        let files = [SourceFile::new(
            "wrap.ws",
            vec![Item::FunctionItem(wrapper)],
        )];
        let problems = Extensions::check(&symbols, &files).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0]
            .text
            .contains("must contain a 'wrappedMethod' token"));
    }

    #[test]
    fn unknown_added_field_type_is_reported_after_target_validation() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Player",
            ClassInfo::new("Player".into(), "Player".into(), None, false, 0),
        );
        let field = crate::ast::FieldDecl {
            names: vec!["extra".into()],
            type_ref: crate::ast::TypeRef::new("MissingType"),
            specifiers: Default::default(),
            annotation: Some(Annotation::new(
                AnnotationKind::AddField,
                Some("Player".into()),
                3,
            )),
            initializer: None,
            line: 2,
            is_binding: false,
            binding: None,
        };
        let files = [SourceFile::new("field.ws", vec![Item::FieldItem(field)])];
        let problems = Extensions::check(&symbols, &files).unwrap();
        assert_eq!(problems.len(), 2);
        assert!(problems[0].text.contains("Unknown type 'MissingType'"));
    }
}
