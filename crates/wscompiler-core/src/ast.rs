//! Shared WitcherScript syntax tree for source compilation and blob recovery.
//!
//! Recursive AST edges are boxed to make ownership explicit in Rust. The
//! declaration and expression variants mirror `Standalone/Ast.cs`.

use crate::script_blob::ScriptDefault;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct TypeRef {
    pub name: String,
    pub args: Vec<TypeRef>,
}

impl TypeRef {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            args: Vec::new(),
        }
    }

    pub fn with_args(name: impl Into<String>, args: Vec<TypeRef>) -> Self {
        Self {
            name: name.into(),
            args,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value", rename_all = "PascalCase")]
pub enum Visibility {
    #[default]
    Default,
    Public,
    Protected,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value", rename_all = "PascalCase")]
pub enum AnnotationKind {
    AddField,
    AddMethod,
    WrapMethod,
    ReplaceMethod,
}

/// Annotation identity intentionally ignores the diagnostic line number,
/// matching the custom equality implementation in the C# record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Annotation {
    pub kind: AnnotationKind,
    pub class: Option<String>,
    pub line: i32,
}

impl Annotation {
    pub fn new(kind: AnnotationKind, class: Option<String>, line: i32) -> Self {
        Self { kind, class, line }
    }
}

impl PartialEq for Annotation {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.class == other.class
    }
}

impl Eq for Annotation {}

impl Hash for Annotation {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
        self.class.hash(state);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FieldSpecifiers {
    pub visibility: Visibility,
    pub is_import: bool,
    pub is_editable: bool,
    pub is_saved: bool,
    pub is_const: bool,
    pub is_inlined: bool,
    pub is_optional: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FieldDecl {
    pub names: Vec<String>,
    pub type_ref: TypeRef,
    pub specifiers: FieldSpecifiers,
    pub annotation: Option<Annotation>,
    pub initializer: Option<Expr>,
    pub line: i32,
    pub is_binding: bool,
    /// Autobind target: `single` or a component name.
    pub binding: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FunctionSpecifiers {
    pub visibility: Visibility,
    pub is_import: bool,
    pub is_final: bool,
    pub is_latent: bool,
    pub is_entry: bool,
    pub is_event: bool,
    pub is_timer: bool,
    pub is_exec: bool,
    pub is_quest: bool,
    pub is_story_scene: bool,
    pub is_reward: bool,
    pub is_cleanup: bool,
}

impl FunctionSpecifiers {
    pub fn copy(&self) -> Self {
        self.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Param {
    pub name: String,
    pub type_ref: TypeRef,
    pub is_out: bool,
    pub is_optional: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FunctionDecl {
    pub name: String,
    pub specifiers: FunctionSpecifiers,
    pub params: Vec<Param>,
    pub return_type: Option<TypeRef>,
    pub body: Option<Vec<Stmt>>,
    pub annotation: Option<Annotation>,
    pub compiled_flags: Option<i32>,
    pub line: i32,
    pub uses_wrapped_method: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DefaultAssignment {
    pub field: String,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ClassDecl {
    pub name: String,
    pub line: i32,
    pub has_auto_state_default: bool,
    pub parent: Option<String>,
    pub state_machine_of: Option<String>,
    pub is_import: bool,
    pub is_abstract: bool,
    pub is_state_machine: bool,
    pub is_struct: bool,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<FunctionDecl>,
    pub defaults: Vec<DefaultAssignment>,
    /// Insertion-ordered to preserve the .NET dictionary's observable order.
    pub hints: Vec<(String, String)>,
    pub binary_defaults: Vec<ScriptDefault>,
    pub requires_binary_defaults: bool,
}

impl Default for ClassDecl {
    fn default() -> Self {
        Self {
            name: String::new(),
            line: 0,
            has_auto_state_default: false,
            parent: None,
            state_machine_of: None,
            is_import: false,
            is_abstract: false,
            is_state_machine: false,
            is_struct: false,
            fields: Vec::new(),
            methods: Vec::new(),
            defaults: Vec::new(),
            hints: Vec::new(),
            binary_defaults: Vec::new(),
            requires_binary_defaults: false,
        }
    }
}

impl ClassDecl {
    pub fn hint(&self, key: &str) -> Option<&str> {
        self.hints
            .iter()
            .find(|(candidate, _)| candidate.as_str() == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn set_hint(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if let Some(index) = self
            .hints
            .iter()
            .position(|(candidate, _)| candidate == &key)
        {
            self.hints[index].1 = value;
        } else {
            self.hints.push((key, value));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct EnumDecl {
    pub name: String,
    pub members: Vec<(String, Option<i64>)>,
    pub lines: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value", rename_all = "PascalCase")]
pub enum Item {
    ClassItem(ClassDecl),
    EnumItem(EnumDecl),
    FunctionItem(FunctionDecl),
    FieldItem(FieldDecl),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SourceFile {
    pub path: String,
    pub items: Vec<Item>,
}

impl SourceFile {
    pub fn new(path: impl Into<String>, items: Vec<Item>) -> Self {
        Self {
            path: path.into(),
            items,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value", rename_all = "PascalCase")]
pub enum StmtKind {
    VarStmt(FieldDecl),
    ExprStmt(Expr),
    IfStmt {
        cond: Expr,
        then_branch: Box<Stmt>,
        else_branch: Option<Box<Stmt>>,
    },
    WhileStmt {
        cond: Expr,
        body: Box<Stmt>,
    },
    DoWhileStmt {
        body: Box<Stmt>,
        cond: Expr,
    },
    ForStmt {
        init: Option<Expr>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
    },
    SwitchStmt {
        value: Expr,
        items: Vec<SwitchItem>,
    },
    BreakStmt,
    ContinueStmt,
    ReturnStmt(Option<Expr>),
    DeleteStmt(Expr),
    BlockStmt(Vec<Stmt>),
    EmptyStmt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value", rename_all = "PascalCase")]
pub enum SwitchItem {
    CaseItem(Expr),
    DefaultItem,
    StmtItem(Stmt),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Expr {
    pub kind: ExprKind,
    pub line: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value", rename_all = "PascalCase")]
pub enum ExprKind {
    IntLit(i64),
    FloatLit {
        #[serde(with = "serde_f32")]
        value: f32,
        text: String,
    },
    StrLit(String),
    NameLit(String),
    BoolLit(bool),
    NullLit,
    DefaultArray(Vec<Expr>),
    DefaultStruct(Vec<DefaultAssignment>),
    Ident(String),
    ThisExpr,
    SuperExpr,
    ParentExpr,
    VirtualParentExpr,
    Member {
        object: Box<Expr>,
        name: String,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Option<Expr>>,
    },
    Index {
        array: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: String,
        operand: Box<Expr>,
    },
    Binary {
        op: String,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Assign {
        op: String,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Cast {
        type_ref: TypeRef,
        operand: Box<Expr>,
    },
    New {
        type_ref: TypeRef,
        owner: Option<Box<Expr>>,
    },
    Sequence(Vec<Expr>),
    Postfix {
        op: String,
        operand: Box<Expr>,
    },
}


mod serde_f32 {
    use serde::de::{Error, Visitor};
    use serde::{Deserializer, Serializer};
    use std::fmt;

    pub fn serialize<S>(value: &f32, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if value.is_nan() {
            serializer.serialize_str("NaN")
        } else if *value == f32::INFINITY {
            serializer.serialize_str("Infinity")
        } else if *value == f32::NEG_INFINITY {
            serializer.serialize_str("-Infinity")
        } else {
            serializer.serialize_f32(*value)
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<f32, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct FloatVisitor;
        impl<'de> Visitor<'de> for FloatVisitor {
            type Value = f32;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a finite float or a named IEEE-754 value")
            }

            fn visit_f32<E: Error>(self, value: f32) -> Result<Self::Value, E> {
                Ok(value)
            }

            fn visit_f64<E: Error>(self, value: f64) -> Result<Self::Value, E> {
                Ok(value as f32)
            }

            fn visit_i64<E: Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(value as f32)
            }

            fn visit_u64<E: Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(value as f32)
            }

            fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
                match value {
                    "NaN" => Ok(f32::NAN),
                    "Infinity" => Ok(f32::INFINITY),
                    "-Infinity" => Ok(f32::NEG_INFINITY),
                    _ => value.parse::<f32>().map_err(E::custom),
                }
            }
        }
        deserializer.deserialize_any(FloatVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_identity_ignores_diagnostic_line() {
        let first = Annotation::new(AnnotationKind::AddMethod, Some("Player".to_owned()), 12);
        let second = Annotation::new(AnnotationKind::AddMethod, Some("Player".to_owned()), 99);
        assert_eq!(first, second);
    }

    #[test]
    fn class_hints_keep_insertion_order_and_replace_in_place() {
        let mut class = ClassDecl::default();
        class.set_hint("first", "1");
        class.set_hint("second", "2");
        class.set_hint("first", "updated");
        assert_eq!(
            class.hints,
            vec![
                ("first".to_owned(), "updated".to_owned()),
                ("second".to_owned(), "2".to_owned())
            ]
        );
        assert_eq!(class.hint("first"), Some("updated"));
    }
}
