//! Default-value conversion and validation ported from `Standalone/DefaultValues.cs`.

use crate::ast::{Expr, ExprKind, Item, SourceFile};
use crate::compile_problem::CompileProblem;
use crate::script_blob::ScriptDefaultNode;
use crate::symbols::{CompileException, Symbols, Ty, TyKind};

pub struct DefaultValues;

impl DefaultValues {
    /// Convert a parsed default expression into the recursive blob default-node form.
    /// Unsupported expressions return the same compiler exception as the C# converter,
    /// unless a caller supplies the original fallback formatter.
    pub fn to_node(
        value: &Expr,
        unsupported: Option<&dyn Fn(&Expr) -> String>,
    ) -> Result<ScriptDefaultNode, CompileException> {
        match &value.kind {
            ExprKind::DefaultArray(values) => Ok(ScriptDefaultNode {
                key: String::new(),
                value: String::new(),
                children: values
                    .iter()
                    .map(|child| Self::to_node(child, unsupported))
                    .collect::<Result<Vec<_>, _>>()?,
            }),
            ExprKind::DefaultStruct(fields) => Ok(ScriptDefaultNode {
                key: String::new(),
                value: String::new(),
                children: fields
                    .iter()
                    .map(|field| {
                        let mut node = Self::to_node(&field.value, unsupported)?;
                        node.key = field.field.clone();
                        Ok(node)
                    })
                    .collect::<Result<Vec<_>, CompileException>>()?,
            }),
            _ => Ok(ScriptDefaultNode {
                key: String::new(),
                value: scalar_text(value, unsupported)?,
                children: Vec::new(),
            }),
        }
    }

    /// Validate class defaults using REDkit-compatible numeric-prefix and Boolean rules.
    pub fn check(
        symbols: &Symbols,
        files: &[SourceFile],
    ) -> (Vec<CompileProblem>, Vec<CompileProblem>) {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();

        for file in files {
            for item in &file.items {
                let Item::ClassItem(decl) = item else {
                    continue;
                };
                let class_key = Symbols::class_key(decl);
                for default in &decl.defaults {
                    // autoState selects the initial state; it has no field declaration.
                    if default.field == "autoState" {
                        continue;
                    }
                    let line = default.value.line.max(1);
                    let Some(field) = symbols.find_field(&class_key, &default.field) else {
                        // Native RTTI can omit some fields, so only script-known classes error.
                        if symbols.classes.contains_key(&class_key) {
                            errors.push(problem(
                                file,
                                line,
                                format!(
                                    "Property '{}' does not exist in '{}'",
                                    default.field, decl.name
                                ),
                            ));
                        }
                        continue;
                    };
                    check_value(
                        symbols,
                        file,
                        &field.ty,
                        &default.value,
                        line,
                        &mut errors,
                        &mut warnings,
                    );
                }
            }
        }
        (errors, warnings)
    }

    /// Warn when a state machine has no `autoState` default in itself or its ancestors.
    pub fn auto_states(
        symbols: &Symbols,
        checked_files: &[SourceFile],
        all_files: &[SourceFile],
    ) -> Vec<CompileProblem> {
        let mut declarations = std::collections::HashMap::<String, &crate::ast::ClassDecl>::new();
        for file in checked_files.iter().chain(all_files.iter()) {
            for item in &file.items {
                if let Item::ClassItem(decl) = item {
                    declarations.entry(Symbols::class_key(decl)).or_insert(decl);
                }
            }
        }

        let has_auto_state = |start: Option<String>| {
            let mut current = start;
            for _depth in 0..=64 {
                let Some(key) = current else { return false };
                let Some(decl) = declarations.get(&key) else {
                    return false;
                };
                if decl.has_auto_state_default
                    || decl.defaults.iter().any(|value| value.field == "autoState")
                {
                    return true;
                }
                current = symbols
                    .classes
                    .get(&key)
                    .and_then(|class| class.parent.clone());
            }
            false
        };

        let mut warnings = Vec::new();
        for file in checked_files {
            for item in &file.items {
                if let Item::ClassItem(decl) = item {
                    if decl.is_state_machine && !has_auto_state(Some(Symbols::class_key(decl))) {
                        warnings.push(problem(
                            file,
                            decl.line.max(1),
                            format!("State machine '{}' has no autostate.", decl.name),
                        ));
                    }
                }
            }
        }
        warnings
    }
}

