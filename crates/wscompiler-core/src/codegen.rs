//! Function-level WitcherScript bytecode generation.
//!
//! This module is the first Rust backend stage corresponding to
//! `Standalone/CodeGen.cs` and `Standalone/CodeGenExpr.cs`.  It currently
//! implements local collection, statement/control-flow emission, jump fixups,
//! type inference and the expression forms that do not require function-call
//! resolution.  Call binding and the remaining expression cases are kept as
//! explicit errors until their dedicated port is complete.

use crate::ast::{
    Expr, ExprKind, FunctionDecl, FunctionSpecifiers, Stmt, StmtKind, SwitchItem, TypeRef,
    Visibility,
};
use crate::bytecode::Op;
use crate::emit::{FuncRef, Ins};
use crate::operators;
use crate::symbols::{CompileException, FieldInfo, FunctionInfo, Symbols, Ty, TyKind};
use crate::tables::Tables;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapKind {
    None,
    Class,
    Global,
}

#[derive(Debug, Clone, Default)]
pub struct Wrap {
    pub kind: WrapKind,
    pub target: Option<FunctionInfo>,
}

impl Default for WrapKind {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompiledBody {
    pub code: Vec<Ins>,
    pub locals: Vec<(String, Ty)>,
    /// Deferred warnings are attached to the source file by the assembler.
    pub warnings: Vec<(i32, String)>,
}

/// Distinguishes a single compiler exception from accumulated statement errors,
/// matching `CompileException` versus `CompileErrorsException` in C#.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionCompileError {
    Single(CompileException, Vec<(i32, String)>),
    Multiple(Vec<CompileException>, Vec<(i32, String)>),
}

impl FunctionCompileError {
    pub fn into_vec(self) -> Vec<CompileException> {
        match self {
            Self::Single(error, _) => vec![error],
            Self::Multiple(errors, _) => errors,
        }
    }

