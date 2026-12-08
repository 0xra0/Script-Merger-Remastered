//! Canonical WitcherScript source writer ported from `Recovery/SourceWriter.cs`.
//!
//! The writer deliberately uses a single stable format. Merge comparisons and
//! recovered declaration identities consume this representation, so whitespace,
//! parenthesization and modifier ordering are part of the compatibility contract.

use crate::ast::{
    Annotation, AnnotationKind, ClassDecl, Expr, ExprKind, FieldDecl, FunctionDecl, Item, Stmt,
    StmtKind, SwitchItem, TypeRef, Visibility,
};
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceWriteError(pub String);
impl fmt::Display for SourceWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for SourceWriteError {}

pub fn format_type(value: &TypeRef) -> String {
    if value.args.is_empty() {
        value.name.clone()
    } else {
        format!(
            "{}<{}>",
            value.name,
            value
                .args
                .iter()
                .map(format_type)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Write declarations in the exact canonical ordering and indentation used by
/// the C# recovery source writer (four spaces per indentation level).
pub fn write_source(declarations: &[Item]) -> Result<String, SourceWriteError> {
    let mut writer = Writer {
        text: String::new(),
        depth: 0,
    };
    for declaration in declarations {
        writer.item(declaration)?;
    }
    Ok(format!("{}\n", writer.text.trim_end()))
}

pub fn write_expression(value: &Expr) -> Result<String, SourceWriteError> {
    expression(value)
}

fn expression(value: &Expr) -> Result<String, SourceWriteError> {
    use ExprKind::*;
    Ok(match &value.kind {
        IntLit(number) => number.to_string(),
        FloatLit { value, .. } => format!("{}f", format_float(*value)?),
        StrLit(text) => quote(text, '"'),
        NameLit(text) => quote(text, '\''),
        BoolLit(value) => {
            if *value {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        NullLit => "NULL".to_owned(),
        DefaultArray(values) => format!(
            "{{ {} }}",
            values
                .iter()
                .map(expression)
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
        DefaultStruct(fields) => format!(
            "({})",
            fields
                .iter()
                .map(|field| Ok(format!(
                    "{} = {}",
                    field.field,
                    default_value(&field.value)?
                )))
                .collect::<Result<Vec<_>, SourceWriteError>>()?
                .join(", ")
        ),
        Ident(name) => name.clone(),
        ThisExpr => "this".to_owned(),
        SuperExpr => "super".to_owned(),
        ParentExpr => "parent".to_owned(),
        VirtualParentExpr => "virtual_parent".to_owned(),
        Member { object, name } => format!("{}.{}", postfix(object)?, name),
        Call { callee, args } => format!(
            "{}({})",
            postfix(callee)?,
            args.iter()
                .map(|argument| match argument {
                    Some(value) => expression(value),
                    None => Ok(String::new()),
                })
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
        Index { array, index } => format!("{}[{}]", postfix(array)?, expression(index)?),
        Unary { op, operand } => format!("({}{})", op, postfix(operand)?),
        Binary { op, left, right } => {
            format!("({} {} {})", expression(left)?, op, expression(right)?)
        }
        Assign { op, target, value } => {
            format!("{} {} {}", expression(target)?, op, expression(value)?)
        }
        Ternary {
            cond,
            then_expr,
            else_expr,
        } => format!(
            "({} ? {} : {})",
            expression(cond)?,
            expression(then_expr)?,
            expression(else_expr)?
        ),
        Cast { type_ref, operand } => {
            format!("({})({})", format_type(type_ref), expression(operand)?)
        }
        New { type_ref, owner } => format!(
            "new {}{}",
            format_type(type_ref),
            match owner {
                Some(value) => format!(" in {}", expression(value)?),
                None => String::new(),
            }
        ),
        Sequence(values) => values
            .iter()
            .map(expression)
            .collect::<Result<Vec<_>, _>>()?
            .join(", "),
        Postfix { op, operand } => format!("({}{})", expression(operand)?, op),
    })
}

fn postfix(value: &Expr) -> Result<String, SourceWriteError> {
    if matches!(
        &value.kind,
        ExprKind::Cast { .. } | ExprKind::New { .. } | ExprKind::Assign { .. }
    ) {
        Ok(format!("({})", expression(value)?))
    } else {
        expression(value)
    }
}

fn default_value(value: &Expr) -> Result<String, SourceWriteError> {
    if let ExprKind::Unary { op, operand } = &value.kind {
        if op == "-"
            && matches!(
                &operand.kind,
                ExprKind::IntLit(_) | ExprKind::FloatLit { .. }
            )
        {
            return Ok(format!("-{}", expression(operand)?));
        }
    }
    expression(value)
}

fn quote(value: &str, delimiter: char) -> String {
    format!(
        "{delimiter}{}{delimiter}",
        value.replace(delimiter, &format!("\\{delimiter}"))
    )
}

/// Match the C# Single.ToString("R", InvariantCulture) output, including
/// expansion of exponent notation and a mandatory decimal point.
pub fn format_float(value: f32) -> Result<String, SourceWriteError> {
    if !value.is_finite() {
        return Err(SourceWriteError(
            "A non-finite float cannot be written as a WitcherScript literal.".into(),
        ));
    }
    let mut text = format!("{value:?}");
    if let Some(exponent_at) = text.find('e').or_else(|| text.find('E')) {
        let exponent: i32 = text[exponent_at + 1..]
            .parse()
            .map_err(|_| SourceWriteError("Invalid float exponent.".into()))?;
        let sign = if text.starts_with('-') { "-" } else { "" };
        let mantissa = &text[sign.len()..exponent_at];
        let dot = mantissa.find('.').unwrap_or(mantissa.len());
        let point = i32::try_from(dot)
            .unwrap_or(i32::MAX)
            .saturating_add(exponent);
        let digits: String = mantissa
            .chars()
            .filter(|character| *character != '.')
            .collect();
        let expanded = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        };
        text = format!("{sign}{expanded}");
    }
    if !text.contains('.') {
        text.push_str(".0");
    }
    Ok(text)
}

struct Writer {
    text: String,
    depth: usize,
}
impl Writer {
    fn line(&mut self, value: &str) {
        self.text.push_str(&" ".repeat(self.depth * 4));
        self.text.push_str(value);
        self.text.push('\n');
    }

    fn item(&mut self, value: &Item) -> Result<(), SourceWriteError> {
        match value {
            Item::ClassItem(value) => self.class(value)?,
            Item::EnumItem(value) => {
                self.line(&format!("enum {}", value.name));
                self.line("{");
                self.depth += 1;
                for (name, number) in &value.members {
                    self.line(&match number {
                        Some(number) => format!("{name} = {number},"),
                        None => format!("{name},"),
                    });
                }
                self.depth -= 1;
                self.line("}");
            }
            Item::FunctionItem(value) => self.function(value)?,
            Item::FieldItem(value) => self.field(value)?,
        }
        self.line("");
        Ok(())
    }

    fn class(&mut self, value: &ClassDecl) -> Result<(), SourceWriteError> {
        let mut declaration = String::new();
        if value.is_import {
            declaration.push_str("import ");
        }
        if value.is_abstract {
            declaration.push_str("abstract ");
        }
        if let Some(machine) = &value.state_machine_of {
            declaration.push_str(&format!("state {} in {}", value.name, machine));
        } else {
            if value.is_state_machine {
                declaration.push_str("statemachine ");
            }
            declaration.push_str(if value.is_struct { "struct " } else { "class " });
            declaration.push_str(&value.name);
        }
        if let Some(parent) = &value.parent {
            declaration.push_str(&format!(" extends {parent}"));
        }
        self.line(&declaration);
        self.line("{");
        self.depth += 1;
        for field in &value.fields {
            self.field(field)?;
        }
        for assignment in &value.defaults {
            self.line(&format!(
                "default {} = {};",
                assignment.field,
                default_value(&assignment.value)?
            ));
        }
        for (key, hint) in &value.hints {
            self.line(&format!("hint {key} = {};", quote(hint, '"')));
        }
        for function in &value.methods {
            self.line("");
            self.function(function)?;
        }
        self.depth -= 1;
        self.line("}");
        Ok(())
    }

    fn annotation(&mut self, annotation: Option<&Annotation>) {
        let Some(annotation) = annotation else {
            return;
        };
        let name = match annotation.kind {
            AnnotationKind::AddField => "addField",
            AnnotationKind::AddMethod => "addMethod",
            AnnotationKind::WrapMethod => "wrapMethod",
            AnnotationKind::ReplaceMethod => "replaceMethod",
        };
        if let Some(class) = annotation
            .class
            .as_deref()
            .filter(|class| !class.is_empty())
        {
            self.line(&format!("@{name}({class})"));
        } else {
            self.line(&format!("@{name}"));
        }
    }

    fn field(&mut self, value: &FieldDecl) -> Result<(), SourceWriteError> {
        self.annotation(value.annotation.as_ref());
        let flags = &value.specifiers;
        let mut modifiers = String::new();
        if flags.is_import {
            modifiers.push_str("import ");
        }
        modifiers.push_str(access(flags.visibility));
        if flags.is_editable {
            modifiers.push_str("editable ");
        }
        if flags.is_saved {
            modifiers.push_str("saved ");
        }
        if flags.is_const && !value.is_binding {
            modifiers.push_str("const ");
        }
        if flags.is_inlined {
            modifiers.push_str("inlined ");
        }
        if value.is_binding && flags.is_optional {
            modifiers.push_str("optional ");
        }
        let initializer = if value.is_binding {
            value.binding.as_ref().map(|binding| {
                if let Some(name) = binding.strip_prefix('$') {
                    name.to_owned()
                } else {
                    quote(binding, '"')
                }
            })
        } else {
            value.initializer.as_ref().map(expression).transpose()?
        };
        let initializer = initializer
            .map(|value| format!(" = {value}"))
            .unwrap_or_default();
        let keyword = if value.is_binding { "autobind" } else { "var" };
        self.line(&format!(
            "{modifiers}{keyword} {} : {}{initializer};",
            value.names.join(", "),
            format_type(&value.type_ref)
        ));
        Ok(())
    }

    fn function(&mut self, value: &FunctionDecl) -> Result<(), SourceWriteError> {
        self.annotation(value.annotation.as_ref());
        let flags = &value.specifiers;
        let inherited = value.annotation.as_ref().is_some_and(|annotation| {
            matches!(
                annotation.kind,
                AnnotationKind::WrapMethod | AnnotationKind::ReplaceMethod
            )
        });
        let mut modifiers = String::new();
        if !inherited {
            if flags.is_import {
                modifiers.push_str("import ");
            }
            modifiers.push_str(access(flags.visibility));
            if flags.is_final {
                modifiers.push_str("final ");
            }
            if flags.is_entry {
                modifiers.push_str("entry ");
            }
            if flags.is_latent {
                modifiers.push_str("latent ");
            }
            if flags.is_exec {
                modifiers.push_str("exec ");
            }
            if flags.is_quest {
                modifiers.push_str("quest ");
            }
            if flags.is_timer {
                modifiers.push_str("timer ");
            }
            if flags.is_story_scene {
                modifiers.push_str("storyscene ");
            }
            if flags.is_cleanup {
                modifiers.push_str("cleanup ");
            }
            if flags.is_reward {
                modifiers.push_str("reward ");
            }
        }
        let parameters = value
            .params
            .iter()
            .map(|parameter| {
                format!(
                    "{}{} : {}",
                    if parameter.is_out { "out " } else { "" },
                    if parameter.is_optional {
                        format!("optional {}", parameter.name)
                    } else {
                        parameter.name.clone()
                    },
                    format_type(&parameter.type_ref)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let return_type = value.return_type.as_ref().filter(|_| !flags.is_event);
        let result = match return_type {
            Some(return_type) => format!(" : {}", format_type(return_type)),
            None => String::new(),
        };
        let keyword = if flags.is_event && !inherited {
            "event"
        } else {
            "function"
        };
        let signature = format!("{modifiers}{keyword} {}({parameters}){result}", value.name);
        match &value.body {
            None => self.line(&format!("{signature};")),
            Some(body) => {
                self.line(&signature);
                self.block(body)?;
            }
        }
        Ok(())
    }

    fn block(&mut self, statements: &[Stmt]) -> Result<(), SourceWriteError> {
        self.line("{");
        self.depth += 1;
        for statement in statements {
            self.statement(statement)?;
        }
        self.depth -= 1;
        self.line("}");
        Ok(())
    }

    fn branch(&mut self, statement: &Stmt) -> Result<(), SourceWriteError> {
        if let StmtKind::BlockStmt(statements) = &statement.kind {
            self.block(statements)
        } else {
            self.block(std::slice::from_ref(statement))
        }
    }

    fn statement(&mut self, statement: &Stmt) -> Result<(), SourceWriteError> {
        match &statement.kind {
            StmtKind::VarStmt(value) => self.field(value)?,
            StmtKind::ExprStmt(value) => self.line(&format!("{};", expression(value)?)),
            StmtKind::IfStmt {
                cond,
                then_branch,
                else_branch,
            } => {
                self.line(&format!("if ({})", expression(cond)?));
                self.branch(then_branch)?;
                if let Some(otherwise) = else_branch {
                    self.line("else");
                    self.branch(otherwise)?;
                }
            }
            StmtKind::WhileStmt { cond, body } => {
                self.line(&format!("while ({})", expression(cond)?));
                self.branch(body)?;
            }
            StmtKind::DoWhileStmt { body, cond } => {
                self.line("do");
                self.branch(body)?;
                self.line(&format!("while ({});", expression(cond)?));
            }
            StmtKind::ForStmt {
                init,
                cond,
                step,
                body,
            } => {
                let init = init
                    .as_ref()
                    .map(expression)
                    .transpose()?
                    .unwrap_or_default();
                let cond = cond
                    .as_ref()
                    .map(expression)
                    .transpose()?
                    .unwrap_or_default();
                let step = step
                    .as_ref()
                    .map(expression)
                    .transpose()?
                    .unwrap_or_default();
                self.line(&format!("for ({init}; {cond}; {step})"));
                self.branch(body)?;
            }
            StmtKind::SwitchStmt { value, items } => {
                self.line(&format!("switch ({})", expression(value)?));
                self.line("{");
                self.depth += 1;
                for item in items {
                    match item {
                        SwitchItem::CaseItem(value) => {
                            self.line(&format!("case {}:", expression(value)?))
                        }
                        SwitchItem::DefaultItem => self.line("default:"),
                        SwitchItem::StmtItem(statement) => {
                            self.depth += 1;
                            self.statement(statement)?;
                            self.depth -= 1;
                        }
                    }
                }
                if matches!(
                    items.last(),
                    Some(SwitchItem::CaseItem(_) | SwitchItem::DefaultItem)
                ) {
                    self.depth += 1;
                    self.line("break;");
                    self.depth -= 1;
                }
                self.depth -= 1;
                self.line("}");
            }
            StmtKind::ReturnStmt(value) => self.line(&format!(
                "return{};",
                value
                    .as_ref()
                    .map(|value| expression(value).map(|value| format!(" {value}")))
                    .transpose()?
                    .unwrap_or_default()
            )),
            StmtKind::DeleteStmt(value) => self.line(&format!("delete {};", expression(value)?)),
            StmtKind::BreakStmt => self.line("break;"),
            StmtKind::ContinueStmt => self.line("continue;"),
            StmtKind::BlockStmt(statements) => self.block(statements)?,
            StmtKind::EmptyStmt => self.line(";"),
        }
        Ok(())
    }
}

fn access(value: Visibility) -> &'static str {
    match value {
        Visibility::Public => "public ",
        Visibility::Private => "private ",
        Visibility::Protected => "protected ",
        Visibility::Default => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{EnumDecl, FunctionSpecifiers, Param};

    #[test]
    fn writes_simple_declarations_with_canonical_indentation() {
        let declarations = vec![Item::EnumItem(EnumDecl {
            name: "E".into(),
            members: vec![("A".into(), None), ("B".into(), Some(4))],
            lines: vec![],
        })];
        assert_eq!(
            write_source(&declarations).unwrap(),
            "enum E\n{\n    A,\n    B = 4,\n}\n"
        );
    }

    #[test]
    fn writes_function_parameters_and_empty_body() {
        let function = FunctionDecl {
            name: "Run".into(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![Param {
                name: "value".into(),
                type_ref: TypeRef::new("int"),
                is_out: true,
                is_optional: false,
            }],
            return_type: None,
            body: Some(vec![]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let declarations = vec![Item::FunctionItem(function)];
        assert_eq!(
            write_source(&declarations).unwrap(),
            "function Run(out value : int)\n{\n}\n"
        );
    }

    #[test]
    fn formats_exponents_without_changing_float_value() {
        let text = format_float(1.0e-8).unwrap();
        assert!(text.contains('.'));
        assert_eq!(text.parse::<f32>().unwrap().to_bits(), 1.0e-8_f32.to_bits());
    }
}