fn scalar_text(
    expression: &Expr,
    unsupported: Option<&dyn Fn(&Expr) -> String>,
) -> Result<String, CompileException> {
    let value = match &expression.kind {
        ExprKind::IntLit(value) => value.to_string(),
        ExprKind::FloatLit { text, .. } => text.clone(),
        ExprKind::StrLit(value) | ExprKind::NameLit(value) => value.clone(),
        ExprKind::BoolLit(value) => {
            if *value {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        ExprKind::Ident(name) => name.clone(),
        ExprKind::NullLit => "NULL".to_owned(),
        ExprKind::Unary { op, operand } if op == "-" => {
            if let ExprKind::FloatLit { value, .. } = &operand.kind {
                return Ok(format_f32_roundtrip(-*value));
            }
            return Ok(format!("-{}", scalar_text(operand, unsupported)?));
        }
        _ => {
            if let Some(formatter) = unsupported {
                return Ok(formatter(expression));
            }
            return Err(CompileException::at_line(
                "this default value isn't supported",
                expression.line,
            ));
        }
    };
    Ok(value)
}

/// Format a finite `f32` using the shortest round-trip digits and the
/// exponent thresholds used by .NET's invariant `Single.ToString("R")`.
/// Rust's `Display` and .NET's round-trip format choose different fixed vs.
/// scientific notation ranges, so the notation is normalized explicitly.
fn format_f32_roundtrip(value: f32) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return (if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
        .to_owned();
    }
    if value == 0.0 {
        return (if value.is_sign_negative() { "-0" } else { "0" }).to_owned();
    }

    let negative = value.is_sign_negative();
    let raw = value.abs().to_string();
    let (mantissa, explicit_exponent) = if let Some(index) = raw.find('e').or_else(|| raw.find('E'))
    {
        let exponent = raw[index + 1..].parse::<i32>().unwrap_or(0);
        (&raw[..index], exponent)
    } else {
        (raw.as_str(), 0)
    };
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits = format!("{integer}{fraction}");
    let mut decimal_position = integer.len() as i32 + explicit_exponent;
    let leading_zeroes = digits.bytes().take_while(|byte| *byte == b'0').count();
    digits.drain(..leading_zeroes);
    decimal_position -= leading_zeroes as i32;
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }

    let exponent = decimal_position - 1;
    let body = if exponent < -4 || exponent >= 7 {
        let mut scientific = String::new();
        scientific.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            scientific.push('.');
            scientific.push_str(&digits[1..]);
        }
        scientific.push('E');
        if exponent >= 0 {
            scientific.push('+');
        } else {
            scientific.push('-');
        }
        scientific.push_str(&format!("{:02}", exponent.abs()));
        scientific
    } else if decimal_position <= 0 {
        format!("0.{}{}", "0".repeat((-decimal_position) as usize), digits)
    } else if decimal_position as usize >= digits.len() {
        format!(
            "{}{}",
            digits,
            "0".repeat(decimal_position as usize - digits.len())
        )
    } else {
        let split = decimal_position as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    };
    if negative {
        format!("-{body}")
    } else {
        body
    }
}

fn text(kind: &ExprKind) -> Option<String> {
    match kind {
        ExprKind::IntLit(value) => Some(value.to_string()),
        ExprKind::FloatLit { text, .. } => Some(text.clone()),
        ExprKind::StrLit(value) | ExprKind::NameLit(value) => Some(value.clone()),
        ExprKind::BoolLit(value) => Some(if *value {
            "true".to_owned()
        } else {
            "false".to_owned()
        }),
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::Unary { op, operand } if op == "-" => {
            text(&operand.kind).map(|value| format!("-{value}"))
        }
        ExprKind::NullLit => Some("NULL".to_owned()),
        _ => None,
    }
}