    pub fn warnings(&self) -> &[(i32, String)] {
        match self {
            Self::Single(_, warnings) | Self::Multiple(_, warnings) => warnings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    First,
    Second,
}

#[derive(Debug, Clone, Copy)]
struct Fixup {
    instruction: usize,
    slot: Slot,
    label: usize,
}

#[derive(Debug, Clone, Copy)]
struct LoopLabels {
    break_label: usize,
    continue_label: Option<usize>,
}

#[derive(Debug, Clone)]
enum Resolved {
    Local(Ty),
    Param(Ty),
    Field(FieldInfo),
    EnumConstant { enum_name: String, value: i32 },
    GlobalObject { op: Op, ty: Ty },
}

#[derive(Debug, Clone)]
enum BinaryPlan {
    Logic(String),
    HandleAnd,
    Internal {
        name: String,
        left: Ty,
        right: Ty,
        result: Ty,
    },
    Test {
        equal: bool,
        ty: Ty,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Receiver {
    ImplicitThis,
    Super,
    Object,
}

#[derive(Debug, Clone)]
enum Callee {
    Method {
        info: FunctionInfo,
        receiver: Receiver,
        object: Option<Expr>,
    },
    Global(FunctionInfo),
    Array {
        method: String,
        array: Expr,
        element: Ty,
    },
    Map {
        method: String,
        map: Expr,
        map_type: Ty,
    },
    Constructor(String),
    Wrapped {
        info: FunctionInfo,
        is_class: bool,
    },
}

/// Compiles one function body. `Tables` is mutable because code generation
/// assigns import/string indices in first-use order.
pub struct FunctionCompiler<'a> {
    symbols: &'a Symbols,
    tables: &'a mut Tables,
    this_class: Option<String>,
    function_name: String,
    is_global: bool,
    wrap: Wrap,
    params: HashMap<String, Ty>,
    locals: HashMap<String, Ty>,
    return_type: Ty,
    code: Vec<Ins>,
    fixups: Vec<Fixup>,
    labels: Vec<Option<usize>>,
    loops: Vec<LoopLabels>,
    line: i32,
    errors: Vec<CompileException>,
    warnings: Vec<(i32, String)>,
    specifiers: FunctionSpecifiers,
}

impl<'a> FunctionCompiler<'a> {
    /// Compile a declaration into VM instructions. Statement-level errors are
    /// accumulated in source order, matching the C# compiler's behavior.
    pub fn compile(
        symbols: &'a Symbols,
        tables: &'a mut Tables,
        declaration: &FunctionDecl,
        this_class: Option<&str>,
        wrap: Wrap,
    ) -> Result<CompiledBody, Vec<CompileException>> {
        Self::compile_detailed(symbols, tables, declaration, this_class, wrap)
            .map_err(FunctionCompileError::into_vec)
    }

    /// Detailed form used by the assembler to preserve the C# distinction
    /// between one thrown exception and an accumulated statement-error list.
    pub fn compile_detailed(
        symbols: &'a Symbols,
        tables: &'a mut Tables,
        declaration: &FunctionDecl,
        this_class: Option<&str>,
        wrap: Wrap,
    ) -> Result<CompiledBody, FunctionCompileError> {
        let is_event = declaration.specifiers.is_event
            || wrap
                .target
                .as_ref()
                .is_some_and(|target| target.specifiers.is_event);
        if is_event {
            if let Some(return_type) = &declaration.return_type {
                let resolved = symbols
                    .resolve(return_type)
                    .map_err(|error| FunctionCompileError::Single(error, Vec::new()))?;
                if resolved.kind != TyKind::Void {
                    return Err(FunctionCompileError::Single(
                        CompileException::at_line(
                            format!(
                                "Event function '{}' should not have an explicit return type. It is implicitly always bool.",
                                declaration.name
                            ),
                            declaration.line,
                        ),
                        Vec::new(),
                    ));
                }
            }
        }

        let mut raw_locals = Vec::<(String, TypeRef)>::new();
        if let Some(body) = &declaration.body {
            collect_locals(body, &mut raw_locals);
        }
        let mut compiled_locals = Vec::with_capacity(raw_locals.len());
        let mut local_map = HashMap::new();
        for (name, type_ref) in raw_locals {
            let ty = symbols
                .resolve(&type_ref)
                .map_err(|error| FunctionCompileError::Single(error, Vec::new()))?;
            compiled_locals.push((name.clone(), ty.clone()));
            // Duplicate names retain the final type in the lookup map, as in
            // the C# dictionary population loop.
            local_map.insert(name, ty);
        }

        let mut params = HashMap::new();
        for param in &declaration.params {
            let ty = symbols
                .resolve(&param.type_ref)
                .map_err(|error| FunctionCompileError::Single(error, Vec::new()))?;
            params.insert(param.name.clone(), ty);
        }
        let return_type = if is_event {
            Ty::bool()
        } else if declaration.return_type.is_none() {
            if let Some(target) = &wrap.target {
                target.return_type.clone()
            } else {
                symbols
                    .return_type_of(declaration)
                    .map_err(|error| FunctionCompileError::Single(error, Vec::new()))?
            }
        } else {
            symbols
                .return_type_of(declaration)
                .map_err(|error| FunctionCompileError::Single(error, Vec::new()))?
        };

        let specifiers = wrap
            .target
            .as_ref()
            .map(|target| target.specifiers.clone())
            .unwrap_or_else(|| declaration.specifiers.clone());
        let mut compiler = Self {
            symbols,
            tables,
            this_class: this_class.map(str::to_owned),
            function_name: declaration.name.clone(),
            is_global: this_class.is_none(),
            wrap,
            params,
            locals: local_map,
            return_type,
            code: Vec::new(),
            fixups: Vec::new(),
            labels: Vec::new(),
            loops: Vec::new(),
            line: declaration.line,
            errors: Vec::new(),
            warnings: Vec::new(),
            specifiers,
        };

        if let Some(body) = &declaration.body {
            if !body.is_empty() {
                for statement in body {
                    compiler.gen_stmt(statement);
                }
                if !compiler.errors.is_empty() {
                    return Err(FunctionCompileError::Multiple(
                        compiler.errors,
                        compiler.warnings,
                    ));
                }
                compiler.add(Op::Nop);
            }
        } else if declaration.specifiers.is_import
            && (this_class.is_none()
                || declaration.annotation.as_ref().is_some_and(|annotation| {
                    annotation.kind == crate::ast::AnnotationKind::AddMethod
                }))
        {
            compiler.gen_import_call(declaration);
        }

        let code = match compiler.finish() {
            Ok(code) => code,
            Err(error) => {
                return Err(FunctionCompileError::Single(
                    error,
                    compiler.warnings.clone(),
                ));
            }
        };
        Ok(CompiledBody {
            code,
            locals: compiled_locals,
            warnings: compiler.warnings,
        })
    }

    fn fail(&self, message: impl Into<String>) -> CompileException {
        CompileException::at_line(message, self.line)
    }

    fn add(&mut self, op: Op) -> usize {
        self.code.push(Ins::new(op));
        self.code.len() - 1
    }

    fn add_ins(&mut self, instruction: Ins) -> usize {
        self.code.push(instruction);
        self.code.len() - 1
    }

    fn new_label(&mut self) -> usize {
        self.labels.push(None);
        self.labels.len() - 1
    }

    fn place(&mut self, label: usize) {
        self.labels[label] = Some(self.code.len());
    }

    fn jump_to(&mut self, instruction: usize, slot: Slot, label: usize) {
        self.fixups.push(Fixup {
            instruction,
            slot,
            label,
        });
    }

    fn breakpoint(&mut self, line: i32) {
        let mut instruction = Ins::new(Op::Line);
        instruction.a = line;
        instruction.b = 0;
        self.add_ins(instruction);
    }

    fn finish(&mut self) -> Result<Vec<Ins>, CompileException> {
        let mut offset = 0_i32;
        let mut offsets = vec![0_i32; self.code.len() + 1];
        for (index, instruction) in self.code.iter_mut().enumerate() {
            offsets[index] = offset;
            instruction.offset = offset;
            offset = offset
                .checked_add(instruction.runtime_size())
                .ok_or_else(|| {
                    CompileException::new("the function is too long: runtime offset overflow")
                })?;
        }
        offsets[self.code.len()] = offset;

        for fixup in &self.fixups {
            let target_index = self.labels[fixup.label]
                .ok_or_else(|| CompileException::new("a jump has nowhere to go"))?;
            let target = offsets[target_index];
            let instruction_offset = offsets[fixup.instruction];
            let instruction = &mut self.code[fixup.instruction];
            let field_end = if instruction.op == Op::Switch {
                11
            } else if fixup.slot == Slot::First {
                3
            } else {
                5
            };
            let value = target - (instruction_offset + field_end);
            let call_op = matches!(
                instruction.op,
                Op::Context
                    | Op::FinalFunc
                    | Op::VirtualFunc
                    | Op::VirtualParentFunc
                    | Op::EntryFunc
            );
            match (instruction.op, fixup.slot) {
                (Op::Jump | Op::JumpIfFalse | Op::Skip, _)
                | (Op::SwitchLabel, Slot::First)
                | (Op::Conditional, Slot::First)
                | (
                    Op::Context
                    | Op::FinalFunc
                    | Op::VirtualFunc
                    | Op::VirtualParentFunc
                    | Op::EntryFunc,
                    _,
                ) => {
                    instruction.a = value;
                }
                (Op::Switch, _)
                | (Op::SwitchLabel, Slot::Second)
                | (Op::Conditional, Slot::Second) => {
                    instruction.b = value;
                }
                _ => {
                    return Err(CompileException::new(
                        "a jump was set on an instruction that can't jump",
                    ))
                }
            }
            if !call_op && (value > i16::MAX as i32 || value < i16::MIN as i32) {
                return Err(CompileException::new(
                    "the function is too long: a jump doesn't fit in 16 bits",
                ));
            }
            if call_op && (value > u16::MAX as i32 || value < 0) {
                return Err(CompileException::new(
                    "the function is too long: a call's size doesn't fit in 16 bits",
                ));
            }
        }
        Ok(std::mem::take(&mut self.code))
    }

    fn gen_import_call(&mut self, declaration: &FunctionDecl) {
        self.add(Op::Return);
        let end = self.new_label();
        let mut instruction = Ins::new(Op::FinalFunc);
        instruction.b = declaration
            .annotation
            .as_ref()
            .filter(|annotation| annotation.line > 0)
            .map(|annotation| annotation.line)
            .unwrap_or(declaration.line);
        instruction.c = FuncRef::CURRENT;
        let at = self.add_ins(instruction);
        self.jump_to(at, Slot::First, end);
        for param in &declaration.params {
            let mut variable = Ins::new(Op::ParamVar);
            variable.a = self.tables.name(&param.name);
            self.add_ins(variable);
        }
        self.add(Op::ParamEnd);
        self.place(end);
        self.add(Op::Nop);
    }

    fn gen_stmt(&mut self, statement: &Stmt) {
        self.line = statement.line;
        if let Err(error) = self.gen_statement(statement) {
            self.errors.push(error);
        }
    }

    fn gen_statement(&mut self, statement: &Stmt) -> Result<(), CompileException> {
        match &statement.kind {
            StmtKind::VarStmt(declaration) => {
                if let Some(initializer) = &declaration.initializer {
                    for name in declaration.names.iter().rev() {
                        let ty = self
                            .locals
                            .get(name)
                            .cloned()
                            .ok_or_else(|| self.fail("unknown local variable"))?;
                        self.breakpoint(statement.line);
                        self.add(Op::Assign);
                        let mut variable = Ins::new(Op::LocalVar);
                        variable.a = self.tables.name(name);
                        self.add_ins(variable);
                        self.gen_as(initializer, &ty, true)?;
                    }
                }
            }
            StmtKind::ExprStmt(expression) => {
                self.breakpoint(statement.line);
                self.gen_statement_expr(expression)?;
            }
            StmtKind::IfStmt {
                cond,
                then_branch,
                else_branch,
            } => {
                self.breakpoint(statement.line);
                let else_label = self.new_label();
                let jump = self.add(Op::JumpIfFalse);
                self.jump_to(jump, Slot::First, else_label);
                self.gen_as(cond, &Ty::bool(), false)?;
                self.gen_stmt(then_branch);
                if let Some(otherwise) = else_branch {
                    let end = self.new_label();
                    let jump = self.add(Op::Jump);
                    self.jump_to(jump, Slot::First, end);
                    self.place(else_label);
                    self.gen_stmt(otherwise);
                    self.place(end);
                } else {
                    self.place(else_label);
                }
            }
            StmtKind::WhileStmt { cond, body } => {
                let start = self.new_label();
                let end = self.new_label();
                let again = self.new_label();
                self.place(start);
                let jump = self.add(Op::JumpIfFalse);
                self.jump_to(jump, Slot::First, end);
                self.breakpoint(statement.line);
                self.gen_as(cond, &Ty::bool(), false)?;
                self.loop_body(body, end, again);
                self.place(again);
                let jump = self.add(Op::Jump);
                self.jump_to(jump, Slot::First, start);
                self.place(end);
            }
            StmtKind::DoWhileStmt { body, cond } => {
                let start = self.new_label();
                let check = self.new_label();
                let end = self.new_label();
                self.place(start);
                self.loop_body(body, end, check);
                self.place(check);
                let jump = self.add(Op::JumpIfFalse);
                self.jump_to(jump, Slot::First, end);
                self.breakpoint(statement.line);
                self.gen_as(cond, &Ty::bool(), false)?;
                let jump = self.add(Op::Jump);
                self.jump_to(jump, Slot::First, start);
                self.place(end);
            }
            StmtKind::ForStmt {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(initializer) = init {
                    self.breakpoint(statement.line);
                    self.gen_statement_expr(initializer)?;
                }
                let start = self.new_label();
                let next = self.new_label();
                let end = self.new_label();
                self.place(start);
                if let Some(condition) = cond {
                    let jump = self.add(Op::JumpIfFalse);
                    self.jump_to(jump, Slot::First, end);
                    self.gen_as(condition, &Ty::bool(), false)?;
                }
                self.loop_body(body, end, next);
                self.place(next);
                if let Some(step_expr) = step {
                    self.breakpoint(statement.line);
                    self.gen_statement_expr(step_expr)?;
                }
                let jump = self.add(Op::Jump);
                self.jump_to(jump, Slot::First, start);
                self.place(end);
            }
            StmtKind::SwitchStmt { value, items } => {
                self.breakpoint(statement.line);
                self.gen_switch(value, items)?;
            }
            StmtKind::BreakStmt => {
                let target = self
                    .loops
                    .last()
                    .map(|labels| labels.break_label)
                    .ok_or_else(|| self.fail("break outside a loop or switch"))?;
                self.breakpoint(statement.line);
                let jump = self.add(Op::Jump);
                self.jump_to(jump, Slot::First, target);
            }
            StmtKind::ContinueStmt => {
                let target = self
                    .loops
                    .iter()
                    .rev()
                    .find_map(|labels| labels.continue_label)
                    .ok_or_else(|| self.fail("continue outside a loop"))?;
                self.breakpoint(statement.line);
                let jump = self.add(Op::Jump);
                self.jump_to(jump, Slot::First, target);
            }
            StmtKind::ReturnStmt(value) => {
                if let Some(returned) = value {
                    let source = self.type_of(returned)?;
                    if self.return_type.kind == TyKind::Void && source.kind != TyKind::Void {
                        return Err(self.fail(format!(
                            "Function '{}' can't return a value",
                            self.function_name
                        )));
                    }
                    self.add(Op::Return);
                    let return_type = self.return_type.clone();
                    let from_variable = self.is_variable(returned)?;
                    for conversion in
                        self.convert_instructions(&source, &return_type, true, from_variable)?
                    {
                        self.add_ins(conversion);
                    }
                    self.breakpoint(statement.line);
                    self.gen(returned)?;
                } else {
                    if self.return_type.kind != TyKind::Void {
                        return Err(self.fail(format!(
                            "Function '{}' should return a value",
                            self.function_name
                        )));
                    }
                    self.add(Op::Return);
                    self.breakpoint(statement.line);
                    self.add(Op::Nop);
                }
            }
            StmtKind::DeleteStmt(value) => {
                self.breakpoint(statement.line);
                self.add(Op::Delete);
                self.gen(value)?;
            }
            StmtKind::BlockStmt(statements) => {
                for nested in statements {
                    self.gen_stmt(nested);
                }
            }
            StmtKind::EmptyStmt => {}
        }
        Ok(())
    }

    fn loop_body(&mut self, body: &Stmt, break_label: usize, continue_label: usize) {
        self.loops.push(LoopLabels {
            break_label,
            continue_label: Some(continue_label),
        });
        self.gen_stmt(body);
        if matches!(&body.kind, StmtKind::EmptyStmt) {
            self.add(Op::Nop);
        }
        self.loops.pop();
    }

    fn gen_switch(
        &mut self,
        expression: &Expr,
        items: &[SwitchItem],
    ) -> Result<(), CompileException> {
        let ty = self.type_of(expression)?;
        let type_ref = self.tables.import_type(&ty, self.symbols);
        let end = self.new_label();
        let default_label = self.new_label();
        let has_default = items
            .iter()
            .any(|item| matches!(item, SwitchItem::DefaultItem));
        let mut switch = Ins::new(Op::Switch);
        switch.a = type_ref;
        let switch_at = self.add_ins(switch);
        self.gen(expression)?;

        let mut groups: Vec<Vec<(usize, usize)>> = Vec::new();
        let mut in_group = false;
        self.loops.push(LoopLabels {
            break_label: end,
            continue_label: None,
        });
        for item in items {
            match item {
                SwitchItem::CaseItem(value) => {
                    let label = self.new_label();
                    self.place(label);
                    let at = self.add(Op::SwitchLabel);
                    if in_group {
                        let previous = groups
                            .last()
                            .and_then(|group| group.last())
                            .map(|entry| entry.1)
                            .ok_or_else(|| self.fail("invalid adjacent switch labels"))?;
                        self.jump_to(at, Slot::First, previous);
                        groups.last_mut().expect("group exists").push((at, label));
                    } else {
                        groups.push(vec![(at, label)]);
                    }
                    in_group = true;
                    let after = self.new_label();
                    self.jump_to(at, Slot::Second, after);
                    self.gen_as(value, &ty, false)?;
                    self.place(after);
                }
                SwitchItem::DefaultItem => {
                    in_group = false;
                    self.place(default_label);
                    self.add(Op::SwitchDefault);
                }
                SwitchItem::StmtItem(statement) => {
                    in_group = false;
                    self.gen_stmt(statement);
                }
            }
        }
        self.loops.pop();
        self.place(end);

        let fallback = if has_default { default_label } else { end };
        let entry_of = |group: Option<&Vec<(usize, usize)>>| -> usize {
            group
                .and_then(|items| items.last().map(|item| item.1))
                .unwrap_or(fallback)
        };
        self.jump_to(switch_at, Slot::First, entry_of(groups.first()));
        for index in 0..groups.len() {
            let head = groups[index][0].0;
            let next = entry_of(groups.get(index + 1));
            self.jump_to(head, Slot::First, next);
        }
        Ok(())
    }

    fn resolve_ident(&self, name: &str) -> Result<Resolved, CompileException> {
        if let Some(ty) = self.locals.get(name) {
            return Ok(Resolved::Local(ty.clone()));
        }
        if let Some(ty) = self.params.get(name) {
            return Ok(Resolved::Param(ty.clone()));
        }
        if let Some(class_name) = &self.this_class {
            if let Some(field) = self.symbols.find_field(class_name, name) {
                self.check_field_access(field)?;
                return Ok(Resolved::Field(field.clone()));
            }
        }
        if let Some(enum_name) = self.symbols.enum_members.get(name) {
            let value = self
                .symbols
                .enums
                .get(enum_name)
                .and_then(|info| info.value_of(name))
                .ok_or_else(|| self.fail(format!("enum member '{name}' has no resolved value")))?;
            return Ok(Resolved::EnumConstant {
                enum_name: enum_name.clone(),
                value,
            });
        }
        if let Some((op, class_name)) = global_object_of(name) {
            return Ok(Resolved::GlobalObject {
                op,
                ty: Ty::class(class_name),
            });
        }
        Err(self.fail(format!("unknown name '{name}'")))
    }

    fn this_type(&self) -> Result<Ty, CompileException> {
        self.this_class
            .as_deref()
            .map(|name| Ty::class(name))
            .ok_or_else(|| self.fail("'this' outside a class"))
    }

    fn parent_class(&self) -> Result<String, CompileException> {
        let class_name = self
            .this_class
            .as_deref()
            .ok_or_else(|| self.fail("'super' outside a class"))?;
        self.symbols
            .classes
            .get(class_name)
            .and_then(|class| class.parent.clone())
            .ok_or_else(|| self.fail(format!("{class_name} has no parent class")))
    }

    fn state_machine(&self) -> Result<String, CompileException> {
        let class_name = self
            .this_class
            .as_deref()
            .ok_or_else(|| self.fail("'parent' outside a state"))?;
        self.symbols
            .classes
            .get(class_name)
            .and_then(|class| class.state_machine.clone())
            .ok_or_else(|| self.fail(format!("'parent' used outside a state ({class_name})")))
    }

    fn field_of(&self, ty: &Ty, name: &str) -> Result<FieldInfo, CompileException> {
        if !matches!(ty.kind, TyKind::Class | TyKind::Struct) {
            return Err(self.fail(format!("'{name}' is not a member of {ty}")));
        }
        let field = self
            .symbols
            .find_field(&ty.name, name)
            .ok_or_else(|| self.fail(format!("{} has no member '{name}'", ty.name)))?;
        self.check_field_access(field)?;
        Ok(field.clone())
    }

    fn check_field_access(&self, field: &FieldInfo) -> Result<(), CompileException> {
        if self.this_class.as_deref() == Some(field.owner.as_str()) {
            return Ok(());
        }
        let mut inaccessible = field.visibility == Visibility::Private;
        if field.visibility == Visibility::Protected {
            let state_machine = self
                .this_class
                .as_deref()
                .and_then(|class| self.symbols.classes.get(class))
                .and_then(|class| class.state_machine.as_deref());
            let protected_access = self
                .this_class
                .as_deref()
                .is_some_and(|class| self.symbols.is_subclass(class, &field.owner))
                || state_machine.is_some_and(|class| self.symbols.is_subclass(class, &field.owner));
            inaccessible = !protected_access;
        }
        if inaccessible {
            return Err(self.fail(format!(
                "Cannot access {} property '{}' in class '{}' here.",
                match field.visibility {
                    Visibility::Private => "private",
                    Visibility::Protected => "protected",
                    _ => "default",
                },
                field.name,
                field.owner
            )));
        }
        Ok(())
    }

    fn type_of(&self, expression: &Expr) -> Result<Ty, CompileException> {
        match &expression.kind {
            ExprKind::IntLit(_) => Ok(Ty::int()),
            ExprKind::FloatLit { .. } => Ok(Ty::float()),
            ExprKind::StrLit(_) => Ok(Ty::string()),
            ExprKind::NameLit(_) => Ok(Ty::name_type()),
            ExprKind::BoolLit(_) => Ok(Ty::bool()),
            ExprKind::NullLit => Ok(Ty::null()),
            ExprKind::Ident(name) => match self.resolve_ident(name)? {
                Resolved::Local(ty) | Resolved::Param(ty) => Ok(ty),
                Resolved::Field(field) => Ok(field.ty),
                Resolved::EnumConstant { enum_name, .. } => Ok(Ty::enumeration(enum_name)),
                Resolved::GlobalObject { ty, .. } => Ok(ty),
            },
            ExprKind::ThisExpr => self.this_type(),
            ExprKind::SuperExpr => self.parent_class().map(Ty::class),
            ExprKind::ParentExpr | ExprKind::VirtualParentExpr => {
                self.state_machine().map(Ty::class)
            }
            ExprKind::Member { object, name } => {
                let object_type = if matches!(&object.kind, ExprKind::SuperExpr) {
                    self.this_type()?
                } else {
                    self.type_of(object)?
                };
                Ok(self.field_of(&object_type, name)?.ty)
            }
            ExprKind::Index { array, .. } => {
                let array_type = self.type_of(array)?;
                match array_type.kind {
                    TyKind::Array | TyKind::Map => {
                        Ok(*array_type.element.expect("array/map element"))
                    }
                    _ => Err(self.fail(format!("{array_type} can't be indexed"))),
                }
            }
            ExprKind::Unary { op, operand } if op == "!" => {
                let _ = operand;
                Ok(Ty::bool())
            }
            ExprKind::Unary { op, operand } if op == "~" => {
                let _ = operand;
                Ok(Ty::int())
            }
            ExprKind::Unary { operand, .. } => Ok(numeric(self.type_of(operand)?)),
            ExprKind::Binary { op, left, right } => {
                match self.plan_binary(op, &self.type_of(left)?, &self.type_of(right)?)? {
                    BinaryPlan::Internal { result, .. } => Ok(result),
                    _ => Ok(Ty::bool()),
                }
            }
            ExprKind::Assign { target, .. } => self.type_of(target),
            ExprKind::Ternary {
                then_expr,
                else_expr,
                ..
            } => {
                let then_type = self.type_of(then_expr)?;
                if then_type.kind == TyKind::Null {
                    self.type_of(else_expr)
                } else {
                    Ok(then_type)
                }
            }
            ExprKind::Cast { type_ref, .. } | ExprKind::New { type_ref, .. } => {
                self.symbols.resolve(type_ref)
            }
            ExprKind::Call { callee, .. } => match self.resolve_call(callee)? {
                Callee::Method { info, .. }
                | Callee::Global(info)
                | Callee::Wrapped { info, .. } => Ok(info.return_type),
                Callee::Map {
                    method, map_type, ..
                } => match method.as_str() {
                    "Size" => Ok(Ty::int()),
                    "Contains" | "Erase" | "TryGet" => Ok(Ty::bool()),
                    "Key" => Ok(*map_type.key.expect("map key")),
                    _ => Ok(Ty::void()),
                },
                Callee::Array {
                    method, element, ..
                } => match method.as_str() {
                    "Size" | "FindFirst" | "FindLast" => Ok(Ty::int()),
                    "Contains" | "Remove" | "RemoveFast" => Ok(Ty::bool()),
                    "Last" | "PopBack" => Ok(element),
                    _ => Ok(Ty::void()),
                },
                Callee::Constructor(name) => Ok(Ty::structure(name)),
            },
            ExprKind::Postfix { operand, .. } => self.type_of(operand),
            ExprKind::DefaultArray(_) | ExprKind::DefaultStruct(_) | ExprKind::Sequence(_) => {
                Err(self.fail("unsupported expression in value context"))
            }
        }
    }

    fn is_variable(&self, expression: &Expr) -> Result<bool, CompileException> {
        Ok(match &expression.kind {
            ExprKind::Ident(name) => matches!(
                self.resolve_ident(name)?,
                Resolved::Local(_) | Resolved::Param(_) | Resolved::Field(_)
            ),
            ExprKind::Member { .. } | ExprKind::Index { .. } => true,
            _ => false,
        })
    }

    fn gen_statement_expr(&mut self, expression: &Expr) -> Result<(), CompileException> {
        match &expression.kind {
            ExprKind::Sequence(values) => {
                for value in values {
                    self.gen_statement_expr(value)?;
                }
                Ok(())
            }
            ExprKind::Postfix { op, operand } => {
                let one = Expr {
                    kind: ExprKind::IntLit(1),
                    line: expression.line,
                };
                self.gen_assign(
                    if op == "++" { "+=" } else { "-=" },
                    operand,
                    &one,
                    expression.line,
                )
            }
            _ => self.gen(expression),
        }
    }

    fn gen_as(
        &mut self,
        expression: &Expr,
        target: &Ty,
        strictly: bool,
    ) -> Result<(), CompileException> {
        if self.gen_known_enum_constant(expression, target)? {
            return Ok(());
        }
        let source = self.type_of(expression)?;
        let from_variable = strictly && self.is_variable(expression)?;
        let conversions = self.convert_instructions(&source, target, strictly, from_variable)?;
        for conversion in conversions {
            self.add_ins(conversion);
        }
        self.gen(expression)
    }

    fn gen_known_enum_constant(
        &mut self,
        expression: &Expr,
        target: &Ty,
    ) -> Result<bool, CompileException> {
        if target.kind != TyKind::Enum {
            return Ok(false);
        }
        let ExprKind::IntLit(value) = &expression.kind else {
            return Ok(false);
        };
        let is_member = self.symbols.enums.get(&target.name).is_some_and(|info| {
            info.values
                .iter()
                .any(|(_, member_value)| *member_value as i64 == *value)
        });
        if !is_member {
            return Ok(false);
        }
        let value = i32::try_from(*value)
            .map_err(|_| self.fail("enum constant is outside the signed 32-bit range"))?;
        self.gen_enum_constant(&target.name, value);
        Ok(true)
    }

    fn gen_enum_constant(&mut self, enum_name: &str, value: i32) {
        let (is_script, fits_byte, fits_short) = {
            let info = self.symbols.enums.get(enum_name).expect("resolved enum");
            let fits = |min: i32, max: i32| {
                info.values
                    .iter()
                    .all(|(_, candidate)| *candidate >= min && *candidate <= max)
            };
            (
                info.is_script,
                fits(i8::MIN as i32, i8::MAX as i32),
                fits(i16::MIN as i32, i16::MAX as i32),
            )
        };
        let mut instruction = if is_script && fits_byte {
            let mut ins = Ins::new(Op::ByteConst);
            ins.a = value;
            ins
        } else if is_script && fits_short {
            let mut ins = Ins::new(Op::ShortConst);
            ins.a = value;
            ins
        } else {
            let mut ins = Ins::new(Op::IntConst);
            ins.a = value;
            ins
        };
        instruction.offset = 0;
        self.add_ins(instruction);
    }

    fn gen(&mut self, expression: &Expr) -> Result<(), CompileException> {
        match &expression.kind {
            ExprKind::Sequence(_) | ExprKind::Postfix { .. } => Err(self.fail("Value-producing postfix or sequence expressions are not qualified for compilation; keep this code loose.")),
            ExprKind::IntLit(0) => { self.add(Op::IntZero); Ok(()) }
            ExprKind::IntLit(1) => { self.add(Op::IntOne); Ok(()) }
            ExprKind::IntLit(value) => { let mut ins = Ins::new(Op::IntConst); ins.a = *value as i32; self.add_ins(ins); Ok(()) }
            ExprKind::FloatLit { value, .. } => { let mut ins = Ins::new(Op::FloatConst); ins.float = *value; self.add_ins(ins); Ok(()) }
            ExprKind::StrLit(value) => { let mut ins = Ins::new(Op::StringConst); ins.text = Some(value.clone()); self.add_ins(ins); Ok(()) }
            ExprKind::NameLit(value) => { let mut ins = Ins::new(Op::NameConst); ins.a = self.tables.name(if value == "None" { "" } else { value.as_str() }); self.add_ins(ins); Ok(()) }
            ExprKind::BoolLit(true) => { self.add(Op::BoolTrue); Ok(()) }
            ExprKind::BoolLit(false) => { self.add(Op::BoolFalse); Ok(()) }
            ExprKind::NullLit => { self.add(Op::Null); Ok(()) }
            ExprKind::Ident(name) => {
                match self.resolve_ident(name)? {
                    Resolved::Local(_) => { let mut ins = Ins::new(Op::LocalVar); ins.a = self.tables.name(name); self.add_ins(ins); }
                    Resolved::Param(_) => { let mut ins = Ins::new(Op::ParamVar); ins.a = self.tables.name(name); self.add_ins(ins); }
                    Resolved::Field(field) => {
                        let (name_index, scope) = self.property_of(&field);
                        let mut ins = Ins::new(if field.is_bindable { Op::BindableVar } else { Op::ObjectVar });
                        ins.a = name_index; ins.b = scope; self.add_ins(ins);
                    }
                    Resolved::EnumConstant { enum_name, value } => self.gen_enum_constant(&enum_name, value),
                    Resolved::GlobalObject { op, .. } => { self.add(op); }
                }
                Ok(())
            }
            ExprKind::ThisExpr => { self.add(Op::This); Ok(()) }
            ExprKind::ParentExpr | ExprKind::VirtualParentExpr => { self.add(Op::Parent); self.add(Op::This); Ok(()) }
            ExprKind::SuperExpr => Err(self.fail("'super' can only be followed by a member")),
            ExprKind::Member { object, name } => self.gen_member(object, name),
            ExprKind::Index { array, index } => {
                let array_type = self.type_of(array)?;
                let op = if array_type.kind == TyKind::Map { Op::MapElement } else { Op::ArrayElement };
                let mut ins = Ins::new(op); ins.a = self.tables.import_type(&array_type, self.symbols); self.add_ins(ins);
                self.gen(array)?;
                let index_type = if array_type.kind == TyKind::Map { *array_type.key.expect("map key") } else { Ty::int() };
                self.gen_as(index, &index_type, false)
            }
            ExprKind::Unary { op, operand } => self.gen_unary(op, operand, expression.line),
            ExprKind::Binary { op, left, right } => self.gen_binary(op, left, right, expression.line),
            ExprKind::Assign { op, target, value } => self.gen_assign(op, target, value, expression.line),
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                let ty = self.type_of(expression)?;
                let else_label = self.new_label(); let end = self.new_label();
                let at = self.add(Op::Conditional);
                self.jump_to(at, Slot::First, else_label); self.jump_to(at, Slot::Second, end);
                self.gen_as(cond, &Ty::bool(), false)?; self.gen_as(then_expr, &ty, false)?;
                self.place(else_label); self.gen_as(else_expr, &ty, false)?; self.place(end);
                Ok(())
            }
            ExprKind::Cast { type_ref, operand } => {
                let target = self.symbols.resolve(type_ref)?;
                if self.gen_known_enum_constant(operand, &target)? { return Ok(()); }
                let source = self.type_of(operand)?;
                if source.kind == TyKind::Class && target.kind == TyKind::Class && !self.symbols.is_subclass(&source.name, &target.name) {
                    let mut ins = Ins::new(Op::DynamicCast); ins.a = self.tables.class_type(&target.name, self.symbols); self.add_ins(ins);
                } else {
                    for ins in self.convert_instructions(&source, &target, false, false)? { self.add_ins(ins); }
                }
                self.gen(operand)
            }
            ExprKind::New { type_ref, owner } => {
                let class = self.symbols.resolve(type_ref)?;
                if class.kind != TyKind::Class { return Err(self.fail(format!("'new' needs a class, and {} isn't one", type_ref.name))); }
                let mut ins = Ins::new(Op::New); ins.a = self.tables.class_type(&class.name, self.symbols); self.add_ins(ins);
                if let Some(owner) = owner { self.gen(owner) } else { self.add(Op::Nop); Ok(()) }
            }
            ExprKind::Call { callee, args } => self.gen_call(callee, args, expression.line),
            ExprKind::DefaultArray(_) | ExprKind::DefaultStruct(_) => Err(self.fail("default aggregate expression is not valid in this expression context")),
        }
    }

    fn property_of(&mut self, field: &FieldInfo) -> (i32, i32) {
        (
            self.tables.name(&field.name),
            self.tables.class_type(&field.owner, self.symbols),
        )
    }

    fn gen_member(&mut self, object: &Expr, name: &str) -> Result<(), CompileException> {
        if matches!(&object.kind, ExprKind::SuperExpr) {
            let field = self.field_of(&self.this_type()?, name)?;
            let (name_index, scope) = self.property_of(&field);
            let mut ins = Ins::new(Op::ObjectVar);
            ins.a = name_index;
            ins.b = scope;
            self.add_ins(ins);
            return Ok(());
        }
        let object_type = self.type_of(object)?;
        let field = self.field_of(&object_type, name)?;
        if object_type.kind == TyKind::Struct {
            let (name_index, scope) = self.property_of(&field);
            let mut ins = Ins::new(Op::StructMember);
            ins.a = name_index;
            ins.b = scope;
            self.add_ins(ins);
            self.gen(object)
        } else {
            let end = self.new_label();
            let at = self.add(Op::Context);
            self.jump_to(at, Slot::First, end);
            self.gen(object)?;
            let (name_index, scope) = self.property_of(&field);
            let mut ins = Ins::new(if field.is_bindable {
                Op::BindableVar
            } else {
                Op::ObjectVar
            });
            ins.a = name_index;
            ins.b = scope;
            self.add_ins(ins);
            self.place(end);
            Ok(())
        }
    }

    fn resolve_call(&self, callee: &Expr) -> Result<Callee, CompileException> {
        match &callee.kind {
            ExprKind::Ident(name) => {
                if name == "wrappedMethod" {
                    if let Some(info) = self.wrap.target.clone() {
                        match self.wrap.kind {
                            WrapKind::Class => {
                                return Ok(Callee::Wrapped {
                                    info,
                                    is_class: true,
                                })
                            }
                            WrapKind::Global => {
                                return Ok(Callee::Wrapped {
                                    info,
                                    is_class: false,
                                })
                            }
                            WrapKind::None => {}
                        }
                    }
                }
                if let Some(class_name) = self.this_class.as_deref() {
                    if let Some(info) = self.symbols.find_method(class_name, name) {
                        return Ok(Callee::Method {
                            info: info.clone(),
                            receiver: Receiver::ImplicitThis,
                            object: None,
                        });
                    }
                }
                if let Some(info) = self.symbols.functions.get(name) {
                    return Ok(Callee::Global(info.clone()));
                }
                if self
                    .symbols
                    .classes
                    .get(name)
                    .is_some_and(|class| class.is_struct)
                {
                    return Ok(Callee::Constructor(name.clone()));
                }
                Err(self.fail(format!("unknown function '{name}'")))
            }
            ExprKind::Member { object, name } => {
                if matches!(&object.kind, ExprKind::SuperExpr) {
                    let parent = self.parent_class()?;
                    let info = self
                        .symbols
                        .find_method(&parent, name)
                        .ok_or_else(|| self.fail(format!("unknown method super.{name}")))?;
                    return Ok(Callee::Method {
                        info: info.clone(),
                        receiver: Receiver::Super,
                        object: None,
                    });
                }
                let object_type = self.type_of(object)?;
                match object_type.kind {
                    TyKind::Array => Ok(Callee::Array {
                        method: name.clone(),
                        array: (**object).clone(),
                        element: *object_type.element.expect("array element"),
                    }),
                    TyKind::Map => Ok(Callee::Map {
                        method: name.clone(),
                        map: (**object).clone(),
                        map_type: object_type,
                    }),
                    TyKind::Class => {
                        let info = self
                            .symbols
                            .find_method(&object_type.name, name)
                            .ok_or_else(|| {
                                self.fail(format!("{} has no method '{name}'", object_type.name))
                            })?;
                        Ok(Callee::Method {
                            info: info.clone(),
                            receiver: Receiver::Object,
                            object: Some((**object).clone()),
                        })
                    }
                    _ => Err(self.fail(format!("can't call '{name}' on {object_type}"))),
                }
            }
            _ => Err(self.fail("unsupported call target")),
        }
    }

    /// Unknown native signatures pass arguments through unchanged. Missing optional
    /// arguments are represented by Nop, preserving the C# parameter-slot layout.
    fn gen_args(
        &mut self,
        info: &FunctionInfo,
        args: &[Option<Expr>],
    ) -> Result<(), CompileException> {
        if info.is_opaque {
            for argument in args {
                if let Some(argument) = argument {
                    self.gen(argument)?;
                } else {
                    self.add(Op::Nop);
                }
            }
            return Ok(());
        }
        if args.len() > info.params.len() {
            return Err(self.fail(format!(
                "too many arguments ({} for {})",
                args.len(),
                info.params.len()
            )));
        }
        for (index, parameter) in info.params.iter().enumerate() {
            if let Some(Some(argument)) = args.get(index) {
                self.gen_as(argument, &parameter.ty, true)?;
            } else {
                self.add(Op::Nop);
            }
        }
        Ok(())
    }

    fn gen_call(
        &mut self,
        callee: &Expr,
        args: &[Option<Expr>],
        line: i32,
    ) -> Result<(), CompileException> {
        match self.resolve_call(callee)? {
            Callee::Wrapped { info, is_class } => {
                let end = self.new_label();
                let mut instruction = if is_class {
                    Ins::new(if info.specifiers.is_entry {
                        Op::EntryFunc
                    } else {
                        Op::VirtualFunc
                    })
                } else {
                    Ins::new(Op::FinalFunc)
                };
                instruction.b = line;
                if !is_class {
                    instruction.c = FuncRef::CURRENT;
                } else {
                    instruction.c = self.tables.name("@self");
                }
                let at = self.add_ins(instruction);
                self.jump_to(at, Slot::First, end);
                self.gen_args(&info, args)?;
                self.add(Op::ParamEnd);
                self.place(end);
                Ok(())
            }
            Callee::Global(info) => {
                let function = if self.is_global && info.name == self.function_name {
                    FuncRef::CURRENT
                } else {
                    FuncRef::import(self.tables.import_function(&info.name, None, self.symbols))
                };
                let end = self.new_label();
                let mut instruction = Ins::new(Op::FinalFunc);
                instruction.b = line;
                instruction.c = function;
                let at = self.add_ins(instruction);
                self.jump_to(at, Slot::First, end);
                self.gen_args(&info, args)?;
                self.add(Op::ParamEnd);
                self.place(end);
                Ok(())
            }
            Callee::Method {
                info,
                receiver,
                object,
            } => {
                let context_end = if receiver == Receiver::Object {
                    let end = self.new_label();
                    let at = self.add(Op::Context);
                    self.jump_to(at, Slot::First, end);
                    self.gen(object.as_ref().expect("object receiver"))?;
                    Some(end)
                } else {
                    None
                };
                let via_parent = receiver == Receiver::Object
                    && object
                        .as_ref()
                        .is_some_and(|value| matches!(&value.kind, ExprKind::ParentExpr));
                let via_virtual_parent = receiver == Receiver::Object
                    && object
                        .as_ref()
                        .is_some_and(|value| matches!(&value.kind, ExprKind::VirtualParentExpr));
                self.invoke(
                    &info,
                    args,
                    line,
                    receiver == Receiver::Super,
                    via_parent,
                    via_virtual_parent,
                )?;
                if let Some(end) = context_end {
                    self.place(end);
                }
                Ok(())
            }
            Callee::Array {
                method,
                array,
                element,
            } => self.gen_array_call(&method, &array, &element, args),
            Callee::Map {
                method,
                map,
                map_type,
            } => self.gen_map_call(&method, &map, &map_type, args),
            Callee::Constructor(name) => self.gen_constructor(&name, args),
        }
    }

    fn gen_array_call(
        &mut self,
        method: &str,
        array: &Expr,
        element: &Ty,
        args: &[Option<Expr>],
    ) -> Result<(), CompileException> {
        let array_type = self.type_of(array)?;
        let type_ref = self.tables.import_type(&array_type, self.symbols);
        let (mut op, params): (Op, Vec<Ty>) = match method {
            "Size" => (Op::ArraySize, vec![]),
            "Clear" => (Op::ArrayClear, vec![]),
            "PushBack" => (Op::ArrayPushBack, vec![element.clone()]),
            "PopBack" => (Op::ArrayPopBack, vec![]),
            "Insert" => (Op::ArrayInsert, vec![Ty::int(), element.clone()]),
            "Remove" => (Op::ArrayRemove, vec![element.clone()]),
            "RemoveFast" => (Op::ArrayRemoveFast, vec![element.clone()]),
            "Contains" => (Op::ArrayContains, vec![element.clone()]),
            "FindFirst" => (Op::ArrayFindFirst, vec![element.clone()]),
            "FindLast" => (Op::ArrayFindLast, vec![element.clone()]),
            "Resize" => (Op::ArrayResize, vec![Ty::int()]),
            "Grow" => (Op::ArrayGrow, vec![Ty::int()]),
            "Erase" => (Op::ArrayErase, vec![Ty::int()]),
            "EraseFast" => (Op::ArrayEraseFast, vec![Ty::int()]),
            "Last" => (Op::ArrayLast, vec![]),
            _ => return Err(self.fail(format!("arrays have no method '{method}'"))),
        };
        if args.len() != params.len() {
            return Err(self.fail(format!(
                "array {method} takes {} arguments, not {}",
                params.len(),
                args.len()
            )));
        }
        if let Some(Some(first)) = args.first() {
            let use_reference = match &first.kind {
                ExprKind::Ident(name) => match self.resolve_ident(name)? {
                    Resolved::Local(_) | Resolved::Param(_) => true,
                    Resolved::Field(field) => !field.is_const,
                    _ => false,
                },
                ExprKind::Member { object, name } => {
                    !self.field_of(&self.type_of(object)?, name)?.is_const
                }
                ExprKind::Index { .. } => true,
                _ => false,
            };
            if use_reference {
                op = match op {
                    Op::ArrayContains => Op::ArrayContainsFast,
                    Op::ArrayFindFirst => Op::ArrayFindFirstFast,
                    Op::ArrayFindLast => Op::ArrayFindLastFast,
                    Op::ArrayRemove => Op::ArrayRemoveFast,
                    other => other,
                };
            }
        }
        let mut instruction = Ins::new(op);
        instruction.a = type_ref;
        self.add_ins(instruction);
        self.gen(array)?;
        for (argument, parameter) in args.iter().zip(params.iter()) {
            let argument = argument
                .as_ref()
                .ok_or_else(|| self.fail("an argument is missing"))?;
            self.gen_as(argument, parameter, false)?;
        }
        Ok(())
    }

    fn is_writable_map_output(&self, expression: &Expr) -> Result<bool, CompileException> {
        match &expression.kind {
            ExprKind::Ident(name) => Ok(match self.resolve_ident(name)? {
                Resolved::Local(_) | Resolved::Param(_) => true,
                Resolved::Field(field) => !field.is_const,
                _ => false,
            }),
            ExprKind::Member { object, name } => {
                let object_type = self.type_of(object)?;
                let field = self.field_of(&object_type, name)?;
                if field.is_const
                    || matches!(&object.kind, ExprKind::Ident(identifier)
                    if matches!(self.resolve_ident(identifier)?, Resolved::GlobalObject { .. }))
                {
                    return Ok(false);
                }
                if object_type.kind == TyKind::Struct {
                    self.is_writable_map_output(object)
                } else {
                    Ok(true)
                }
            }
            ExprKind::Index { array, .. } => self.is_writable_map_output(array),
            _ => Ok(false),
        }
    }

    fn gen_map_call(
        &mut self,
        method: &str,
        map: &Expr,
        map_type: &Ty,
        args: &[Option<Expr>],
    ) -> Result<(), CompileException> {
        let key = map_type.key.as_deref().expect("map key").clone();
        let value = map_type.element.as_deref().expect("map value").clone();
        let (op, params): (Op, Vec<Ty>) = match method {
            "Clear" => (Op::MapClear, vec![]),
            "Size" => (Op::MapSize, vec![]),
            "Contains" => (Op::MapContains, vec![key]),
            "Erase" => (Op::MapErase, vec![key]),
            "TryGet" => (Op::MapTryGet, vec![key, value.clone()]),
            "Key" => (Op::MapKey, vec![Ty::int()]),
            _ => return Err(self.fail(format!("maps have no method '{method}'"))),
        };
        if args.len() != params.len() {
            return Err(self.fail(format!(
                "map {method} takes {} arguments, not {}",
                params.len(),
                args.len()
            )));
        }
        if method == "TryGet" {
            let output = args.get(1).and_then(Option::as_ref);
            if let Some(output) = output {
                if !self.is_writable_map_output(output)? || self.type_of(output)? != value {
                    return Err(self.fail(format!(
                        "map TryGet needs an assignable {value} as its second argument"
                    )));
                }
            } else {
                return Err(self.fail(format!(
                    "map TryGet needs an assignable {value} as its second argument"
                )));
            }
        }
        let mut instruction = Ins::new(op);
        instruction.a = self.tables.import_type(map_type, self.symbols);
        self.add_ins(instruction);
        self.gen(map)?;
        for (index, (argument, parameter)) in args.iter().zip(params.iter()).enumerate() {
            let argument = argument
                .as_ref()
                .ok_or_else(|| self.fail("an argument is missing"))?;
            if method == "TryGet" && index == 1 {
                self.gen(argument)?;
            } else {
                self.gen_as(argument, parameter, false)?;
            }
        }
        Ok(())
    }

    fn gen_constructor(
        &mut self,
        name: &str,
        args: &[Option<Expr>],
    ) -> Result<(), CompileException> {
        let class = self
            .symbols
            .classes
            .get(name)
            .ok_or_else(|| self.fail(format!("unknown struct '{name}'")))?;
        let fields: Vec<Ty> = class
            .field_order
            .iter()
            .map(|field_name| {
                class
                    .fields
                    .get(field_name)
                    .expect("struct field order references a registered field")
                    .ty
                    .clone()
            })
            .collect();
        let type_ref = self.tables.import_type(&Ty::structure(name), self.symbols);
        let mut instruction = Ins::new(Op::Constructor);
        instruction.a = args.len() as i32;
        instruction.b = type_ref;
        self.add_ins(instruction);
        for (argument, field_type) in args.iter().zip(fields.iter()) {
            let argument = argument
                .as_ref()
                .ok_or_else(|| self.fail("an argument is missing"))?;
            self.gen_as(argument, field_type, false)?;
        }
        Ok(())
    }

    fn invoke(
        &mut self,
        info: &FunctionInfo,
        args: &[Option<Expr>],
        line: i32,
        is_super: bool,
        via_parent: bool,
        via_virtual_parent: bool,
    ) -> Result<(), CompileException> {
        if info.specifiers.is_entry && !self.specifiers.is_entry && !self.specifiers.is_event {
            self.warnings.push((
                line,
                format!(
                "Entry function '{}' should be called only from events or other entry functions.",
                info.name
            ),
            ));
        }
        let end = self.new_label();
        let instruction = if info.specifiers.is_entry && !is_super {
            let mut instruction = Ins::new(Op::EntryFunc);
            instruction.c = self.tables.name(&info.name);
            instruction
        } else if is_super || via_parent || info.is_final_call() {
            let owner = info
                .owner
                .as_deref()
                .ok_or_else(|| self.fail(format!("{} has no class", info.name)))?;
            let function = if is_super
                || Some(owner) != self.this_class.as_deref()
                || info.name != self.function_name
            {
                FuncRef::import(
                    self.tables
                        .import_function(&info.name, Some(owner), self.symbols),
                )
            } else {
                FuncRef::CURRENT
            };
            let mut instruction = Ins::new(Op::FinalFunc);
            instruction.b = line;
            instruction.c = function;
            instruction
        } else if via_virtual_parent && !is_super {
            let name = if self.wrap.kind == WrapKind::None && info.name == self.function_name {
                "@self"
            } else {
                &info.name
            };
            let mut instruction = Ins::new(Op::VirtualParentFunc);
            instruction.b = line;
            instruction.c = self.tables.name(name);
            instruction
        } else {
            let name = if self.wrap.kind == WrapKind::None && info.name == self.function_name {
                "@self"
            } else {
                &info.name
            };
            let mut instruction = Ins::new(Op::VirtualFunc);
            instruction.b = line;
            instruction.c = self.tables.name(name);
            instruction
        };
        let at = self.add_ins(instruction);
        self.jump_to(at, Slot::First, end);
        self.gen_args(info, args)?;
        self.add(Op::ParamEnd);
        self.place(end);
        Ok(())
    }

    fn internal_call<F>(
        &mut self,
        name: &str,
        line: i32,
        operands: F,
    ) -> Result<(), CompileException>
    where
        F: FnOnce(&mut Self) -> Result<(), CompileException>,
    {
        let index = operators::index_of(name);
        if index < 0 {
            return Err(self.fail(format!("unknown operator {name}")));
        }
        let end = self.new_label();
        let mut instruction = Ins::new(Op::FinalFunc);
        instruction.b = line;
        instruction.c = FuncRef::operator(index);
        let at = self.add_ins(instruction);
        self.jump_to(at, Slot::First, end);
        operands(self)?;
        self.add(Op::ParamEnd);
        self.place(end);
        Ok(())
    }

    fn gen_unary(&mut self, op: &str, operand: &Expr, line: i32) -> Result<(), CompileException> {
        match op {
            "!" => self.internal_call("LogicNot_Bool", line, |this| {
                this.gen_as(operand, &Ty::bool(), false)
            }),
            "~" => self.internal_call("BitNot_Int32", line, |this| {
                this.gen_as(operand, &Ty::int(), false)
            }),
            _ => {
                let ty = numeric(self.type_of(operand)?);
                let tag =
                    type_tag(&ty).ok_or_else(|| self.fail(format!("{ty} can't be negated")))?;
                self.internal_call(&format!("Neg_{tag}"), line, |this| {
                    this.gen_as(operand, &ty, false)
                })
            }
        }
    }

    fn gen_binary(
        &mut self,
        op: &str,
        left: &Expr,
        right: &Expr,
        line: i32,
    ) -> Result<(), CompileException> {
        let plan = self.plan_binary(op, &self.type_of(left)?, &self.type_of(right)?)?;
        match plan {
            BinaryPlan::Logic(name) => self.internal_call(&name, line, |this| {
                this.gen_as(left, &Ty::bool(), false)?;
                let after = this.new_label();
                let at = this.add(Op::Skip);
                this.jump_to(at, Slot::First, after);
                this.gen_as(right, &Ty::bool(), false)?;
                this.place(after);
                Ok(())
            }),
            BinaryPlan::HandleAnd => self.internal_call(
                "LogicAnd_handle_IScriptable_handle_IScriptable",
                line,
                |this| {
                    this.gen(left)?;
                    this.gen(right)
                },
            ),
            BinaryPlan::Internal {
                name,
                left: left_ty,
                right: right_ty,
                ..
            } => self.internal_call(&name, line, |this| {
                this.gen_as(left, &left_ty, false)?;
                this.gen_as(right, &right_ty, false)
            }),
            BinaryPlan::Test { equal, ty } => {
                let mut ins = Ins::new(if equal {
                    Op::TestEqual
                } else {
                    Op::TestNotEqual
                });
                ins.a = self.tables.import_type(&ty, self.symbols);
                self.add_ins(ins);
                self.gen_as(left, &ty, false)?;
                self.gen_as(right, &ty, false)
            }
        }
    }

    fn gen_assign(
        &mut self,
        op: &str,
        target: &Expr,
        value: &Expr,
        line: i32,
    ) -> Result<(), CompileException> {
        let target_type = self.type_of(target)?;
        if op == "=" {
            self.add(Op::Assign);
            self.gen(target)?;
            return self.gen_as(value, &target_type, true);
        }
        let value_type = numeric(self.type_of(value)?);
        let prefix =
            operator_prefix(op).ok_or_else(|| self.fail(format!("unsupported operator {op}")))?;
        let target_tag = type_tag(&target_type)
            .ok_or_else(|| self.fail(format!("{op} can't be used on {target_type}")))?;
        let mut candidates = vec![value_type.clone()];
        if matches!(value_type.kind, TyKind::Int | TyKind::Byte) {
            candidates.push(Ty::float());
        }
        candidates.push(target_type.clone());
        candidates.push(Ty::float());
        candidates.push(Ty::int());
        for candidate in candidates {
            let Some(tag) = type_tag(&candidate) else {
                continue;
            };
            let name = format!("Assign{prefix}_{target_tag}_{tag}");
            if operators::index_of(&name) < 0 {
                continue;
            }
            return self.internal_call(&name, line, |this| {
                this.gen(target)?;
                this.gen_as(value, &candidate, false)
            });
        }
        Err(self.fail(format!(
            "there is no operator {op} for {target_type} and {value_type}"
        )))
    }

    fn plan_binary(&self, op: &str, left: &Ty, right: &Ty) -> Result<BinaryPlan, CompileException> {
        match op {
            "&&" if left.is_class() && right.is_class() => return Ok(BinaryPlan::HandleAnd),
            "&&" => return Ok(BinaryPlan::Logic("LogicAnd_Bool_Bool".to_owned())),
            "||" => return Ok(BinaryPlan::Logic("LogicOr_Bool_Bool".to_owned())),
            "+" if left.kind == TyKind::String
                || right.kind == TyKind::String
                || left.kind == TyKind::Name && right.kind == TyKind::Name =>
            {
                return Ok(BinaryPlan::Internal {
                    name: "Add_String_String".to_owned(),
                    left: Ty::string(),
                    right: Ty::string(),
                    result: Ty::string(),
                });
            }
            _ => {}
        }
        let prefix =
            operator_prefix(op).ok_or_else(|| self.fail(format!("unsupported operator {op}")))?;
        let comparison = matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=");
        let l0 = numeric(left.clone());
        let r0 = numeric(right.clone());
        let mut candidates = vec![(l0.clone(), r0.clone())];
        if l0.kind == TyKind::Int && r0.kind == TyKind::Float
            || l0.kind == TyKind::Float && r0.kind == TyKind::Int
        {
            candidates.push((Ty::float(), Ty::float()));
        } else if l0.kind == TyKind::Byte && matches!(r0.kind, TyKind::Int | TyKind::Byte)
            || l0.kind == TyKind::Int && r0.kind == TyKind::Byte
        {
            candidates.push((Ty::int(), Ty::int()));
            candidates.push((Ty::byte(), Ty::byte()));
        } else if r0.kind == TyKind::Int {
            candidates.push((l0.clone(), Ty::float()));
        } else if l0.kind == TyKind::Int {
            candidates.push((Ty::float(), r0.clone()));
        }
        for (left_ty, right_ty) in candidates {
            let (Some(left_tag), Some(right_tag)) = (type_tag(&left_ty), type_tag(&right_ty))
            else {
                continue;
            };
            let name = format!("{prefix}_{left_tag}_{right_tag}");
            if operators::index_of(&name) < 0 {
                continue;
            }
            let result = if comparison {
                Ty::bool()
            } else if left_ty.kind == TyKind::Float && right_ty.kind == TyKind::Struct {
                right_ty.clone()
            } else {
                left_ty.clone()
            };
            return Ok(BinaryPlan::Internal {
                name,
                left: left_ty,
                right: right_ty,
                result,
            });
        }
        if op == "==" || op == "!=" {
            return Ok(BinaryPlan::Test {
                equal: op == "==",
                ty: if left.kind == TyKind::Null {
                    right.clone()
                } else {
                    left.clone()
                },
            });
        }
        Err(self.fail(format!("there is no operator {op} for {left} and {right}")))
    }

    fn convert_instructions(
        &mut self,
        from: &Ty,
        to: &Ty,
        implicitly: bool,
        from_variable: bool,
    ) -> Result<Vec<Ins>, CompileException> {
        if from == to {
            return Ok(Vec::new());
        }
        if implicitly && !self.is_implicit(from, to) {
            let source = format!(
                "{}{}",
                if from_variable { "&" } else { "" },
                message_name(from)
            );
            let target = message_name(to);
            let message = if self.is_explicit_only(from, to) {
                format!("No implicit cast exists for converting '{source}' to '{target}'")
            } else {
                format!("Unable to convert from '{source}' to '{target}'")
            };
            return Err(self.fail(message));
        }
        let mut result = Vec::new();
        match (from.kind, to.kind) {
            (TyKind::Null, _)
            | (TyKind::Class, TyKind::Class)
            | (TyKind::Enum, TyKind::Enum)
            | (TyKind::Array, TyKind::Array)
            | (TyKind::Map, TyKind::Map)
            | (TyKind::Struct, TyKind::Struct)
            | (TyKind::Primitive, _)
            | (_, TyKind::Primitive)
            | (_, TyKind::Void) => {}
            (TyKind::Class, TyKind::Bool) => result.push(Ins::new(Op::ObjectToBool)),
            (TyKind::Class, TyKind::String) => result.push(Ins::new(Op::ObjectToString)),
            (TyKind::Int, TyKind::Float) => result.push(Ins::new(Op::IntToFloat)),
            (TyKind::Int, TyKind::Byte) => result.push(Ins::new(Op::IntToByte)),
            (TyKind::Int, TyKind::Bool) => result.push(Ins::new(Op::IntToBool)),
            (TyKind::Int, TyKind::String) => result.push(Ins::new(Op::IntToString)),
            (TyKind::Int, TyKind::Enum) => {
                let mut ins = Ins::new(Op::IntToEnum);
                ins.a = self
                    .tables
                    .import_type(&Ty::enumeration(to.name.clone()), self.symbols);
                result.push(ins);
            }
            (TyKind::Byte, TyKind::Int) => result.push(Ins::new(Op::ByteToInt)),
            (TyKind::Byte, TyKind::Float) => result.push(Ins::new(Op::ByteToFloat)),
            (TyKind::Byte, TyKind::Bool) => result.push(Ins::new(Op::ByteToBool)),
            (TyKind::Byte, TyKind::String) => result.push(Ins::new(Op::ByteToString)),
            (TyKind::Float, TyKind::Int) => result.push(Ins::new(Op::FloatToInt)),
            (TyKind::Float, TyKind::Byte) => result.push(Ins::new(Op::FloatToByte)),
            (TyKind::Float, TyKind::Bool) => result.push(Ins::new(Op::FloatToBool)),
            (TyKind::Float, TyKind::String) => result.push(Ins::new(Op::FloatToString)),
            (TyKind::Bool, TyKind::Int) => result.push(Ins::new(Op::BoolToInt)),
            (TyKind::Bool, TyKind::Byte) => result.push(Ins::new(Op::BoolToByte)),
            (TyKind::Bool, TyKind::Float) => result.push(Ins::new(Op::BoolToFloat)),
            (TyKind::Bool, TyKind::String) => result.push(Ins::new(Op::BoolToString)),
            (TyKind::Name, TyKind::String) => result.push(Ins::new(Op::NameToString)),
            (TyKind::Name, TyKind::Bool) => result.push(Ins::new(Op::NameToBool)),
            (TyKind::String, TyKind::Int) => result.push(Ins::new(Op::StringToInt)),
            (TyKind::String, TyKind::Float) => result.push(Ins::new(Op::StringToFloat)),
            (TyKind::String, TyKind::Bool) => result.push(Ins::new(Op::StringToBool)),
            (TyKind::String, TyKind::Byte) => result.push(Ins::new(Op::StringToByte)),
            (TyKind::Enum, TyKind::Int) => {
                let mut ins = Ins::new(Op::EnumToInt);
                ins.a = self
                    .tables
                    .import_type(&Ty::enumeration(from.name.clone()), self.symbols);
                result.push(ins);
            }
            (TyKind::Enum, TyKind::String) => {
                let mut ins = Ins::new(Op::EnumToString);
                ins.a = self
                    .tables
                    .import_type(&Ty::enumeration(from.name.clone()), self.symbols);
                result.push(ins);
            }
            (TyKind::Enum, TyKind::Float | TyKind::Bool | TyKind::Byte) => {
                result.extend(self.convert_instructions(&Ty::int(), to, false, false)?);
                let mut ins = Ins::new(Op::EnumToInt);
                ins.a = self
                    .tables
                    .import_type(&Ty::enumeration(from.name.clone()), self.symbols);
                result.push(ins);
            }
            _ => {
                return Err(self.fail(format!(
                    "No implicit cast exists for converting '{}' to '{}'",
                    from.rtti_name(),
                    to.rtti_name()
                )))
            }
        }
        Ok(result)
    }

    fn is_implicit(&self, from: &Ty, to: &Ty) -> bool {
        use TyKind::*;
        match (from.kind, to.kind) {
            (Null, Class) => true,
            (Class, Class) => self.symbols.is_subclass(&from.name, &to.name),
            (Class, Bool | String) => true,
            (Int, Float | Byte | Bool | String | Enum) => true,
            (Byte, Int | Float | Bool | String) => true,
            (Float, Bool | String) | (Bool, String) | (String, Bool) | (Name, String) => true,
            (Enum, Int | String) => true,
            (Enum, Enum) => from.name == to.name,
            (Array, Array) | (Map, Map) | (Struct, Struct) => true,
            (Primitive, _) | (_, Primitive) | (_, Void) => true,
            _ => false,
        }
    }

    fn is_explicit_only(&self, from: &Ty, to: &Ty) -> bool {
        use TyKind::*;
        match (from.kind, to.kind) {
            (Float | Bool | String, Int | Byte) | (Bool | String, Float) | (Name, Bool) => true,
            (Class, Class) => self.symbols.is_subclass(&to.name, &from.name),
            _ => false,
        }
    }
}

fn collect_locals(statements: &[Stmt], output: &mut Vec<(String, TypeRef)>) {
    for statement in statements {
        collect_locals_in(statement, output);
    }
}

fn collect_locals_in(statement: &Stmt, output: &mut Vec<(String, TypeRef)>) {
    match &statement.kind {
        StmtKind::VarStmt(declaration) => {
            for name in &declaration.names {
                output.push((name.clone(), declaration.type_ref.clone()));
            }
        }
        StmtKind::IfStmt {
            then_branch,
            else_branch,
            ..
        } => {
            collect_locals_in(then_branch, output);
            if let Some(otherwise) = else_branch {
                collect_locals_in(otherwise, output);
            }
        }
        StmtKind::WhileStmt { body, .. }
        | StmtKind::DoWhileStmt { body, .. }
        | StmtKind::ForStmt { body, .. } => collect_locals_in(body, output),
        StmtKind::SwitchStmt { items, .. } => {
            for item in items {
                if let SwitchItem::StmtItem(statement) = item {
                    collect_locals_in(statement, output);
                }
            }
        }
        StmtKind::BlockStmt(statements) => collect_locals(statements, output),
        _ => {}
    }
}

fn numeric(ty: Ty) -> Ty {
    if ty.kind == TyKind::Enum {
        Ty::int()
    } else {
        ty
    }
}

fn type_tag(ty: &Ty) -> Option<String> {
    match ty.kind {
        TyKind::Int => Some("Int32".to_owned()),
        TyKind::Float => Some("Float".to_owned()),
        TyKind::Byte => Some("Uint8".to_owned()),
        TyKind::String => Some("String".to_owned()),
        TyKind::Bool => Some("Bool".to_owned()),
        TyKind::Struct | TyKind::Primitive => Some(ty.name.clone()),
        _ => None,
    }
}

fn operator_prefix(op: &str) -> Option<&'static str> {
    Some(match op {
        "+" | "+=" => "Add",
        "-" | "-=" => "Subtract",
        "*" | "*=" => "Multiply",
        "/" | "/=" => "Divide",
        "%" => "Modulo",
        "&" | "&=" => "And",
        "|" | "|=" => "Or",
        "^" => "Xor",
        "==" => "Equal",
        "!=" => "NotEqual",
        "<" => "Less",
        "<=" => "LessEqual",
        ">" => "Greater",
        ">=" => "GreaterEqual",
        _ => return None,
    })
}

fn message_name(ty: &Ty) -> String {
    if ty.kind == TyKind::Class {
        format!("handle:{}", ty.name)
    } else {
        ty.rtti_name()
    }
}

fn global_object_of(name: &str) -> Option<(Op, &'static str)> {
    Some(match name {
        "theGame" => (Op::TheGame, "CR4Game"),
        "thePlayer" => (Op::ThePlayer, "CR4Player"),
        "theCamera" => (Op::TheCamera, "CCameraDirector"),
        "theSound" => (Op::TheSound, "CScriptSoundSystem"),
        "theDebug" => (Op::TheDebug, "CDebugAttributesManager"),
        "theTimer" => (Op::TheTimer, "CTimerScriptKeyword"),
        "theInput" => (Op::TheInput, "CInputManager"),
        "theTelemetry" => (Op::TheTelemetry, "CR4TelemetryScriptProxy"),
        "theHud" => (Op::TheHud, "CR4Hud"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{FieldDecl, FunctionSpecifiers, Stmt};
    use crate::symbols::Symbols;

    #[test]
    fn collects_function_scope_locals_from_nested_control_flow() {
        let int_type = TypeRef::new("int");
        let local = |name: &str| Stmt {
            line: 2,
            kind: StmtKind::VarStmt(FieldDecl {
                names: vec![name.to_owned()],
                type_ref: int_type.clone(),
                specifiers: Default::default(),
                annotation: None,
                initializer: None,
                line: 2,
                is_binding: false,
                binding: None,
            }),
        };
        let body = vec![Stmt {
            line: 1,
            kind: StmtKind::IfStmt {
                cond: Expr {
                    line: 1,
                    kind: ExprKind::BoolLit(true),
                },
                then_branch: Box::new(local("inside")),
                else_branch: Some(Box::new(Stmt {
                    line: 3,
                    kind: StmtKind::BlockStmt(vec![local("nested")]),
                })),
            },
        }];
        let mut locals = Vec::new();
        collect_locals(&body, &mut locals);
        assert_eq!(
            locals,
            vec![
                ("inside".to_owned(), int_type.clone()),
                ("nested".to_owned(), int_type)
            ]
        );
    }

    #[test]
    fn emits_simple_return_body_with_vm_return_prefix() {
        let declaration = FunctionDecl {
            name: "GetValue".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: Some(TypeRef::new("int")),
            body: Some(vec![Stmt {
                line: 4,
                kind: StmtKind::ReturnStmt(Some(Expr {
                    line: 4,
                    kind: ExprKind::IntLit(7),
                })),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &declaration,
            None,
            Wrap::default(),
        )
        .unwrap();
        assert_eq!(body.code[0].op, Op::Return);
        assert_eq!(body.code[1].op, Op::Line);
        assert_eq!(body.code[2].op, Op::IntConst);
        assert_eq!(body.code[2].a, 7);
        assert_eq!(body.code[3].op, Op::Nop);
    }

    #[test]
    fn resolves_if_branch_offsets_using_vm_runtime_instruction_sizes() {
        let declaration = FunctionDecl {
            name: "Branch".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(vec![Stmt {
                line: 3,
                kind: StmtKind::IfStmt {
                    cond: Expr {
                        line: 3,
                        kind: ExprKind::BoolLit(true),
                    },
                    then_branch: Box::new(Stmt {
                        line: 4,
                        kind: StmtKind::ReturnStmt(None),
                    }),
                    else_branch: None,
                },
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &declaration,
            None,
            Wrap::default(),
        )
        .unwrap();
        assert_eq!(body.code[1].op, Op::JumpIfFalse);
        // Line(6 runtime bytes) + JumpIfFalse(3) + BoolTrue(1) + Return(1)
        // + Line(6) + Nop(1) places the branch target at runtime offset 18.
        // The jump field ends at offset 9, so its relative displacement is 9.
        assert_eq!(body.code[1].a, 9);
    }

    #[test]
    fn emits_global_function_calls_with_import_references_and_typed_arguments() {
        use crate::symbols::{FunctionInfo, ParamInfo};
        let mut symbols = Symbols::default();
        symbols.functions.insert(
            "Helper",
            FunctionInfo {
                name: "Helper".to_owned(),
                owner: None,
                params: vec![ParamInfo {
                    name: "value".to_owned(),
                    ty: Ty::int(),
                    is_optional: false,
                    is_out: false,
                }],
                return_type: Ty::int(),
                specifiers: FunctionSpecifiers::default(),
                is_opaque: false,
            },
        );
        let call = Expr {
            line: 5,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 5,
                    kind: ExprKind::Ident("Helper".to_owned()),
                }),
                args: vec![Some(Expr {
                    line: 5,
                    kind: ExprKind::IntLit(42),
                })],
            },
        };
        let declaration = FunctionDecl {
            name: "Main".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: Some(TypeRef::new("int")),
            body: Some(vec![Stmt {
                line: 5,
                kind: StmtKind::ReturnStmt(Some(call)),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body =
            FunctionCompiler::compile(&symbols, &mut tables, &declaration, None, Wrap::default())
                .unwrap();
        let call_at = body
            .code
            .iter()
            .position(|instruction| instruction.op == Op::FinalFunc)
            .unwrap();
        assert_eq!(body.code[call_at].c, FuncRef::import(0));
        assert_eq!(body.code[call_at + 1].op, Op::IntConst);
        assert_eq!(body.code[call_at + 1].a, 42);
        assert_eq!(body.code[call_at + 2].op, Op::ParamEnd);
        assert_eq!(tables.import_functions.len(), 1);
    }

    #[test]
    fn emits_virtual_method_calls_through_object_context() {
        use crate::symbols::{ClassInfo, FunctionInfo};
        let mut symbols = Symbols::default();
        let mut class = ClassInfo::new("Player".to_owned(), "Player".to_owned(), None, false, 0);
        class.methods.insert(
            "Tick",
            FunctionInfo {
                name: "Tick".to_owned(),
                owner: Some("Player".to_owned()),
                params: Vec::new(),
                return_type: Ty::void(),
                specifiers: FunctionSpecifiers::default(),
                is_opaque: false,
            },
        );
        symbols.classes.insert("Player", class);
        let call = Expr {
            line: 6,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 6,
                    kind: ExprKind::Member {
                        object: Box::new(Expr {
                            line: 6,
                            kind: ExprKind::ThisExpr,
                        }),
                        name: "Tick".to_owned(),
                    },
                }),
                args: Vec::new(),
            },
        };
        let declaration = FunctionDecl {
            name: "Run".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(vec![Stmt {
                line: 6,
                kind: StmtKind::ExprStmt(call),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &symbols,
            &mut tables,
            &declaration,
            Some("Player"),
            Wrap::default(),
        )
        .unwrap();
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::Context));
        let virtual_call = body
            .code
            .iter()
            .find(|instruction| instruction.op == Op::VirtualFunc)
            .unwrap();
        assert_eq!(tables.strings[virtual_call.c as usize], "Tick");
    }

    #[test]
    fn preserves_super_parent_and_virtual_parent_dispatch_modes() {
        use crate::symbols::{ClassInfo, FunctionInfo};
        let mut symbols = Symbols::default();
        let mut base = ClassInfo::new("Base".to_owned(), "Base".to_owned(), None, false, 0);
        base.methods.insert(
            "BaseCall",
            FunctionInfo {
                name: "BaseCall".to_owned(),
                owner: Some("Base".to_owned()),
                params: Vec::new(),
                return_type: Ty::void(),
                specifiers: FunctionSpecifiers::default(),
                is_opaque: false,
            },
        );
        let mut machine =
            ClassInfo::new("Machine".to_owned(), "Machine".to_owned(), None, false, 1);
        machine.methods.insert(
            "StateCall",
            FunctionInfo {
                name: "StateCall".to_owned(),
                owner: Some("Machine".to_owned()),
                params: Vec::new(),
                return_type: Ty::void(),
                specifiers: FunctionSpecifiers::default(),
                is_opaque: false,
            },
        );
        let mut child = ClassInfo::new(
            "Child".to_owned(),
            "Child".to_owned(),
            Some("Base".to_owned()),
            false,
            2,
        );
        child.state_machine = Some("Machine".to_owned());
        symbols.classes.insert("Base", base);
        symbols.classes.insert("Machine", machine);
        symbols.classes.insert("Child", child);

        let call = |receiver: ExprKind, name: &str, line: i32| Expr {
            line,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line,
                    kind: ExprKind::Member {
                        object: Box::new(Expr {
                            line,
                            kind: receiver,
                        }),
                        name: name.to_owned(),
                    },
                }),
                args: Vec::new(),
            },
        };
        let declaration = FunctionDecl {
            name: "Run".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(vec![
                Stmt {
                    line: 11,
                    kind: StmtKind::ExprStmt(call(ExprKind::SuperExpr, "BaseCall", 11)),
                },
                Stmt {
                    line: 12,
                    kind: StmtKind::ExprStmt(call(ExprKind::ParentExpr, "StateCall", 12)),
                },
                Stmt {
                    line: 13,
                    kind: StmtKind::ExprStmt(call(ExprKind::VirtualParentExpr, "StateCall", 13)),
                },
            ]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &symbols,
            &mut tables,
            &declaration,
            Some("Child"),
            Wrap::default(),
        )
        .unwrap();
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::FinalFunc));
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::VirtualParentFunc));
        assert_eq!(
            body.code
                .iter()
                .filter(|instruction| instruction.op == Op::Context)
                .count(),
            2
        );
    }

    #[test]
    fn entry_method_calls_use_entry_opcode_and_defer_warning() {
        use crate::symbols::{ClassInfo, FunctionInfo};
        let mut symbols = Symbols::default();
        let mut class = ClassInfo::new("Actor".to_owned(), "Actor".to_owned(), None, false, 0);
        let mut entry_specifiers = FunctionSpecifiers::default();
        entry_specifiers.is_entry = true;
        class.methods.insert(
            "Begin",
            FunctionInfo {
                name: "Begin".to_owned(),
                owner: Some("Actor".to_owned()),
                params: Vec::new(),
                return_type: Ty::void(),
                specifiers: entry_specifiers,
                is_opaque: false,
            },
        );
        symbols.classes.insert("Actor", class);
        let call = Expr {
            line: 10,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 10,
                    kind: ExprKind::Ident("Begin".to_owned()),
                }),
                args: Vec::new(),
            },
        };
        let declaration = FunctionDecl {
            name: "Run".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(vec![Stmt {
                line: 10,
                kind: StmtKind::ExprStmt(call),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &symbols,
            &mut tables,
            &declaration,
            Some("Actor"),
            Wrap::default(),
        )
        .unwrap();
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::EntryFunc));
        assert_eq!(body.warnings, vec![(10, "Entry function 'Begin' should be called only from events or other entry functions.".to_owned())]);
    }

    #[test]
    fn wrapped_class_and_global_calls_keep_their_special_targets() {
        use crate::symbols::FunctionInfo;
        let class_target = FunctionInfo {
            name: "Tick".to_owned(),
            owner: Some("Actor".to_owned()),
            params: Vec::new(),
            return_type: Ty::void(),
            specifiers: FunctionSpecifiers::default(),
            is_opaque: false,
        };
        let call = Expr {
            line: 15,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 15,
                    kind: ExprKind::Ident("wrappedMethod".to_owned()),
                }),
                args: Vec::new(),
            },
        };
        let declaration = FunctionDecl {
            name: "Tick".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(vec![Stmt {
                line: 15,
                kind: StmtKind::ExprStmt(call.clone()),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: true,
        };
        let mut tables = Tables::default();
        let class_body = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &declaration,
            Some("Actor"),
            Wrap {
                kind: WrapKind::Class,
                target: Some(class_target),
            },
        )
        .unwrap();
        let class_call = class_body
            .code
            .iter()
            .find(|instruction| instruction.op == Op::VirtualFunc)
            .unwrap();
        assert_eq!(class_call.b, 15);
        assert_eq!(tables.strings[class_call.c as usize], "@self");

        let global_target = FunctionInfo {
            name: "GlobalTick".to_owned(),
            owner: None,
            params: Vec::new(),
            return_type: Ty::void(),
            specifiers: FunctionSpecifiers::default(),
            is_opaque: false,
        };
        let global_decl = FunctionDecl {
            name: "GlobalTick".to_owned(),
            ..declaration
        };
        let mut tables = Tables::default();
        let global_body = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &global_decl,
            None,
            Wrap {
                kind: WrapKind::Global,
                target: Some(global_target),
            },
        )
        .unwrap();
        let global_call = global_body
            .code
            .iter()
            .find(|instruction| instruction.op == Op::FinalFunc)
            .unwrap();
        assert_eq!(global_call.b, 15);
        assert_eq!(global_call.c, FuncRef::CURRENT);
    }

    #[test]
    fn emits_array_push_back_with_array_type_import() {
        use crate::ast::Param;
        let array_type = TypeRef::with_args("array", vec![TypeRef::new("int")]);
        let call = Expr {
            line: 7,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 7,
                    kind: ExprKind::Member {
                        object: Box::new(Expr {
                            line: 7,
                            kind: ExprKind::Ident("items".to_owned()),
                        }),
                        name: "PushBack".to_owned(),
                    },
                }),
                args: vec![Some(Expr {
                    line: 7,
                    kind: ExprKind::IntLit(9),
                })],
            },
        };
        let declaration = FunctionDecl {
            name: "Add".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![Param {
                name: "items".to_owned(),
                type_ref: array_type,
                is_out: false,
                is_optional: false,
            }],
            return_type: None,
            body: Some(vec![Stmt {
                line: 7,
                kind: StmtKind::ExprStmt(call),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &declaration,
            None,
            Wrap::default(),
        )
        .unwrap();
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::ArrayPushBack));
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::ParamVar));
    }

    #[test]
    fn array_contains_uses_reference_fast_path_for_variable_arguments() {
        use crate::ast::Param;
        let array_type = TypeRef::with_args("array", vec![TypeRef::new("int")]);
        let call = Expr {
            line: 14,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 14,
                    kind: ExprKind::Member {
                        object: Box::new(Expr {
                            line: 14,
                            kind: ExprKind::Ident("items".to_owned()),
                        }),
                        name: "Contains".to_owned(),
                    },
                }),
                args: vec![Some(Expr {
                    line: 14,
                    kind: ExprKind::Ident("wanted".to_owned()),
                })],
            },
        };
        let declaration = FunctionDecl {
            name: "Contains".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![
                Param {
                    name: "items".to_owned(),
                    type_ref: array_type,
                    is_out: false,
                    is_optional: false,
                },
                Param {
                    name: "wanted".to_owned(),
                    type_ref: TypeRef::new("int"),
                    is_out: false,
                    is_optional: false,
                },
            ],
            return_type: Some(TypeRef::new("bool")),
            body: Some(vec![Stmt {
                line: 14,
                kind: StmtKind::ReturnStmt(Some(call)),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &declaration,
            None,
            Wrap::default(),
        )
        .unwrap();
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::ArrayContainsFast));
    }

    #[test]
    fn map_try_get_requires_a_writable_exactly_typed_output() {
        use crate::ast::Param;
        let map_type = TypeRef::with_args("map", vec![TypeRef::new("string"), TypeRef::new("int")]);
        let make_call = |output: Expr| Expr {
            line: 8,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 8,
                    kind: ExprKind::Member {
                        object: Box::new(Expr {
                            line: 8,
                            kind: ExprKind::Ident("lookup".to_owned()),
                        }),
                        name: "TryGet".to_owned(),
                    },
                }),
                args: vec![
                    Some(Expr {
                        line: 8,
                        kind: ExprKind::StrLit("key".to_owned()),
                    }),
                    Some(output),
                ],
            },
        };
        let make_decl = |output: Expr| FunctionDecl {
            name: "TryLookup".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![
                Param {
                    name: "lookup".to_owned(),
                    type_ref: map_type.clone(),
                    is_out: false,
                    is_optional: false,
                },
                Param {
                    name: "result".to_owned(),
                    type_ref: TypeRef::new("int"),
                    is_out: true,
                    is_optional: false,
                },
            ],
            return_type: None,
            body: Some(vec![Stmt {
                line: 8,
                kind: StmtKind::ExprStmt(make_call(output)),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let good = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &make_decl(Expr {
                line: 8,
                kind: ExprKind::Ident("result".to_owned()),
            }),
            None,
            Wrap::default(),
        )
        .unwrap();
        assert!(good
            .code
            .iter()
            .any(|instruction| instruction.op == Op::MapTryGet));

        let mut tables = Tables::default();
        let bad = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &make_decl(Expr {
                line: 8,
                kind: ExprKind::IntLit(0),
            }),
            None,
            Wrap::default(),
        )
        .unwrap_err();
        assert!(bad
            .iter()
            .any(|error| error.message.contains("assignable Int32")));
    }

    #[test]
    fn resolves_struct_constructor_calls_and_emits_field_arguments() {
        use crate::symbols::ClassInfo;
        let mut symbols = Symbols::default();
        let mut structure = ClassInfo::new("Point".to_owned(), "Point".to_owned(), None, true, 0);
        structure.field_order.push("x".to_owned());
        structure.fields.insert(
            "x",
            FieldInfo {
                name: "x".to_owned(),
                ty: Ty::int(),
                owner: "Point".to_owned(),
                is_bindable: false,
                is_import: false,
                is_const: false,
                visibility: Visibility::Public,
            },
        );
        symbols.classes.insert("Point", structure);
        let call = Expr {
            line: 9,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    line: 9,
                    kind: ExprKind::Ident("Point".to_owned()),
                }),
                args: vec![Some(Expr {
                    line: 9,
                    kind: ExprKind::IntLit(3),
                })],
            },
        };
        let declaration = FunctionDecl {
            name: "MakePoint".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: Some(TypeRef::new("Point")),
            body: Some(vec![Stmt {
                line: 9,
                kind: StmtKind::ReturnStmt(Some(call)),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let body =
            FunctionCompiler::compile(&symbols, &mut tables, &declaration, None, Wrap::default())
                .unwrap();
        let constructor = body
            .code
            .iter()
            .find(|instruction| instruction.op == Op::Constructor)
            .unwrap();
        assert_eq!(constructor.a, 1);
        assert!(body
            .code
            .iter()
            .any(|instruction| instruction.op == Op::IntConst && instruction.a == 3));
    }

    #[test]
    fn rejects_value_return_from_void_function() {
        let declaration = FunctionDecl {
            name: "Bad".to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(vec![Stmt {
                line: 8,
                kind: StmtKind::ReturnStmt(Some(Expr {
                    line: 8,
                    kind: ExprKind::IntLit(1),
                })),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let mut tables = Tables::default();
        let errors = FunctionCompiler::compile(
            &Symbols::default(),
            &mut tables,
            &declaration,
            None,
            Wrap::default(),
        )
        .unwrap_err();
        assert!(errors[0].message.contains("can't return a value"));
        assert_eq!(errors[0].line, 8);
    }
}
