//! Unknown declaration type checks ported from `Standalone/UnknownTypes.cs`.

use crate::ast::{FieldDecl, FunctionDecl, Item, SourceFile, Stmt, StmtKind, TypeRef};
use crate::compile_problem::CompileProblem;
use crate::symbols::{CompileException, Symbols};

pub struct UnknownTypes;

impl UnknownTypes {
    /// Added fields are checked during extension processing; other declaration
    /// types are checked here. A generic `set<T>` keeps the original compiler
    /// exception rather than being rewritten as an unknown-type diagnostic.
    pub fn check(
        symbols: &Symbols,
        files: &[SourceFile],
    ) -> Result<Vec<CompileProblem>, CompileException> {
        let mut problems = Vec::new();
        for file in files {
            for item in &file.items {
                match item {
                    Item::ClassItem(decl) => {
                        for field in &decl.fields {
                            for name in &field.names {
                                if let Some(ty) = unknown(symbols, &field.type_ref)? {
                                    problems.push(problem(
                                        file,
                                        field.line,
                                        format!("Unknown type '{ty}' for property '{name}'."),
                                    ));
                                    problems.push(problem(
                                        file,
                                        field.line,
                                        format!(
                                            "Property '{}::{name}' could not be created.",
                                            decl.name
                                        ),
                                    ));
                                }
                            }
                        }
                        for method in &decl.methods {
                            check_function(symbols, file, method, &mut problems)?;
                        }
                    }
                    Item::FunctionItem(function) => {
                        check_function(symbols, file, function, &mut problems)?
                    }
                    Item::EnumItem(_) | Item::FieldItem(_) => {}
                }
            }
        }
        Ok(problems)
    }

    pub fn check_added_field(
        symbols: &Symbols,
        file: &str,
        field: &FieldDecl,
        class_name: &str,
    ) -> Result<Vec<CompileProblem>, CompileException> {
        let Some(ty) = unknown(symbols, &field.type_ref)? else {
            return Ok(Vec::new());
        };
        let mut problems = Vec::new();
        for name in &field.names {
            problems.push(CompileProblem::new(
                Some(file.to_owned()),
                field.line,
                format!("Unknown type '{ty}' for property '{name}'."),
            ));
            problems.push(CompileProblem::new(
                Some(file.to_owned()),
                field.line,
                format!("Property '{class_name}::{name}' could not be created."),
            ));
        }
        Ok(problems)
    }
}

fn problem(file: &SourceFile, line: i32, text: String) -> CompileProblem {
    CompileProblem::new(Some(file.path.clone()), line, text)
}