fn check_value(
    symbols: &Symbols,
    file: &SourceFile,
    ty: &Ty,
    value: &Expr,
    outer_line: i32,
    errors: &mut Vec<CompileProblem>,
    warnings: &mut Vec<CompileProblem>,
) {
    if let ExprKind::DefaultStruct(fields) = &value.kind {
        if ty.kind != TyKind::Struct {
            errors.push(problem(
                file,
                value.line,
                format!("'{ty}' is not a struct."),
            ));
            return;
        }
        for member in fields {
            if let Some(child) = symbols.find_field(&ty.name, &member.field) {
                check_value(
                    symbols,
                    file,
                    &child.ty,
                    &member.value,
                    outer_line,
                    errors,
                    warnings,
                );
            } else {
                errors.push(problem(
                    file,
                    member.value.line,
                    format!(
                        "Property '{}' does not exist in '{}'",
                        member.field, ty.name
                    ),
                ));
            }
        }
        return;
    }

    if let ExprKind::DefaultArray(values) = &value.kind {
        if ty.kind != TyKind::Array {
            errors.push(problem(file, outer_line, "Unable to parse value"));
        } else if let Some(element) = ty.element.as_deref() {
            for child in values {
                check_value(symbols, file, element, child, outer_line, errors, warnings);
            }
        }
        return;
    }

    let Some(value_text) = text(&value.kind) else {
        return;
    };
    if ty.is_class() && matches!(&value.kind, ExprKind::NullLit) {
        errors.push(problem(file, outer_line, "Unknown class 'NULL'"));
    } else if let Some(message) = value_problem(symbols, ty, &value_text) {
        errors.push(problem(
            file,
            outer_line,
            format!("Unable to parse value: {message}"),
        ));
    } else if ty.kind == TyKind::Bool
        && !is_number(&value_text)
        && !value_text.eq_ignore_ascii_case("true")
        && !value_text.eq_ignore_ascii_case("false")
    {
        warnings.push(problem(
            file,
            outer_line,
            format!("'{value_text}' isn't true or false. wcc_lite takes it, as it reads only how a bool's value starts, but it's likely a typo."),
        ));
    }
}

fn value_problem(symbols: &Symbols, ty: &Ty, value: &str) -> Option<String> {
    match ty.kind {
        TyKind::Enum => symbols.enums.get(&ty.name).and_then(|enumeration| {
            enumeration
                .value_of(value)
                .is_none()
                .then(|| format!("{} has no '{}'.", ty.name, value))
        }),
        TyKind::Int | TyKind::Byte | TyKind::Float if !is_number(value) => {
            Some(format!("'{value}' isn't a number."))
        }
        TyKind::Bool
            if !is_number(value)
                && !value.to_ascii_lowercase().starts_with("true")
                && !value.to_ascii_lowercase().starts_with("false") =>
        {
            Some(format!("'{value}' isn't true or false."))
        }
        _ => None,
    }
}

/// REDkit accepts numeric prefixes (for example `5x`) rather than requiring a full parse.
fn is_number(value: &str) -> bool {
    let mut chars = value.trim_start().chars();
    let mut first = chars.next();
    if matches!(first, Some('-' | '+')) {
        first = chars.next();
    }
    if first == Some('.') {
        first = chars.next();
    }
    first.is_some_and(|character| character.is_ascii_digit())
}

