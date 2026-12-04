//! WitcherScript recursive-descent parser ported from
//! `src/WSCompiler.Core/Standalone/Parser.cs`.
//!
//! The parser deliberately preserves the source parser's declaration rules,
//! permissive reference mode, diagnostic wording, AST line-selection rules,
//! and body-skipping behavior. It is not a generalized WitcherScript parser.

use crate::ast::{
    Annotation, AnnotationKind, ClassDecl, DefaultAssignment, EnumDecl, Expr, ExprKind, FieldDecl,
    FieldSpecifiers, FunctionDecl, FunctionSpecifiers, Item, Param, Stmt, StmtKind, SwitchItem,
    TypeRef, Visibility,
};
use crate::lexer::{tokenize, ScriptSyntaxException, TokKind, Token};

const ASSIGN_OPS: &[&str] = &["=", "+=", "-=", "*=", "/=", "&=", "|="];
const BINARY_LEVELS: &[&[&str]] = &[
    &["||"],
    &["&&"],
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<", "<=", ">", ">="],
    &["+", "-"],
    &["*", "/", "%"],
];

/// Recursive-descent parser for WitcherScript source.
#[derive(Debug, Clone)]
pub struct Parser {
    tokens: Vec<Token>,
    skip_bodies: bool,
    dependency_inspection: bool,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>, skip_bodies: bool, dependency_inspection: bool) -> Self {
        debug_assert!(!tokens.is_empty(), "the lexer always emits an EOF token");
        Self {
            tokens,
            skip_bodies,
            dependency_inspection,
            pos: 0,
        }
    }

    /// Parse a source file. When `skip_bodies` is true, function bodies and
    /// class defaults are skipped while declarations are retained.
    pub fn parse_source(
        source: &str,
        skip_bodies: bool,
    ) -> Result<Vec<Item>, ScriptSyntaxException> {
        let tokens = tokenize(source, skip_bodies)?;
        let mut parser = Self::new(tokens, skip_bodies, false);
        parser.items()
    }

    /// Parse declarations for dependency planning. This mode uses strict
    /// lexing but tolerates a missing field semicolon when the next
    /// declaration begins on a later source line.
    pub fn inspect_dependencies(source: &str) -> Result<Vec<Item>, ScriptSyntaxException> {
        let tokens = tokenize(source, false)?;
        let mut parser = Self::new(tokens, false, true);
        parser.items()
    }

    fn cur(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek_at(&self, offset: usize) -> &Token {
        let index = self
            .pos
            .saturating_add(offset)
            .min(self.tokens.len().saturating_sub(1));
        &self.tokens[index]
    }

    fn prev_line(&self) -> i32 {
        self.tokens[self.pos.saturating_sub(1)].line
    }

    fn advance(&mut self) -> Token {
        let token = self.cur().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        token
    }

    fn error(&self, message: impl AsRef<str>) -> ScriptSyntaxException {
        let found = if self.cur().kind == TokKind::Eof {
            "end of file"
        } else {
            self.cur().text.as_str()
        };
        ScriptSyntaxException {
            message: format!("{}, found '{found}'", message.as_ref()),
            line: self.cur().line,
        }
    }

    fn is_punct(&self, punct: &str) -> bool {
        self.cur().kind == TokKind::Punct && self.cur().text == punct
    }

    fn is_keyword(&self, keyword: &str) -> bool {
        self.cur().kind == TokKind::Ident && self.cur().text == keyword
    }

    fn eat_punct(&mut self, punct: &str) -> bool {
        if !self.is_punct(punct) {
            return false;
        }
        self.advance();
        true
    }

    fn eat_keyword(&mut self, keyword: &str) -> bool {
        if !self.is_keyword(keyword) {
            return false;
        }
        self.advance();
        true
    }

    fn expect_punct(&mut self, punct: &str) -> Result<(), ScriptSyntaxException> {
        if self.eat_punct(punct) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{punct}'")))
        }
    }

    fn identifier(&mut self) -> Result<String, ScriptSyntaxException> {
        if self.cur().kind != TokKind::Ident {
            return Err(self.error("expected a name"));
        }
        Ok(self.advance().text)
    }

    fn items(&mut self) -> Result<Vec<Item>, ScriptSyntaxException> {
        let mut items = Vec::new();
        while self.cur().kind != TokKind::Eof {
            if self.eat_punct(";") {
                continue;
            }
            items.push(self.parse_item()?);
        }
        Ok(items)
    }

    fn parse_annotation(&mut self) -> Result<Option<Annotation>, ScriptSyntaxException> {
        let line = self.cur().line;
        if !self.eat_punct("@") {
            return Ok(None);
        }
        let name = self.identifier()?;
        let kind = match name.as_str() {
            "addField" => AnnotationKind::AddField,
            "addMethod" => AnnotationKind::AddMethod,
            "wrapMethod" => AnnotationKind::WrapMethod,
            "replaceMethod" => AnnotationKind::ReplaceMethod,
            _ => return Err(self.error(format!("unknown annotation @{name}"))),
        };
        let mut class = None;
        if self.eat_punct("(") {
            if !self.is_punct(")") {
                // Global annotations also accept the legacy empty-parentheses spelling.
                class = Some(self.identifier()?);
            }
            self.expect_punct(")")?;
        }
        Ok(Some(Annotation::new(kind, class, line)))
    }

    fn parse_item(&mut self) -> Result<Item, ScriptSyntaxException> {
        let annotation = self.parse_annotation()?;
        if !self.skip_bodies
            && !self.dependency_inspection
            && matches!(
                annotation.as_ref().map(|value| value.kind),
                Some(AnnotationKind::ReplaceMethod | AnnotationKind::WrapMethod)
            )
            && !(self.cur().kind == TokKind::Ident && self.cur().text == "function")
        {
            let unexpected = if self.cur().kind == TokKind::Ident {
                format!("TOKEN_{}", self.cur().text.to_uppercase())
            } else {
                format!("'{}'", self.cur().text)
            };
            return Err(ScriptSyntaxException {
                message: format!(
                    "syntax error, unexpected {unexpected}, expecting TOKEN_FUNCTION, near '{}'",
                    self.cur().text
                ),
                line: self.cur().line,
            });
        }

        let mut class = ClassDecl::default();
        let mut function = FunctionSpecifiers::default();
        let mut field = FieldSpecifiers::default();

        loop {
            if self.cur().kind != TokKind::Ident {
                return Err(self.error("expected a declaration"));
            }
            if class.line == 0 {
                class.line = self.cur().line;
            }
            let word = self.cur().text.clone();
            match word.as_str() {
                "import" => {
                    class.is_import = true;
                    function.is_import = true;
                    field.is_import = true;
                }
                "abstract" => class.is_abstract = true,
                "statemachine" => class.is_state_machine = true,
                "class" => {
                    self.advance();
                    let name = self.identifier()?;
                    return Ok(Item::ClassItem(self.class_body(class, name)?));
                }
                "struct" => {
                    self.advance();
                    class.is_struct = true;
                    let name = self.identifier()?;
                    return Ok(Item::ClassItem(self.class_body(class, name)?));
                }
                "state" => {
                    self.advance();
                    return Ok(Item::ClassItem(self.parse_state(class)?));
                }
                "enum" => {
                    self.advance();
                    return Ok(Item::EnumItem(self.parse_enum()?));
                }
                "var" => {
                    let mut declaration = self.parse_field(field)?;
                    declaration.annotation = annotation;
                    return Ok(Item::FieldItem(declaration));
                }
                _ => {
                    if Self::apply_specifier(&word, &mut function, &mut field) {
                        // Continue consuming declaration specifiers.
                    } else if word == "function" || word == "event" {
                        let mut declaration = self.parse_function(function)?;
                        declaration.annotation = annotation;
                        return Ok(Item::FunctionItem(declaration));
                    } else {
                        return Err(self.error("expected a declaration"));
                    }
                }
            }
            self.advance();
        }
    }

    fn parse_state(&mut self, mut class: ClassDecl) -> Result<ClassDecl, ScriptSyntaxException> {
        let name = self.identifier()?;
        if !self.eat_keyword("in") {
            return Err(self.error("expected 'in'"));
        }
        class.state_machine_of = Some(self.identifier()?);
        self.class_body(class, name)
    }

    fn class_body(
        &mut self,
        mut class: ClassDecl,
        name: String,
    ) -> Result<ClassDecl, ScriptSyntaxException> {
        class.name = name;
        if self.eat_keyword("extends") {
            class.parent = Some(self.identifier()?);
        }
        self.expect_punct("{")?;
        while !self.eat_punct("}") {
            if self.cur().kind == TokKind::Eof {
                return Err(self.error("expected '}'"));
            }
            if self.eat_punct(";") {
                continue;
            }
            self.member(&mut class)?;
        }
        Ok(class)
    }

    fn member(&mut self, class: &mut ClassDecl) -> Result<(), ScriptSyntaxException> {
        let mut function = FunctionSpecifiers::default();
        let mut field = FieldSpecifiers::default();
        loop {
            if self.cur().kind != TokKind::Ident {
                return Err(self.error("expected a member"));
            }
            let word = self.cur().text.clone();
            match word.as_str() {
                "import" => {
                    function.is_import = true;
                    field.is_import = true;
                }
                "var" => {
                    class.fields.push(self.parse_field(field)?);
                    return Ok(());
                }
                "autobind" => {
                    self.advance();
                    let name = self.identifier()?;
                    self.expect_punct(":")?;
                    let type_ref = self.parse_type_ref()?;
                    let mut binding = None;
                    if self.eat_punct("=") {
                        let token = self.advance();
                        binding = match token.kind {
                            TokKind::Ident => Some(format!("${}", token.text)),
                            TokKind::Str | TokKind::Name => Some(token.text),
                            _ => None,
                        };
                    }
                    self.expect_punct(";")?;
                    class.fields.push(FieldDecl {
                        names: vec![name],
                        type_ref,
                        specifiers: field,
                        annotation: None,
                        initializer: None,
                        line: 0,
                        is_binding: true,
                        binding,
                    });
                    return Ok(());
                }
                "default" => {
                    self.advance();
                    let name = self.identifier()?;
                    if name == "autoState" {
                        class.has_auto_state_default = true;
                    }
                    self.expect_punct("=")?;
                    if self.skip_bodies {
                        self.skip_until(";")?;
                    } else {
                        let value = self.parse_default_value(false)?;
                        self.expect_punct(";")?;
                        class
                            .defaults
                            .push(DefaultAssignment { field: name, value });
                    }
                    return Ok(());
                }
                "hint" => {
                    self.advance();
                    let name = self.identifier()?;
                    self.expect_punct("=")?;
                    let value = self.advance();
                    if value.kind != TokKind::Str {
                        return Err(self.error("expected hint text"));
                    }
                    self.expect_punct(";")?;
                    class.set_hint(name, value.text);
                    return Ok(());
                }
                "defaults" => {
                    self.advance();
                    if self.skip_bodies {
                        self.skip_braces()?;
                        return Ok(());
                    }
                    self.expect_punct("{")?;
                    while !self.eat_punct("}") {
                        let name = self.identifier()?;
                        self.expect_punct("=")?;
                        let value = self.parse_default_value(false)?;
                        self.expect_punct(";")?;
                        class
                            .defaults
                            .push(DefaultAssignment { field: name, value });
                    }
                    return Ok(());
                }
                _ => {
                    if Self::apply_specifier(&word, &mut function, &mut field) {
                        // Continue consuming member specifiers.
                    } else if word == "function" || word == "event" {
                        class.methods.push(self.parse_function(function)?);
                        return Ok(());
                    } else {
                        return Err(self.error("expected a member"));
                    }
                }
            }
            self.advance();
        }
    }

    /// Defaults accept scalar literals, arrays, and named struct fields.
    fn parse_default_value(
        &mut self,
        compound_element: bool,
    ) -> Result<Expr, ScriptSyntaxException> {
        if !compound_element && self.eat_punct("-") {
            let line = self.prev_line();
            if !matches!(self.cur().kind, TokKind::Int | TokKind::Float) {
                return Err(self.error("expected a numeric literal after '-' in a default"));
            }
            let operand = self.primary()?;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: "-".to_owned(),
                    operand: Box::new(operand),
                },
                line,
            });
        }

        // In defaults, parentheses introduce struct field assignments; scalar
        // grouping is intentionally rejected.
        if self.is_punct("(")
            && !(self.peek_at(1).kind == TokKind::Ident
                && self.peek_at(2).kind == TokKind::Punct
                && self.peek_at(2).text == "=")
        {
            return Err(self.error("expected a default value without expression parentheses"));
        }

        if self.eat_punct("(") {
            let line = self.prev_line();
            let mut fields = Vec::new();
            loop {
                let name = self.identifier()?;
                self.expect_punct("=")?;
                let value = self.parse_default_value(true)?;
                fields.push(DefaultAssignment { field: name, value });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            return Ok(Expr {
                kind: ExprKind::DefaultStruct(fields),
                line,
            });
        }

        if self.eat_punct("{") {
            let line = self.prev_line();
            let mut values = Vec::new();
            if !self.eat_punct("}") {
                loop {
                    values.push(self.parse_default_value(true)?);
                    if self.eat_punct("}") {
                        break;
                    }
                    self.expect_punct(",")?;
                }
            }
            return Ok(Expr {
                kind: ExprKind::DefaultArray(values),
                line,
            });
        }

        if compound_element
            && !matches!(
                self.cur().kind,
                TokKind::Int | TokKind::Float | TokKind::Str | TokKind::Name | TokKind::Ident
            )
        {
            return Err(self.error("expected a literal or compound default value"));
        }

        let value = if compound_element {
            self.primary()?
        } else {
            self.parse_expr()?
        };
        if compound_element
            && !matches!(
                &value.kind,
                ExprKind::IntLit(_)
                    | ExprKind::FloatLit { .. }
                    | ExprKind::StrLit(_)
                    | ExprKind::NameLit(_)
                    | ExprKind::BoolLit(_)
                    | ExprKind::NullLit
                    | ExprKind::Ident(_)
            )
        {
            return Err(self.error("expected a literal or compound default value"));
        }
        Ok(value)
    }

    fn skip_until(&mut self, punct: &str) -> Result<(), ScriptSyntaxException> {
        let mut depth = 0_i32;
        loop {
            if self.cur().kind == TokKind::Eof {
                return Err(self.error(format!("expected '{punct}'")));
            }
            if self.cur().kind == TokKind::Punct {
                let current_punct = self.cur().text.clone();
                match current_punct.as_str() {
                    "(" | "{" | "[" => depth += 1,
                    ")" | "}" | "]" => depth -= 1,
                    _ if self.cur().text == punct && depth == 0 => {
                        self.advance();
                        return Ok(());
                    }
                    _ => {}
                }
            }
            self.advance();
        }
    }

    fn skip_braces(&mut self) -> Result<(), ScriptSyntaxException> {
        self.expect_punct("{")?;
        let mut depth = 1_i32;
        while depth > 0 {
            let token = self.advance();
            if token.kind == TokKind::Eof {
                return Err(self.error("unbalanced braces"));
            }
            if token.kind == TokKind::Punct {
                if token.text == "{" {
                    depth += 1;
                } else if token.text == "}" {
                    depth -= 1;
                }
            }
        }
        Ok(())
    }

    /// Omitted enum values remain unset until symbol binding supplies the
    /// enum's numbering context.
    fn parse_enum(&mut self) -> Result<EnumDecl, ScriptSyntaxException> {
        let name = self.identifier()?;
        self.expect_punct("{")?;
        let mut members = Vec::new();
        let mut lines = Vec::new();
        while !self.eat_punct("}") {
            lines.push(self.cur().line);
            let member = self.identifier()?;
            let mut value = None;
            if self.eat_punct("=") {
                let negative = self.eat_punct("-");
                let token = self.advance();
                if token.kind != TokKind::Int {
                    return Err(self.error("expected an enum value"));
                }
                value = Some(if negative {
                    token.int.wrapping_neg()
                } else {
                    token.int
                });
            }
            members.push((member, value));
            if !self.eat_punct(",") {
                self.expect_punct("}")?;
                break;
            }
        }
        Ok(EnumDecl {
            name,
            members,
            lines,
        })
    }

    /// Dependency inspection can continue past a missing semicolon when the
    /// next declaration starts on another line.
    fn parse_field(
        &mut self,
        specifiers: FieldSpecifiers,
    ) -> Result<FieldDecl, ScriptSyntaxException> {
        if !self.eat_keyword("var") {
            return Err(self.error("expected 'var'"));
        }
        let line = self.cur().line;
        let mut names = vec![self.identifier()?];
        while self.eat_punct(",") {
            names.push(self.identifier()?);
        }
        self.expect_punct(":")?;
        let type_ref = self.parse_type_ref()?;
        let initializer = if self.eat_punct("=") {
            Some(self.parse_expr()?)
        } else {
            None
        };

        if !self.eat_punct(";") && !self.can_recover_missing_field_semicolon() {
            return Err(self.error("expected ';'"));
        }

        Ok(FieldDecl {
            names,
            type_ref,
            specifiers,
            annotation: None,
            initializer,
            line,
            is_binding: false,
            binding: None,
        })
    }

    fn can_recover_missing_field_semicolon(&self) -> bool {
        if !self.dependency_inspection || self.cur().line <= self.prev_line() {
            return false;
        }
        self.is_punct("@")
            || (self.cur().kind == TokKind::Ident
                && matches!(
                    self.cur().text.as_str(),
                    "var"
                        | "function"
                        | "event"
                        | "class"
                        | "struct"
                        | "enum"
                        | "public"
                        | "private"
                        | "protected"
                        | "import"
                        | "saved"
                        | "const"
                        | "timer"
                        | "latent"
                ))
    }

    fn parse_type_ref(&mut self) -> Result<TypeRef, ScriptSyntaxException> {
        let name = self.identifier()?;
        let mut args = Vec::new();
        if self.eat_punct("<") {
            args.push(self.parse_type_ref()?);
            while self.eat_punct(",") {
                args.push(self.parse_type_ref()?);
            }
            self.expect_punct(">")?;
        }
        Ok(TypeRef::with_args(name, args))
    }

    /// Keep bodyless declarations distinguishable from bodies skipped while
    /// reading references.
    fn parse_function(
        &mut self,
        mut specifiers: FunctionSpecifiers,
    ) -> Result<FunctionDecl, ScriptSyntaxException> {
        if self.eat_keyword("event") {
            specifiers.is_event = true;
        } else if !self.eat_keyword("function") {
            return Err(self.error("expected 'function'"));
        }

        let line = self.cur().line;
        let name = self.identifier()?;
        self.expect_punct("(")?;
        let mut params = Vec::new();
        while !self.eat_punct(")") {
            let mut is_out = false;
            let mut is_optional = false;
            loop {
                if self.eat_keyword("out") {
                    is_out = true;
                } else if self.eat_keyword("optional") {
                    is_optional = true;
                } else {
                    break;
                }
            }

            let mut names = vec![self.identifier()?];
            while self.eat_punct(",") {
                names.push(self.identifier()?);
            }
            self.expect_punct(":")?;
            let type_ref = self.parse_type_ref()?;
            for parameter_name in names {
                params.push(Param {
                    name: parameter_name,
                    type_ref: type_ref.clone(),
                    is_out,
                    is_optional,
                });
            }
            if !self.eat_punct(",") {
                self.expect_punct(")")?;
                break;
            }
        }

        let return_type = if self.eat_punct(":") {
            Some(self.parse_type_ref()?)
        } else {
            None
        };

        let mut uses_wrapped_method = false;
        let body = if self.is_punct("{") {
            if self.skip_bodies {
                self.skip_braces()?;
                Some(Vec::new())
            } else {
                let start = self.pos;
                let body = self.parse_block()?;
                uses_wrapped_method = self.tokens[start..self.pos]
                    .iter()
                    .any(|token| token.kind == TokKind::Ident && token.text == "wrappedMethod");
                Some(body)
            }
        } else {
            self.expect_punct(";")?;
            None
        };

        Ok(FunctionDecl {
            name,
            specifiers,
            params,
            return_type,
            body,
            annotation: None,
            compiled_flags: None,
            line,
            uses_wrapped_method,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ScriptSyntaxException> {
        self.expect_punct("{")?;
        let mut statements = Vec::new();
        while !self.eat_punct("}") {
            if self.cur().kind == TokKind::Eof {
                return Err(self.error("expected '}'"));
            }
            statements.push(self.parse_statement()?);
        }
        Ok(statements)
    }

    /// Statement line numbers become bytecode breakpoints. Preserve the
    /// original parser's statement-kind-specific line-selection rule.
    fn parse_statement(&mut self) -> Result<Stmt, ScriptSyntaxException> {
        let start_line = self.cur().line;
        let kind;

        if self.is_punct("{") {
            kind = StmtKind::BlockStmt(self.parse_block()?);
        } else if self.is_punct(";") {
            self.advance();
            kind = StmtKind::EmptyStmt;
        } else if self.cur().kind == TokKind::Ident {
            let keyword = self.cur().text.clone();
            match keyword.as_str() {
                "var" => kind = StmtKind::VarStmt(self.parse_field(FieldSpecifiers::default())?),
                "if" => {
                    self.advance();
                    let condition = self.paren_expr()?;
                    let then_branch = self.parse_statement()?;
                    let else_branch = if self.eat_keyword("else") {
                        Some(Box::new(self.parse_statement()?))
                    } else {
                        None
                    };
                    return Ok(Stmt {
                        kind: StmtKind::IfStmt {
                            cond: condition,
                            then_branch: Box::new(then_branch),
                            else_branch,
                        },
                        line: start_line,
                    });
                }
                "while" => {
                    self.advance();
                    let condition = self.paren_expr()?;
                    let line = self.prev_line();
                    let body = self.parse_statement()?;
                    return Ok(Stmt {
                        kind: StmtKind::WhileStmt {
                            cond: condition,
                            body: Box::new(body),
                        },
                        line,
                    });
                }
                "do" => {
                    self.advance();
                    let body = self.parse_statement()?;
                    if !self.eat_keyword("while") {
                        return Err(self.error("expected 'while'"));
                    }
                    let condition = self.paren_expr()?;
                    let line = self.prev_line();
                    self.eat_punct(";");
                    return Ok(Stmt {
                        kind: StmtKind::DoWhileStmt {
                            body: Box::new(body),
                            cond: condition,
                        },
                        line,
                    });
                }
                "for" => {
                    self.advance();
                    self.expect_punct("(")?;
                    let init = self.optional_sequence(";")?;
                    self.expect_punct(";")?;
                    let condition = self.optional_expr(";")?;
                    self.expect_punct(";")?;
                    let step = self.optional_sequence(")")?;
                    self.expect_punct(")")?;
                    let line = self.prev_line();
                    let body = self.parse_statement()?;
                    return Ok(Stmt {
                        kind: StmtKind::ForStmt {
                            init,
                            cond: condition,
                            step,
                            body: Box::new(body),
                        },
                        line,
                    });
                }
                "switch" => {
                    self.advance();
                    let value = self.paren_expr()?;
                    let line = self.prev_line();
                    let items = self.switch_items()?;
                    return Ok(Stmt {
                        kind: StmtKind::SwitchStmt { value, items },
                        line,
                    });
                }
                "break" => {
                    self.advance();
                    self.expect_punct(";")?;
                    kind = StmtKind::BreakStmt;
                }
                "continue" => {
                    self.advance();
                    self.expect_punct(";")?;
                    kind = StmtKind::ContinueStmt;
                }
                "return" => {
                    self.advance();
                    let value = self.optional_expr(";")?;
                    self.expect_punct(";")?;
                    kind = StmtKind::ReturnStmt(value);
                }
                "delete" => {
                    self.advance();
                    let value = self.parse_expr()?;
                    self.expect_punct(";")?;
                    kind = StmtKind::DeleteStmt(value);
                }
                _ => kind = self.expr_statement()?,
            }
        } else {
            kind = self.expr_statement()?;
        }

        let line = if matches!(&kind, StmtKind::BlockStmt(_)) {
            start_line
        } else {
            self.prev_line()
        };
        Ok(Stmt { kind, line })
    }

    fn expr_statement(&mut self) -> Result<StmtKind, ScriptSyntaxException> {
        let expression = self.parse_expr()?;
        self.expect_punct(";")?;
        Ok(StmtKind::ExprStmt(expression))
    }

    fn optional_sequence(&mut self, end: &str) -> Result<Option<Expr>, ScriptSyntaxException> {
        if self.is_punct(end) {
            return Ok(None);
        }
        let first = self.parse_expr()?;
        if !self.eat_punct(",") {
            return Ok(Some(first));
        }
        let mut values = vec![first.clone()];
        loop {
            values.push(self.parse_expr()?);
            if !self.eat_punct(",") {
                break;
            }
        }
        Ok(Some(Expr {
            kind: ExprKind::Sequence(values),
            line: first.line,
        }))
    }

    /// Leave case grouping to the code-generation switch handler.
    fn switch_items(&mut self) -> Result<Vec<SwitchItem>, ScriptSyntaxException> {
        self.expect_punct("{")?;
        let mut items = Vec::new();
        while !self.eat_punct("}") {
            if self.cur().kind == TokKind::Eof {
                return Err(self.error("expected '}'"));
            }
            if self.eat_keyword("case") {
                let value = self.parse_expr()?;
                self.expect_punct(":")?;
                items.push(SwitchItem::CaseItem(value));
            } else if self.is_keyword("default")
                && self.peek_at(1).kind == TokKind::Punct
                && self.peek_at(1).text == ":"
            {
                self.advance();
                self.advance();
                items.push(SwitchItem::DefaultItem);
            } else {
                items.push(SwitchItem::StmtItem(self.parse_statement()?));
            }
        }
        Ok(items)
    }

    fn paren_expr(&mut self) -> Result<Expr, ScriptSyntaxException> {
        self.expect_punct("(")?;
        let expression = self.parse_expr()?;
        self.expect_punct(")")?;
        Ok(expression)
    }

    fn optional_expr(&mut self, terminator: &str) -> Result<Option<Expr>, ScriptSyntaxException> {
        if self.is_punct(terminator) {
            Ok(None)
        } else {
            Ok(Some(self.parse_expr()?))
        }
    }

    /// Parse an expression, including right-associative assignment.
    pub fn parse_expr(&mut self) -> Result<Expr, ScriptSyntaxException> {
        let target = self.ternary()?;
        let op = ASSIGN_OPS
            .iter()
            .find(|operator| self.is_punct(operator))
            .copied();
        let Some(op) = op else {
            return Ok(target);
        };
        self.advance();
        let value = self.parse_expr()?;
        Ok(Expr {
            kind: ExprKind::Assign {
                op: op.to_owned(),
                target: Box::new(target),
                value: Box::new(value),
            },
            line: self.cur().line,
        })
    }

    fn ternary(&mut self) -> Result<Expr, ScriptSyntaxException> {
        let condition = self.binary_expr(0)?;
        if !self.eat_punct("?") {
            return Ok(condition);
        }
        let then_expr = self.parse_expr()?;
        self.expect_punct(":")?;
        let else_expr = self.ternary()?;
        Ok(Expr {
            kind: ExprKind::Ternary {
                cond: Box::new(condition),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            line: self.cur().line,
        })
    }

    fn binary_expr(&mut self, level: usize) -> Result<Expr, ScriptSyntaxException> {
        if level == BINARY_LEVELS.len() {
            return self.unary_expr();
        }
        let mut left = self.binary_expr(level + 1)?;
        loop {
            let op = BINARY_LEVELS[level]
                .iter()
                .find(|operator| self.is_punct(operator))
                .copied();
            let Some(op) = op else {
                return Ok(left);
            };
            self.advance();
            let right = self.binary_expr(level + 1)?;
            left = Expr {
                kind: ExprKind::Binary {
                    op: op.to_owned(),
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line: self.cur().line,
            };
        }
    }

    fn unary_expr(&mut self) -> Result<Expr, ScriptSyntaxException> {
        for operator in ["!", "-", "~"] {
            if self.eat_punct(operator) {
                let operand = self.unary_expr()?;
                return Ok(Expr {
                    kind: ExprKind::Unary {
                        op: operator.to_owned(),
                        operand: Box::new(operand),
                    },
                    line: self.cur().line,
                });
            }
        }

        if self.is_cast() {
            self.advance();
            let type_ref = self.parse_type_ref()?;
            self.expect_punct(")")?;
            let operand = self.unary_expr()?;
            return Ok(Expr {
                kind: ExprKind::Cast {
                    type_ref,
                    operand: Box::new(operand),
                },
                line: self.cur().line,
            });
        }
        self.postfix()
    }

    fn is_cast(&self) -> bool {
        if !self.is_punct("(") {
            return false;
        }
        let name = self.peek_at(1);
        if name.kind != TokKind::Ident {
            return false;
        }
        if matches!(
            name.text.as_str(),
            "this" | "super" | "parent" | "NULL" | "true" | "false"
        ) {
            return false;
        }
        let close = self.peek_at(2);
        if close.kind != TokKind::Punct || close.text != ")" {
            return false;
        }
        let after = self.peek_at(3);
        match after.kind {
            TokKind::Ident | TokKind::Int | TokKind::Float | TokKind::Str | TokKind::Name => true,
            TokKind::Punct => after.text == "(",
            TokKind::Eof => false,
        }
    }

    fn postfix(&mut self) -> Result<Expr, ScriptSyntaxException> {
        let mut expression = self.primary()?;
        loop {
            if self.eat_punct(".") {
                let member = self.identifier()?;
                expression = Expr {
                    kind: ExprKind::Member {
                        object: Box::new(expression),
                        name: member,
                    },
                    line: self.prev_line(),
                };
            } else if self.eat_punct("(") {
                let args = self.arguments()?;
                // Native scripts allow empty parentheses after a completed call.
                if !matches!(&expression.kind, ExprKind::Call { .. }) || !args.is_empty() {
                    expression = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expression),
                            args,
                        },
                        line: self.prev_line(),
                    };
                }
            } else if self.eat_punct("[") {
                let index = self.parse_expr()?;
                self.expect_punct("]")?;
                expression = Expr {
                    kind: ExprKind::Index {
                        array: Box::new(expression),
                        index: Box::new(index),
                    },
                    line: self.cur().line,
                };
            } else if self.is_punct("++") || self.is_punct("--") {
                let op = self.advance().text;
                expression = Expr {
                    kind: ExprKind::Postfix {
                        op,
                        operand: Box::new(expression),
                    },
                    line: self.prev_line(),
                };
            } else {
                return Ok(expression);
            }
        }
    }

    fn arguments(&mut self) -> Result<Vec<Option<Expr>>, ScriptSyntaxException> {
        let mut args = Vec::new();
        if self.eat_punct(")") {
            return Ok(args);
        }
        loop {
            if self.is_punct(",") || self.is_punct(")") {
                args.push(None);
            } else {
                args.push(Some(self.parse_expr()?));
            }
            if self.eat_punct(")") {
                return Ok(args);
            }
            self.expect_punct(",")?;
            if self.eat_punct(")") {
                return Ok(args); // A trailing comma does not add an argument.
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, ScriptSyntaxException> {
        let token = self.advance();
        let line = token.line;
        let kind = match token.kind {
            TokKind::Int => ExprKind::IntLit(token.int),
            TokKind::Float => ExprKind::FloatLit {
                value: token.float,
                text: token.text,
            },
            TokKind::Str => ExprKind::StrLit(token.text),
            TokKind::Name => ExprKind::NameLit(token.text),
            TokKind::Punct if token.text == "(" => {
                let inner = self.parse_expr()?;
                self.expect_punct(")")?;
                return Ok(inner);
            }
            TokKind::Ident => match token.text.as_str() {
                "true" => ExprKind::BoolLit(true),
                "false" => ExprKind::BoolLit(false),
                "NULL" => ExprKind::NullLit,
                "this" => ExprKind::ThisExpr,
                "super" => ExprKind::SuperExpr,
                "parent" => ExprKind::ParentExpr,
                "virtual_parent" => ExprKind::VirtualParentExpr,
                "new" => {
                    let type_ref = self.parse_type_ref()?;
                    let owner = if self.eat_keyword("in") {
                        Some(Box::new(self.postfix()?))
                    } else {
                        None
                    };
                    ExprKind::New { type_ref, owner }
                }
                _ => ExprKind::Ident(token.text),
            },
            _ => {
                // Match the C# parser's position rewind before reporting an
                // unexpected primary token (including its EOF edge behavior).
                self.pos = self.pos.saturating_sub(1);
                return Err(self.error("expected an expression"));
            }
        };
        Ok(Expr { kind, line })
    }

    /// Record visibility for fields and functions until the declaration kind
    /// is known. `native` is accepted with no effect.
    fn apply_specifier(
        word: &str,
        function: &mut FunctionSpecifiers,
        field: &mut FieldSpecifiers,
    ) -> bool {
        let visibility = match word {
            "private" => Some(Visibility::Private),
            "protected" => Some(Visibility::Protected),
            "public" => Some(Visibility::Public),
            _ => None,
        };
        if let Some(visibility) = visibility {
            function.visibility = visibility;
            field.visibility = visibility;
            return true;
        }
        match word {
            "final" => function.is_final = true,
            "latent" => function.is_latent = true,
            "entry" => function.is_entry = true,
            "timer" => function.is_timer = true,
            "exec" => function.is_exec = true,
            "quest" => function.is_quest = true,
            "storyscene" => function.is_story_scene = true,
            "reward" => function.is_reward = true,
            "cleanup" => function.is_cleanup = true,
            "native" => {}
            "optional" => field.is_optional = true,
            "editable" => field.is_editable = true,
            "saved" => field.is_saved = true,
            "const" => field.is_const = true,
            "inlined" => field.is_inlined = true,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(items: &[Item]) -> &ClassDecl {
        match &items[0] {
            Item::ClassItem(value) => value,
            other => panic!("expected class item, got {other:?}"),
        }
    }

    #[test]
    fn parses_classes_fields_methods_and_specifiers() {
        let items = Parser::parse_source(
            "import abstract class Player extends Actor { public saved var health, armor: array<int>; private latent function Tick(out delta: float): bool { return true; } }",
            false,
        )
        .unwrap();
        let declaration = class(&items);
        assert!(declaration.is_import);
        assert!(declaration.is_abstract);
        assert_eq!(declaration.parent.as_deref(), Some("Actor"));
        assert_eq!(declaration.fields[0].names, vec!["health", "armor"]);
        assert!(declaration.fields[0].specifiers.is_saved);
        assert_eq!(declaration.methods[0].name, "Tick");
        assert!(declaration.methods[0].specifiers.is_latent);
        assert!(declaration.methods[0].params[0].is_out);
        assert_eq!(
            declaration.methods[0].return_type.as_ref().unwrap().name,
            "bool"
        );
        assert!(matches!(
            &declaration.methods[0].body.as_ref().unwrap()[0].kind,
            StmtKind::ReturnStmt(Some(_))
        ));
    }

    #[test]
    fn reference_mode_keeps_empty_body_distinct_from_bodyless_function() {
        let items = Parser::parse_source(
            "class C { function HasBody() { return; } function NoBody(); }",
            true,
        )
        .unwrap();
        let declaration = class(&items);
        assert_eq!(declaration.methods[0].body, Some(Vec::new()));
        assert_eq!(declaration.methods[1].body, None);
    }

    #[test]
    fn parses_nested_defaults_and_auto_state_marker() {
        let items = Parser::parse_source(
            "class C { default autoState = true; defaults { values = {1, 2, (x = \"v\", y = NULL)}; point = (x = 1, y = 2); } }",
            false,
        )
        .unwrap();
        let declaration = class(&items);
        assert!(declaration.has_auto_state_default);
        assert_eq!(declaration.defaults.len(), 3);
        assert!(matches!(
            &declaration.defaults[1].value.kind,
            ExprKind::DefaultArray(_)
        ));
        assert!(matches!(
            &declaration.defaults[2].value.kind,
            ExprKind::DefaultStruct(_)
        ));
    }

    #[test]
    fn parses_enum_explicit_negative_and_implicit_values() {
        let items = Parser::parse_source("enum E { A, B = -2, C = 0x10, }", false).unwrap();
        match &items[0] {
            Item::EnumItem(value) => {
                assert_eq!(value.members[0], ("A".to_owned(), None));
                assert_eq!(value.members[1], ("B".to_owned(), Some(-2)));
                assert_eq!(value.members[2], ("C".to_owned(), Some(16)));
                assert_eq!(value.lines.len(), 3);
            }
            other => panic!("expected enum item, got {other:?}"),
        }
    }

    #[test]
    fn assignment_is_right_associative_and_binary_precedence_is_preserved() {
        let mut parser = Parser::new(tokenize("a = b = 1 + 2 * 3", false).unwrap(), false, false);
        let expression = parser.parse_expr().unwrap();
        let ExprKind::Assign { value, .. } = expression.kind else {
            panic!("expected assignment");
        };
        let ExprKind::Assign { value, .. } = value.kind else {
            panic!("expected right-associative nested assignment");
        };
        let ExprKind::Binary { op, right, .. } = value.kind else {
            panic!("expected addition");
        };
        assert_eq!(op, "+");
        assert!(matches!(right.kind, ExprKind::Binary { op, .. } if op == "*"));
    }

    #[test]
    fn parses_calls_with_omitted_and_trailing_arguments() {
        let mut parser = Parser::new(tokenize("f(, value,)", false).unwrap(), false, false);
        let expression = parser.parse_expr().unwrap();
        match expression.kind {
            ExprKind::Call { args, .. } => {
                assert_eq!(args.len(), 2);
                assert!(args[0].is_none());
                assert!(args[1].is_some());
            }
            other => panic!("expected call, got {other:?}"),
        }
    }

    #[test]
    fn parses_control_flow_statements_and_preserves_statement_lines() {
        let items = Parser::parse_source(
            "class C {\n function F() {\n  if (true) return;\n  while (true) break;\n  do continue; while (true);\n  for (;;) return;\n  switch (1) { case 1: break; default: return; }\n }\n}",
            false,
        )
        .unwrap();
        let declaration = class(&items);
        let body = declaration.methods[0].body.as_ref().unwrap();
        assert!(matches!(&body[0].kind, StmtKind::IfStmt { .. }));
        assert!(matches!(&body[1].kind, StmtKind::WhileStmt { .. }));
        assert!(matches!(&body[2].kind, StmtKind::DoWhileStmt { .. }));
        assert!(matches!(&body[3].kind, StmtKind::ForStmt { .. }));
        assert!(matches!(&body[4].kind, StmtKind::SwitchStmt { .. }));
        assert_eq!(body[0].line, 3);
        assert_eq!(body[1].line, 4);
    }

    #[test]
    fn dependency_inspection_recovers_missing_field_semicolon_on_next_line() {
        let items =
            Parser::inspect_dependencies("class C { var first: int\nvar second: int; }").unwrap();
        assert_eq!(class(&items).fields.len(), 2);
        assert!(
            Parser::parse_source("class C { var first: int\nvar second: int; }", false).is_err()
        );
    }

    #[test]
    fn annotation_identity_and_wrapped_method_marker_are_retained() {
        let items = Parser::parse_source(
            "@wrapMethod(Player) function Tick() { wrappedMethod(); }",
            false,
        )
        .unwrap();
        match &items[0] {
            Item::FunctionItem(value) => {
                assert_eq!(
                    value.annotation.as_ref().unwrap().kind,
                    AnnotationKind::WrapMethod
                );
                assert_eq!(
                    value.annotation.as_ref().unwrap().class.as_deref(),
                    Some("Player")
                );
                assert!(value.uses_wrapped_method);
            }
            other => panic!("expected function item, got {other:?}"),
        }
    }

    #[test]
    fn syntax_errors_retain_parser_line_and_found_token_shape() {
        let error = Parser::parse_source("class C {\n var x int;\n}", false).unwrap_err();
        assert_eq!(error.line, 2);
        assert_eq!(error.message, "expected ':', found 'int'");
    }
}