fn check_function(
    symbols: &Symbols,
    file: &SourceFile,
    function: &FunctionDecl,
    problems: &mut Vec<CompileProblem>,
) -> Result<(), CompileException> {
    for param in &function.params {
        if let Some(ty) = unknown(symbols, &param.type_ref)? {
            problems.push(problem(
                file,
                function.line,
                format!("Unknown type '{ty}' for property '{}'.", param.name),
            ));
        }
    }
    if let Some(return_type) = &function.return_type {
        if let Some(ty) = unknown(symbols, return_type)? {
            problems.push(problem(
                file,
                function.line,
                format!("Unknown type '{ty}' for property '__return'."),
            ));
        }
    }
    let Some(body) = &function.body else {
        return Ok(());
    };
    let mut locals = Vec::new();
    collect_locals(body, &mut locals);
    for local in locals {
        if let Some(ty) = unknown(symbols, &local.type_ref)? {
            for name in &local.names {
                problems.push(problem(
                    file,
                    local.line,
                    format!("Unknown type '{ty}' for property '{name}'."),
                ));
                problems.push(problem(
                    file,
                    local.line,
                    format!(
                        "Could not create property for variable '{name}' in function '{}'.",
                        function.name
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn collect_locals<'a>(statements: &'a [Stmt], output: &mut Vec<&'a FieldDecl>) {
    for statement in statements {
        collect_local_statement(statement, output);
    }
}

fn collect_local_statement<'a>(statement: &'a Stmt, output: &mut Vec<&'a FieldDecl>) {
    match &statement.kind {
        StmtKind::VarStmt(declaration) => output.push(declaration),
        StmtKind::IfStmt {
            then_branch,
            else_branch,
            ..
        } => {
            collect_local_statement(then_branch, output);
            if let Some(branch) = else_branch {
                collect_local_statement(branch, output);
            }
        }
        StmtKind::WhileStmt { body, .. }
        | StmtKind::DoWhileStmt { body, .. }
        | StmtKind::ForStmt { body, .. } => collect_local_statement(body, output),
        StmtKind::SwitchStmt { items, .. } => {
            for item in items {
                if let crate::ast::SwitchItem::StmtItem(nested) = item {
                    collect_local_statement(nested, output);
                }
            }
        }
        StmtKind::BlockStmt(nested) => collect_locals(nested, output),
        StmtKind::ExprStmt(_)
        | StmtKind::BreakStmt
        | StmtKind::ContinueStmt
        | StmtKind::ReturnStmt(_)
        | StmtKind::DeleteStmt(_)
        | StmtKind::EmptyStmt => {}
    }
}

fn unknown(symbols: &Symbols, type_ref: &TypeRef) -> Result<Option<String>, CompileException> {
    // Preserve REDkit's dedicated unsupported-collection diagnostic.
    if type_ref.name == "set" && !type_ref.args.is_empty() {
        symbols.resolve(type_ref)?;
    }
    if type_ref.name == "array" && type_ref.args.len() == 1 {
        return Ok(unknown(symbols, &type_ref.args[0])?.map(|inner| format!("array:2,0,{inner}")));
    }
    if type_ref.name == "map" && type_ref.args.len() == 2 {
        let key = unknown(symbols, &type_ref.args[0])?;
        let value = unknown(symbols, &type_ref.args[1])?;
        if key.is_some() || value.is_some() {
            return Ok(Some(format!(
                "map:2,0,{},{}",
                key.unwrap_or_else(|| type_ref.args[0].name.clone()),
                value.unwrap_or_else(|| type_ref.args[1].name.clone())
            )));
        }
        return Ok(None);
    }
    Ok(if known(symbols, &type_ref.name) {
        None
    } else {
        Some(type_ref.name.clone())
    })
}

fn known(symbols: &Symbols, name: &str) -> bool {
    matches!(
        name,
        "void"
            | "bool"
            | "Bool"
            | "int"
            | "Int32"
            | "float"
            | "Float"
            | "byte"
            | "Uint8"
            | "string"
            | "String"
            | "name"
            | "CName"
            | "Uint64"
            | "Int8"
            | "Int16"
            | "Uint16"
            | "Uint32"
            | "Int64"
            | "Double"
    ) || symbols.simple_types.contains(name)
        || symbols.enums.contains_key(name)
        || symbols.classes.contains_key(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{ClassDecl, FieldSpecifiers, FunctionSpecifiers, Param};
    use crate::symbols::ClassInfo;

    fn field(name: &str, ty: &str, line: i32) -> FieldDecl {
        FieldDecl {
            names: vec![name.to_owned()],
            type_ref: TypeRef::new(ty),
            specifiers: FieldSpecifiers::default(),
            annotation: None,
            initializer: None,
            line,
            is_binding: false,
            binding: None,
        }
    }

    #[test]
    fn reports_unknown_class_fields_and_function_parameters() {
        let mut class = ClassDecl::default();
        class.name = "Player".into();
        class.fields.push(field("inventory", "MissingType", 4));
        let function = FunctionDecl {
            name: "Run".into(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![Param {
                name: "target".into(),
                type_ref: TypeRef::new("UnknownActor"),
                is_out: false,
                is_optional: false,
            }],
            return_type: None,
            body: None,
            annotation: None,
            compiled_flags: None,
            line: 9,
            uses_wrapped_method: false,
        };
        class.methods.push(function);
        let file = SourceFile::new("player.ws", vec![Item::ClassItem(class)]);
        let problems = UnknownTypes::check(&Symbols::default(), &[file]).unwrap();
        assert_eq!(problems.len(), 3);
        assert!(problems[0].text.contains("MissingType"));
        assert!(problems[2].text.contains("UnknownActor"));
    }

    #[test]
    fn generic_set_preserves_specific_compiler_error() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Holder",
            ClassInfo::new("Holder".into(), "Holder".into(), None, false, 0),
        );
        let file = SourceFile::new(
            "holder.ws",
            vec![Item::ClassItem({
                let mut class = ClassDecl::default();
                class.name = "Holder".into();
                class.fields.push(field("values", "set", 2));
                class
            })],
        );
        let mut file = file;
        if let Item::ClassItem(class) = &mut file.items[0] {
            class.fields[0].type_ref.args.push(TypeRef::new("int"));
        }
        let error = UnknownTypes::check(&symbols, &[file]).unwrap_err();
        assert!(error.message.contains("Generic set<T> is not supported"));
    }
}