fn problem(file: &SourceFile, line: i32, message: impl Into<String>) -> CompileProblem {
    CompileProblem::new(Some(file.path.clone()), line, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{ClassDecl, DefaultAssignment, Visibility};
    use crate::symbols::{ClassInfo, FieldInfo};

    fn expr(kind: ExprKind, line: i32) -> Expr {
        Expr { kind, line }
    }

    #[test]
    fn converts_nested_array_and_struct_defaults() {
        let value = expr(
            ExprKind::DefaultStruct(vec![DefaultAssignment {
                field: "values".into(),
                value: expr(
                    ExprKind::DefaultArray(vec![
                        expr(ExprKind::IntLit(1), 2),
                        expr(ExprKind::IntLit(2), 3),
                    ]),
                    2,
                ),
            }]),
            1,
        );
        let node = DefaultValues::to_node(&value, None).unwrap();
        assert_eq!(node.key, "");
        assert_eq!(node.children[0].key, "values");
        assert_eq!(
            node.children[0]
                .children
                .iter()
                .map(|item| item.value.as_str())
                .collect::<Vec<_>>(),
            vec!["1", "2"]
        );
    }

    #[test]
    fn unsupported_default_uses_expression_line_and_callback_when_supplied() {
        let value = expr(ExprKind::ThisExpr, 42);
        assert_eq!(DefaultValues::to_node(&value, None).unwrap_err().line, 42);
        let fallback = |_expression: &Expr| "fallback".to_owned();
        let node = DefaultValues::to_node(&value, Some(&fallback)).unwrap();
        assert_eq!(node.value, "fallback");
    }

    #[test]
    fn accepts_numeric_prefixes_and_warns_for_noncanonical_boolean_text() {
        let mut symbols = Symbols::default();
        let mut info = ClassInfo::new("Player".into(), "Player".into(), None, false, 0);
        info.fields.insert(
            "health",
            FieldInfo {
                name: "health".into(),
                ty: Ty::int(),
                owner: "Player".into(),
                is_bindable: false,
                is_import: false,
                is_const: false,
                visibility: Visibility::Default,
            },
        );
        info.fields.insert(
            "enabled",
            FieldInfo {
                name: "enabled".into(),
                ty: Ty::bool(),
                owner: "Player".into(),
                is_bindable: false,
                is_import: false,
                is_const: false,
                visibility: Visibility::Default,
            },
        );
        symbols.classes.insert("Player", info);
        let decl = ClassDecl {
            name: "Player".into(),
            defaults: vec![
                DefaultAssignment {
                    field: "health".into(),
                    value: expr(ExprKind::StrLit("5x".into()), 8),
                },
                DefaultAssignment {
                    field: "enabled".into(),
                    value: expr(ExprKind::StrLit("trueish".into()), 9),
                },
            ],
            ..ClassDecl::default()
        };
        let files = [SourceFile::new("player.ws", vec![Item::ClassItem(decl)])];
        let (errors, warnings) = DefaultValues::check(&symbols, &files);
        assert!(errors.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].text.contains("trueish"));
    }

    #[test]
    fn negative_float_defaults_use_dotnet_roundtrip_notation() {
        assert_eq!(format_f32_roundtrip(-1.25), "-1.25");
        assert_eq!(format_f32_roundtrip(1.0e7), "1E+07");
        assert_eq!(format_f32_roundtrip(1.0e-5), "1E-05");
        assert_eq!(format_f32_roundtrip(1.0e-4), "0.0001");
        assert_eq!(format_f32_roundtrip(-0.0), "-0");
    }

    #[test]
    fn auto_state_can_be_inherited_from_parent_declaration() {
        let parent = ClassDecl {
            name: "BaseStateMachine".into(),
            has_auto_state_default: true,
            ..ClassDecl::default()
        };
        let child = ClassDecl {
            name: "PlayerStates".into(),
            is_state_machine: true,
            parent: Some("BaseStateMachine".into()),
            ..ClassDecl::default()
        };
        let files = [
            SourceFile::new("states.ws", vec![Item::ClassItem(child)]),
            SourceFile::new("base.ws", vec![Item::ClassItem(parent)]),
        ];
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "PlayerStates",
            ClassInfo::new(
                "PlayerStates".into(),
                "PlayerStates".into(),
                Some("BaseStateMachine".into()),
                false,
                0,
            ),
        );
        symbols.classes.insert(
            "BaseStateMachine",
            ClassInfo::new(
                "BaseStateMachine".into(),
                "BaseStateMachine".into(),
                None,
                false,
                1,
            ),
        );
        assert!(DefaultValues::auto_states(&symbols, &files[..1], &files).is_empty());
    }
}
