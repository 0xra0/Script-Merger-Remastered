//! Prefix-bytecode expression recovery ported from `Recovery/Decompiler.cs`.
//!
//! This module keeps expression metadata alongside emitted source and rebuilds
//! structured statements/control flow from compiler jump patterns. Unsupported
//! jumps are retained as comments and reported through `is_body_complete()`.

use crate::bytecode::{decode, BytecodeError, Instruction, Op};
use crate::operators;
use crate::precedence;
use crate::recovery::enum_resolver::{EnumResolver, RecoveryEnumError};
use crate::rtti::Rtti;
use crate::script_blob::{FunctionKind, ScriptBlob, ScriptFunction, ScriptProperty};
use crate::script_type_names::{self, TypeNameError};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecompilerError(pub String);

impl fmt::Display for DecompilerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for DecompilerError {}
impl From<BytecodeError> for DecompilerError {
    fn from(value: BytecodeError) -> Self {
        Self(value.to_string())
    }
}
impl From<RecoveryEnumError> for DecompilerError {
    fn from(value: RecoveryEnumError) -> Self {
        Self(value.to_string())
    }
}
impl From<TypeNameError> for DecompilerError {
    fn from(value: TypeNameError) -> Self {
        Self(value.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredExpression {
    pub text: String,
    pub precedence: i32,
    pub type_name: Option<String>,
    pub enum_type: Option<String>,
    pub literal: Option<i64>,
    pub storage_bits: i32,
    pub implicit_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Expr {
    text: String,
    prec: i32,
    enum_type: Option<String>,
    type_name: Option<String>,
    inner: Option<Box<Expr>>,
    literal: Option<i64>,
    storage_bits: i32,
    implicit: Option<String>,
}

impl Expr {
    fn new(text: impl Into<String>, prec: i32) -> Self {
        Self {
            text: text.into(),
            prec,
            enum_type: None,
            type_name: None,
            inner: None,
            literal: None,
            storage_bits: 0,
            implicit: None,
        }
    }
    fn empty() -> Self {
        Self::new("", precedence::primary())
    }
    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    fn into_public(self) -> RecoveredExpression {
        RecoveredExpression {
            text: self.text,
            precedence: self.prec,
            type_name: self.type_name,
            enum_type: self.enum_type,
            literal: self.literal,
            storage_bits: self.storage_bits,
            implicit_type: self.implicit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatementKind {
    Line,
    Nop,
    Expr,
    Return,
    If,
    Jump,
    Switch,
    Case,
    Default,
}

#[derive(Debug, Clone)]
struct Statement {
    kind: StatementKind,
    rt: i32,
    line: i32,
    expression: Option<Expr>,
    target: i32,
    target2: i32,
    switch_type: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct EmitContext {
    break_target: Option<i32>,
    continue_targets: HashSet<i32>,
}

/// Stateful expression and statement decoder for one blob. Reuse the instance
/// for successive functions so the original prefix-stream and recovery state
/// semantics remain explicit.
pub struct Decompiler<'a> {
    blob: &'a ScriptBlob,
    enums: &'a EnumResolver,
    function: Option<&'a ScriptFunction>,
    code: Vec<Instruction>,
    position: usize,
    next_is_member: bool,
    expression_depth: usize,
    statements: Vec<Statement>,
    index: HashMap<i32, usize>,
    back_jumps: HashMap<i32, Vec<usize>>,
    body_complete: bool,
}

impl<'a> Decompiler<'a> {
    pub fn new(blob: &'a ScriptBlob, enums: &'a EnumResolver) -> Self {
        Self {
            blob,
            enums,
            function: None,
            code: Vec::new(),
            position: 0,
            next_is_member: false,
            expression_depth: 0,
            statements: Vec::new(),
            index: HashMap::new(),
            back_jumps: HashMap::new(),
            body_complete: true,
        }
    }

    /// Decode the first expression in a function's bytecode. The returned
    /// `consumed_instructions` allows callers to continue through the stream.
    pub fn decompile_expression(
        &mut self,
        function: &'a ScriptFunction,
    ) -> Result<(RecoveredExpression, usize), DecompilerError> {
        self.function = Some(function);
        self.code = decode(&function.code)?;
        if function.runtime_size < 0
            || self
                .code
                .last()
                .is_some_and(|instruction| instruction.rt_end > function.runtime_size)
        {
            return Err(DecompilerError(
                "Bytecode exceeds its declared runtime size.".into(),
            ));
        }
        self.position = 0;
        self.next_is_member = false;
        self.expression_depth = 0;
        let expression = self.parse_expr()?.into_public();
        Ok((expression, self.position))
    }

    /// Decode an expression from a supplied bytecode fragment, useful for
    /// golden tests and expression-level consumers.
    pub fn decompile_expression_bytes(
        &mut self,
        function: &'a ScriptFunction,
        code: &[u8],
    ) -> Result<(RecoveredExpression, usize), DecompilerError> {
        self.function = Some(function);
        self.code = decode(code)?;
        self.position = 0;
        self.next_is_member = false;
        self.expression_depth = 0;
        let expression = self.parse_expr()?.into_public();
        Ok((expression, self.position))
    }

    /// Reconstruct a function body using the original compiler's jump patterns.
    /// `is_body_complete()` must be checked before adopting recovered source: an
    /// unrecognized jump is represented by a comment and marks the body unsafe.
    pub fn decompile_body(
        &mut self,
        function: &'a ScriptFunction,
        depth: usize,
    ) -> Result<Vec<String>, DecompilerError> {
        self.function = Some(function);
        self.code = decode(&function.code)?;
        if function.runtime_size < 0
            || self
                .code
                .last()
                .is_some_and(|instruction| instruction.rt_end > function.runtime_size)
        {
            return Err(DecompilerError(
                "Bytecode exceeds its declared runtime size.".into(),
            ));
        }
        self.expression_depth = 0;
        self.next_is_member = false;
        self.position = 0;
        self.body_complete = true;
        let statements = self.build_statements()?;
        self.statements = statements;

        self.index.clear();
        for index in (0..self.statements.len()).rev() {
            self.index.insert(self.statements[index].rt, index);
        }
        self.index
            .insert(function.runtime_size, self.statements.len());

        self.back_jumps.clear();
        for index in 0..self.statements.len() {
            let statement = &self.statements[index];
            if statement.kind == StatementKind::Jump && statement.target <= statement.rt {
                self.back_jumps
                    .entry(statement.target)
                    .or_default()
                    .push(index);
            }
        }

        let mut lines = Vec::new();
        let statement_count = self.statements.len();
        self.emit(
            &mut lines,
            0,
            statement_count,
            depth,
            EmitContext::default(),
        )?;
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        Ok(lines)
    }

    /// Whether the last `decompile_body` call reconstructed every jump as
    /// structured control flow. False means the body must not be merge-adopted.
    pub fn is_body_complete(&self) -> bool {
        self.body_complete
    }

    fn build_statements(&mut self) -> Result<Vec<Statement>, DecompilerError> {
        let mut statements = Vec::new();
        let mut line = 0_i32;
        while self.position < self.code.len() {
            let instruction = self.code[self.position].clone();
            let mut statement = Statement {
                kind: StatementKind::Nop,
                rt: instruction.rt,
                line,
                expression: None,
                target: 0,
                target2: 0,
                switch_type: None,
            };
            match instruction.op {
                Op::Line => {
                    line = Self::arg(&instruction, 0)?;
                    statement.kind = StatementKind::Line;
                    statement.line = line;
                    self.position += 1;
                }
                Op::Nop | Op::Target | Op::SaveValue | Op::SavePointEnd => {
                    statement.kind = StatementKind::Nop;
                    self.position += 1;
                }
                Op::SavePoint => {
                    // Latent save-point data has no source statement.
                    self.position += 1;
                    statement.kind = StatementKind::Nop;
                    while self.position < self.code.len()
                        && self.code[self.position].op != Op::SavePointEnd
                    {
                        if self.code[self.position].op == Op::SaveValue {
                            self.position += 1;
                            let _ = self.parse_expr()?;
                        } else {
                            self.position += 1;
                        }
                    }
                    if self.position < self.code.len() {
                        self.position += 1;
                    }
                }
                Op::JumpIfFalse => {
                    self.position += 1;
                    statement.kind = StatementKind::If;
                    statement.target = instruction.jump_target();
                    statement.expression = Some(self.parse_expr()?);
                }
                Op::Jump => {
                    self.position += 1;
                    statement.kind = StatementKind::Jump;
                    statement.target = instruction.jump_target();
                }
                Op::Return => {
                    self.position += 1;
                    statement.kind = StatementKind::Return;
                    let return_type = self
                        .function()?
                        .returns
                        .first()
                        .map(|value| value.type_name.as_str());
                    let expression = self.parse_expr()?;
                    statement.expression = Some(self.as_enum(return_type, expression)?);
                }
                Op::Switch => {
                    self.position += 1;
                    statement.kind = StatementKind::Switch;
                    statement.target = instruction
                        .rt_end
                        .checked_add(Self::arg(&instruction, 1)?)
                        .ok_or_else(|| DecompilerError("Switch target offset overflow.".into()))?;
                    let expression = self.parse_expr()?;
                    statement.switch_type = expression.type_name.clone().or_else(|| {
                        usize::try_from(Self::arg(&instruction, 0).ok()?)
                            .ok()
                            .and_then(|index| self.blob.types.get(index))
                            .map(|value| value.0.clone())
                    });
                    statement.expression = Some(expression);
                }
                Op::SwitchLabel => {
                    self.position += 1;
                    statement.kind = StatementKind::Case;
                    statement.target = instruction
                        .rt
                        .checked_add(3)
                        .and_then(|value| value.checked_add(Self::arg(&instruction, 0).ok()?))
                        .ok_or_else(|| {
                            DecompilerError("Switch label target offset overflow.".into())
                        })?;
                    statement.target2 = instruction
                        .rt_end
                        .checked_add(Self::arg(&instruction, 1)?)
                        .ok_or_else(|| {
                            DecompilerError("Switch case body offset overflow.".into())
                        })?;
                    statement.expression = Some(self.parse_expr()?);
                }
                Op::SwitchDefault => {
                    self.position += 1;
                    statement.kind = StatementKind::Default;
                }
                _ => {
                    statement.kind = StatementKind::Expr;
                    statement.expression = Some(self.parse_expr()?);
                }
            }
            statements.push(statement);
        }

        // Follow the switch's linked label chain. Physical order also contains
        // nested switches, so do not assume that all labels are adjacent.
        let mut offsets = HashMap::new();
        for index in (0..statements.len()).rev() {
            offsets.insert(statements[index].rt, index);
        }
        fn resolve_switch_target(
            statements: &[Statement],
            offsets: &HashMap<i32, usize>,
            mut rt: i32,
        ) -> Option<usize> {
            let mut visited = HashSet::new();
            while let Some(&index) = offsets.get(&rt) {
                if !visited.insert(rt) {
                    return None;
                }
                let statement = &statements[index];
                if statement.kind == StatementKind::Jump {
                    rt = statement.target;
                } else if matches!(statement.kind, StatementKind::Line | StatementKind::Nop)
                    && index + 1 < statements.len()
                {
                    rt = statements[index + 1].rt;
                } else {
                    return Some(index);
                }
            }
            None
        }
        let selections: Vec<(usize, i32, Option<String>)> = statements
            .iter()
            .enumerate()
            .filter(|(_, statement)| statement.kind == StatementKind::Switch)
            .map(|(index, statement)| (index, statement.target, statement.switch_type.clone()))
            .collect();
        for (_, target, switch_type) in selections {
            let mut at = resolve_switch_target(&statements, &offsets, target);
            let mut visited = HashSet::new();
            while let Some(index) = at {
                if !visited.insert(index) || statements[index].kind != StatementKind::Case {
                    break;
                }
                let next_target = statements[index].target;
                if let Some(expression) = statements[index].expression.clone() {
                    let converted = self.as_enum(switch_type.as_deref(), expression)?;
                    statements[index].expression = Some(converted);
                }
                at = resolve_switch_target(&statements, &offsets, next_target);
            }
        }
        Ok(statements)
    }

    fn meaningful(&self, index: usize) -> bool {
        !matches!(
            self.statements[index].kind,
            StatementKind::Line | StatementKind::Nop
        )
    }

    fn prev(&self, index: usize, lower: usize) -> Option<usize> {
        let mut current = index.checked_sub(1)?;
        loop {
            if current < lower {
                return None;
            }
            if self.meaningful(current) {
                return Some(current);
            }
            if current == 0 {
                return None;
            }
            current -= 1;
        }
    }

    fn next(&self, mut index: usize, upper: usize) -> usize {
        while index < upper && !self.meaningful(index) {
            index += 1;
        }
        index
    }

    fn index_at(&self, runtime_offset: i32) -> Option<usize> {
        self.index.get(&runtime_offset).copied()
    }

    fn group_start(&self, mut index: usize) -> i32 {
        while index > 0 && self.statements[index - 1].kind == StatementKind::Line {
            index -= 1;
        }
        self.statements[index].rt
    }

    /// A loop ends with a jump back to its leading condition.
    fn is_loop(&self, index: usize, end: usize) -> Option<(usize, usize)> {
        let exit = self.index_at(self.statements[index].target)?;
        if exit > end {
            return None;
        }
        let back = self.prev(exit, index + 1)?;
        if back <= index || self.statements[back].kind != StatementKind::Jump {
            return None;
        }
        let target = self.statements[back].target;
        if target != self.statements[index].rt && target != self.group_start(index) {
            return None;
        }
        Some((exit, back))
    }

    /// Do-while layout: body, false exit, jump back to body.
    fn is_do_while(&self, index: usize, end: usize) -> Option<(usize, usize)> {
        let jumps = self.back_jumps.get(&self.statements[index].rt)?;
        let first = self.next(index, end);
        if first < end
            && self.statements[first].kind == StatementKind::If
            && self.is_loop(first, end).is_some()
        {
            return None;
        }
        for &back in jumps {
            if back <= index || back >= end {
                continue;
            }
            let Some(condition) = self.prev(back, index + 1) else {
                continue;
            };
            if condition > first
                && self.statements[condition].kind == StatementKind::If
                && self.index_at(self.statements[condition].target) == Some(back + 1)
            {
                return Some((condition, back));
            }
        }
        None
    }

    fn emit(
        &mut self,
        lines: &mut Vec<String>,
        start: usize,
        end: usize,
        depth: usize,
        context: EmitContext,
    ) -> Result<usize, DecompilerError> {
        if depth > 256 {
            return Err(DecompilerError(
                "Bytecode nesting exceeds the recovery limit.".into(),
            ));
        }
        let pad = "\t".repeat(depth);
        let mut count = 0_usize;
        let mut last_line = -1_i32;
        let mut index = start;
        while index < end {
            let statement = self.statements[index].clone();
            if let Some((condition, back)) = self.is_do_while(index, end) {
                lines.push(format!("{pad}do"));
                lines.push(format!("{pad}{{"));
                let mut loop_context = EmitContext {
                    break_target: Some(self.statements[condition].target),
                    continue_targets: HashSet::new(),
                };
                loop_context
                    .continue_targets
                    .insert(self.statements[condition].rt);
                loop_context
                    .continue_targets
                    .insert(self.group_start(condition));
                self.emit(lines, index, condition, depth + 1, loop_context)?;
                let condition_text = self.statements[condition]
                    .expression
                    .as_ref()
                    .map(|value| value.text.as_str())
                    .unwrap_or("");
                lines.push(format!("{pad}}} while ({condition_text});"));
                count += 1;
                index = back + 1;
                continue;
            }
            if self.meaningful(index)
                && last_line > 0
                && statement.line > last_line + 1
                && count > 0
            {
                lines.push(String::new());
            }
            if self.meaningful(index) && statement.line > 0 {
                last_line = statement.line;
            }

            match statement.kind {
                StatementKind::Line | StatementKind::Nop => {
                    index += 1;
                    continue;
                }
                StatementKind::Expr => {
                    // A for-loop initializer, condition and step share a source line.
                    let next = self.next(index + 1, end);
                    if next < end
                        && self.statements[next].kind == StatementKind::If
                        && self.statements[next].line == statement.line
                    {
                        if let Some((exit, back)) = self.is_loop(next, end) {
                            if let Some(step) = self.prev(back, next + 1) {
                                if step > next
                                    && self.statements[step].kind == StatementKind::Expr
                                    && self.statements[step].line == statement.line
                                {
                                    let init_text = statement
                                        .expression
                                        .as_ref()
                                        .map(|value| value.text.as_str())
                                        .unwrap_or("");
                                    let condition_text = self.statements[next]
                                        .expression
                                        .as_ref()
                                        .map(|value| value.text.as_str())
                                        .unwrap_or("");
                                    let step_text = self.statements[step]
                                        .expression
                                        .as_ref()
                                        .map(|value| value.text.as_str())
                                        .unwrap_or("");
                                    lines.push(format!(
                                        "{pad}for ({init_text}; {condition_text}; {step_text})"
                                    ));
                                    lines.push(format!("{pad}{{"));
                                    let mut loop_context = EmitContext {
                                        break_target: Some(self.statements[next].target),
                                        continue_targets: HashSet::new(),
                                    };
                                    for target_index in [step, back] {
                                        loop_context
                                            .continue_targets
                                            .insert(self.statements[target_index].rt);
                                        loop_context
                                            .continue_targets
                                            .insert(self.group_start(target_index));
                                    }
                                    self.emit(lines, next + 1, step, depth + 1, loop_context)?;
                                    lines.push(format!("{pad}}}"));
                                    count += 1;
                                    index = exit;
                                    continue;
                                }
                            }
                        }
                    }
                    lines.push(format!(
                        "{pad}{};",
                        statement
                            .expression
                            .as_ref()
                            .map(|value| value.text.as_str())
                            .unwrap_or("")
                    ));
                    count += 1;
                    index += 1;
                    continue;
                }
                StatementKind::Return => {
                    let expression = statement.expression.as_ref();
                    if expression.is_none_or(Expr::is_empty) {
                        lines.push(format!("{pad}return;"));
                    } else {
                        lines.push(format!("{pad}return {};", expression.unwrap().text));
                    }
                    count += 1;
                    index += 1;
                    continue;
                }
                StatementKind::Jump => {
                    // Redundant branch-join jumps can fall through.
                    if let Some(fallthrough) = self.index_at(statement.target) {
                        if fallthrough > index
                            && fallthrough <= end
                            && !(index + 1..fallthrough).any(|candidate| self.meaningful(candidate))
                        {
                            index += 1;
                            continue;
                        }
                    }
                    if context.break_target == Some(statement.target) {
                        lines.push(format!("{pad}break;"));
                    } else if context.continue_targets.contains(&statement.target) {
                        lines.push(format!("{pad}continue;"));
                    } else {
                        self.body_complete = false;
                        lines.push(format!(
                            "{pad}// (jump to offset {} could not be structured)",
                            statement.target
                        ));
                    }
                    count += 1;
                    index += 1;
                    continue;
                }
                StatementKind::If => {
                    let condition_text = statement
                        .expression
                        .as_ref()
                        .map(|value| value.text.as_str())
                        .unwrap_or("");
                    if let Some((exit, back)) = self.is_loop(index, end) {
                        lines.push(format!("{pad}while ({condition_text})"));
                        lines.push(format!("{pad}{{"));
                        let mut loop_context = EmitContext {
                            break_target: Some(statement.target),
                            continue_targets: HashSet::new(),
                        };
                        for target_index in [index, back] {
                            loop_context
                                .continue_targets
                                .insert(self.statements[target_index].rt);
                            loop_context
                                .continue_targets
                                .insert(self.group_start(target_index));
                        }
                        self.emit(lines, index + 1, back, depth + 1, loop_context)?;
                        lines.push(format!("{pad}}}"));
                        count += 1;
                        index = exit;
                        continue;
                    }

                    let Some(else_or_end) = self
                        .index_at(statement.target)
                        .filter(|value| *value <= end)
                    else {
                        self.body_complete = false;
                        lines.push(format!("{pad}if ({condition_text})  // (target offset {} could not be structured)", statement.target));
                        count += 1;
                        index += 1;
                        continue;
                    };
                    let possible_else_jump = self.prev(else_or_end, index + 1);
                    let else_end = possible_else_jump.and_then(|jump| {
                        let candidate = &self.statements[jump];
                        (jump > index
                            && candidate.kind == StatementKind::Jump
                            && candidate.target > statement.target
                            && context.break_target != Some(candidate.target)
                            && !context.continue_targets.contains(&candidate.target))
                        .then(|| self.index_at(candidate.target))
                        .flatten()
                        .filter(|value| *value >= else_or_end && *value <= end)
                        .map(|value| (jump, value))
                    });
                    if let Some((else_jump, end_else)) = else_end {
                        lines.push(format!("{pad}if ({condition_text})"));
                        lines.push(format!("{pad}{{"));
                        self.emit(lines, index + 1, else_jump, depth + 1, context.clone())?;
                        lines.push(format!("{pad}}}"));

                        let mut else_lines = Vec::new();
                        let inner = self.emit(
                            &mut else_lines,
                            else_or_end,
                            end_else,
                            depth + 1,
                            context.clone(),
                        )?;
                        let inner_pad = format!("{pad}\t");
                        if inner == 1
                            && else_lines
                                .first()
                                .is_some_and(|line| line.starts_with(&format!("{inner_pad}if (")))
                        {
                            let first = else_lines.remove(0);
                            lines.push(format!("{pad}else {}", &first[inner_pad.len()..]));
                            for line in else_lines {
                                lines.push(if let Some(stripped) = line.strip_prefix('\t') {
                                    stripped.to_owned()
                                } else {
                                    line
                                });
                            }
                        } else {
                            lines.push(format!("{pad}else"));
                            lines.push(format!("{pad}{{"));
                            lines.extend(else_lines);
                            lines.push(format!("{pad}}}"));
                        }
                        count += 1;
                        index = end_else;
                        continue;
                    }

                    lines.push(format!("{pad}if ({condition_text})"));
                    lines.push(format!("{pad}{{"));
                    self.emit(lines, index + 1, else_or_end, depth + 1, context.clone())?;
                    lines.push(format!("{pad}}}"));
                    count += 1;
                    index = else_or_end;
                    continue;
                }
                StatementKind::Switch => {
                    let mut labels = Vec::new();
                    let mut label_index = self.index_at(statement.target);
                    let mut switch_end: Option<usize> = None;
                    while let Some(current) = label_index {
                        if current >= end
                            || !matches!(
                                self.statements[current].kind,
                                StatementKind::Case | StatementKind::Default
                            )
                            || labels.contains(&current)
                        {
                            break;
                        }
                        labels.push(current);
                        if self.statements[current].kind == StatementKind::Default {
                            break;
                        }
                        let next = self.index_at(self.statements[current].target);
                        if next.is_none_or(|value| {
                            value >= end
                                || !matches!(
                                    self.statements[value].kind,
                                    StatementKind::Case | StatementKind::Default
                                )
                        }) {
                            switch_end = next;
                            break;
                        }
                        label_index = next;
                    }
                    if labels.is_empty() {
                        self.body_complete = false;
                        lines.push(format!(
                            "{pad}switch ({})  // (cases could not be read)",
                            statement
                                .expression
                                .as_ref()
                                .map(|value| value.text.as_str())
                                .unwrap_or("")
                        ));
                        count += 1;
                        index += 1;
                        continue;
                    }
                    labels.sort_unstable();
                    if switch_end.is_none() {
                        // Default terminates where case-break jumps converge.
                        let default_at = *labels.last().unwrap();
                        let default_rt = self.statements[default_at].rt;
                        let mut found = None;
                        for candidate in labels[0]..default_at {
                            if self.statements[candidate].kind == StatementKind::Jump
                                && self.statements[candidate].target > default_rt
                            {
                                if let Some(resolved) =
                                    self.index_at(self.statements[candidate].target)
                                {
                                    found = Some(resolved);
                                    break;
                                }
                            }
                        }
                        // Default can be the only breaking branch when all cases return.
                        let default_body = self.next(default_at + 1, end);
                        if found.is_none()
                            && default_body < end
                            && self.statements[default_body].kind == StatementKind::Jump
                            && self.statements[default_body].target > default_rt
                        {
                            found = self.index_at(self.statements[default_body].target);
                        }
                        // Without breaks, default extends to the enclosing block end.
                        switch_end = Some(
                            found
                                .filter(|value| *value > default_at && *value <= end)
                                .unwrap_or(end),
                        );
                    }
                    let switch_end = switch_end.unwrap_or(end);
                    let runtime_size = self.function()?.runtime_size;
                    let break_rt = if switch_end < self.statements.len() {
                        self.statements[switch_end].rt
                    } else {
                        runtime_size
                    };
                    let mut inner_context = context.clone();
                    inner_context.break_target = Some(break_rt);
                    lines.push(format!(
                        "{pad}switch ({})",
                        statement
                            .expression
                            .as_ref()
                            .map(|value| value.text.as_str())
                            .unwrap_or("")
                    ));
                    lines.push(format!("{pad}{{"));
                    let mut label_position = 0;
                    while label_position < labels.len() {
                        let mut run = label_position;
                        while run + 1 < labels.len()
                            && self.next(labels[run] + 1, labels[run + 1]) == labels[run + 1]
                        {
                            run += 1;
                        }
                        for label in labels
                            .iter()
                            .skip(label_position)
                            .take(run - label_position + 1)
                        {
                            let current = &self.statements[*label];
                            if current.kind == StatementKind::Default {
                                lines.push(format!("{pad}\tdefault:"));
                            } else {
                                lines.push(format!(
                                    "{pad}\tcase {}:",
                                    current
                                        .expression
                                        .as_ref()
                                        .map(|value| value.text.as_str())
                                        .unwrap_or("")
                                ));
                            }
                        }
                        let body_end = labels.get(run + 1).copied().unwrap_or(switch_end);
                        let before_body = lines.len();
                        self.emit(
                            lines,
                            labels[run] + 1,
                            body_end,
                            depth + 2,
                            inner_context.clone(),
                        )?;
                        if run + 1 == labels.len() && lines.len() == before_body {
                            lines.push(format!("{pad}\t\tbreak;"));
                        }
                        label_position = run + 1;
                    }
                    lines.push(format!("{pad}}}"));
                    count += 1;
                    index = switch_end.max(index + 1);
                    continue;
                }
                StatementKind::Case | StatementKind::Default => {
                    self.body_complete = false;
                    lines.push(format!("{pad}// (unexpected {:?})", statement.kind));
                    index += 1;
                    continue;
                }
            }
        }
        Ok(count)
    }

    fn function(&self) -> Result<&'a ScriptFunction, DecompilerError> {
        self.function
            .ok_or_else(|| DecompilerError("No function is active for bytecode recovery.".into()))
    }

    fn arg(instruction: &Instruction, index: usize) -> Result<i32, DecompilerError> {
        instruction.args.get(index).copied().ok_or_else(|| {
            DecompilerError(format!("Missing operand {index} for {:?}.", instruction.op))
        })
    }

    fn name(&self, index: i32) -> Result<&str, DecompilerError> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.blob.names.get(index))
            .map(String::as_str)
            .ok_or_else(|| DecompilerError("Missing bytecode name reference.".into()))
    }

    fn type_name(&self, index: i32) -> Result<String, DecompilerError> {
        let raw = usize::try_from(index)
            .ok()
            .and_then(|index| self.blob.types.get(index))
            .map(|value| value.0.as_str())
            .ok_or_else(|| DecompilerError("Missing bytecode type reference.".into()))?;
        Ok(script_type_names::format_type(raw)?)
    }

    fn parse_expr(&mut self) -> Result<Expr, DecompilerError> {
        self.expression_depth += 1;
        if self.expression_depth > 256 {
            self.expression_depth -= 1;
            return Err(DecompilerError(
                "Bytecode expression nesting exceeds the recovery limit.".into(),
            ));
        }
        let result = self.parse_expression_core();
        self.expression_depth -= 1;
        result
    }

    fn parse_expression_core(&mut self) -> Result<Expr, DecompilerError> {
        while self.position < self.code.len()
            && matches!(self.code[self.position].op, Op::Line | Op::Target)
        {
            self.position += 1;
        }
        if self.position >= self.code.len() {
            return Err(DecompilerError(
                "The code ended in the middle of an expression.".into(),
            ));
        }
        let member = self.next_is_member;
        self.next_is_member = false;
        let instruction = self.code[self.position].clone();
        self.position += 1;
        let a0 = || Self::arg(&instruction, 0);
        let a1 = || Self::arg(&instruction, 1);
        let result = match instruction.op {
            Op::Nop => Expr::empty(),
            Op::Null => Expr::new("NULL", precedence::primary()),
            Op::IntOne => int_expr(1),
            Op::IntZero => int_expr(0),
            Op::IntConst | Op::ShortConst => int_expr(i64::from(a0()?)),
            Op::ByteConst => {
                let mut value = int_expr(i64::from(a0()?));
                value.storage_bits = 8;
                value
            }
            Op::FloatConst => Expr::new(
                format_float(instruction.float)?,
                if instruction.float < 0.0 {
                    precedence::unary()
                } else {
                    precedence::primary()
                },
            ),
            Op::StringConst => Expr::new(
                quote(instruction.text.as_deref().unwrap_or(""), '"'),
                precedence::primary(),
            ),
            Op::NameConst => Expr::new(quote(self.name(a0()?)?, '\''), precedence::primary()),
            Op::BoolTrue => Expr::new("true", precedence::primary()),
            Op::BoolFalse => Expr::new("false", precedence::primary()),
            Op::LocalVar => self.variable(a0()?, &self.function()?.locals.clone())?,
            Op::ParamVar => self.variable(a0()?, &self.function()?.params.clone())?,
            Op::ObjectVar | Op::BindableVar | Op::DefaultVar => {
                let name = self.name(a0()?)?.to_owned();
                let ty = self.member_type(a1()?, &name);
                let mut value = Expr::new(name, precedence::primary());
                value.type_name = ty;
                value
            }
            Op::This => Expr::new("this", precedence::primary()),
            Op::TheGame => Expr::new("theGame", precedence::primary()),
            Op::ThePlayer => Expr::new("thePlayer", precedence::primary()),
            Op::TheCamera => Expr::new("theCamera", precedence::primary()),
            Op::TheSound => Expr::new("theSound", precedence::primary()),
            Op::TheDebug => Expr::new("theDebug", precedence::primary()),
            Op::TheTimer => Expr::new("theTimer", precedence::primary()),
            Op::TheInput => Expr::new("theInput", precedence::primary()),
            Op::TheTelemetry => Expr::new("theTelemetry", precedence::primary()),
            Op::TheHud => Expr::new("theHud", precedence::primary()),
            Op::Parent => {
                let object = self.parse_expr()?;
                Expr::new(
                    if object.text == "this" {
                        "parent".into()
                    } else {
                        format!("{}.parent", wrap(&object, precedence::primary()))
                    },
                    precedence::primary(),
                )
            }
            Op::Assign => {
                let left = self.parse_expr()?;
                let raw_right = self.parse_expr()?;
                let right = self.as_enum(left.type_name.as_deref(), raw_right)?;
                Expr::new(
                    format!("{} = {}", left.text, right.text),
                    precedence::assign(),
                )
            }
            Op::Context => {
                let object = self.parse_expr()?;
                self.next_is_member = true;
                let member_expr = self.parse_expr()?;
                if member_expr.text.starts_with("virtual_parent.") {
                    if object.text == "parent" {
                        member_expr
                    } else {
                        return Err(DecompilerError("Parent dispatch through a separate receiver cannot be preserved in source.".into()));
                    }
                } else if member_expr.text.starts_with("super.") {
                    if object.text == "this" {
                        member_expr
                    } else {
                        return Err(DecompilerError("Parent dispatch through a separate receiver cannot be preserved in source.".into()));
                    }
                } else {
                    let mut value = Expr::new(
                        format!(
                            "{}.{}",
                            wrap(&object, precedence::primary()),
                            member_expr.text
                        ),
                        precedence::primary(),
                    );
                    value.type_name = member_expr.type_name;
                    value
                }
            }
            Op::StructMember => {
                let object = self.parse_expr()?;
                let name = self.name(a0()?)?.to_owned();
                let mut value = Expr::new(
                    format!("{}.{}", wrap(&object, precedence::primary()), name),
                    precedence::primary(),
                );
                value.type_name = self.member_type(a1()?, &name);
                value
            }
            Op::FinalFunc => {
                let function_index = Self::arg(&instruction, 2)?;
                let args = self.parse_args()?;
                if function_index == -1 {
                    let function = self.function()?;
                    let name = if function.kind == FunctionKind::Wrap && !member {
                        "wrappedMethod"
                    } else {
                        function.name.as_str()
                    };
                    call(name, &args)
                } else if function_index <= 0 {
                    operator(function_index, &args)?
                } else {
                    let (name, owner) = self
                        .blob
                        .function_refs
                        .get(usize::try_from(function_index - 1).unwrap_or(usize::MAX))
                        .ok_or_else(|| {
                            DecompilerError(
                                "A compiled call has an invalid function reference.".into(),
                            )
                        })?;
                    let function = self.function()?;
                    let current_owner = self.current_owner(function);
                    let prefix = if !member
                        && *owner >= 0
                        && !current_owner.is_empty()
                        && self.type_name(*owner)? != current_owner
                    {
                        "super."
                    } else {
                        ""
                    };
                    call(&format!("{prefix}{name}"), &args)
                }
            }
            Op::VirtualFunc => {
                let name = self.name(Self::arg(&instruction, 2)?)?.to_owned();
                let args = self.parse_args()?;
                let function = self.function()?;
                let actual = if name == "@self" {
                    if function.kind == FunctionKind::Wrap && !member {
                        "wrappedMethod"
                    } else {
                        function.name.as_str()
                    }
                } else {
                    name.as_str()
                };
                call(actual, &args)
            }
            Op::EntryFunc => {
                let name = self.name(a1()?)?.to_owned();
                let args = self.parse_args()?;
                let function = self.function()?;
                let actual = if name == "@self" {
                    if function.kind == FunctionKind::Wrap && !member {
                        "wrappedMethod"
                    } else {
                        function.name.as_str()
                    }
                } else {
                    name.as_str()
                };
                call(actual, &args)
            }
            Op::VirtualParentFunc => {
                let name = self.name(Self::arg(&instruction, 2)?)?.to_owned();
                let args = self.parse_args()?;
                let actual = if name == "@self" {
                    self.function()?.name.as_str()
                } else {
                    name.as_str()
                };
                call(&format!("virtual_parent.{actual}"), &args)
            }
            Op::Conditional => {
                let condition = self.parse_expr()?;
                let when_true = self.parse_expr()?;
                let when_false = self.parse_expr()?;
                Expr::new(
                    format!(
                        "({} ? {} : {})",
                        condition.text, when_true.text, when_false.text
                    ),
                    precedence::primary(),
                )
            }
            Op::TestEqual | Op::TestNotEqual => {
                let mut left = explicit(self.parse_expr()?, false);
                let right = explicit(self.parse_expr()?, false);
                let type_index = a0()?;
                let expected = self.type_name(type_index)?;
                let kind = usize::try_from(type_index)
                    .ok()
                    .and_then(|index| self.blob.types.get(index))
                    .map(|value| value.1);
                if kind == Some(7)
                    && left
                        .type_name
                        .as_deref()
                        .is_some_and(|actual| actual != expected.as_str())
                    && self.is_known_base(left.type_name.as_deref().unwrap_or(""), &expected)
                {
                    left = Expr::new(
                        format!("({expected}){}", wrap(&left, precedence::unary()),),
                        precedence::unary(),
                    );
                    left.type_name = Some(expected);
                }
                binary(
                    left,
                    if instruction.op == Op::TestEqual {
                        "=="
                    } else {
                        "!="
                    },
                    precedence::equality(),
                    right,
                )
            }
            Op::New => {
                let owner = self.parse_expr()?;
                let ty = self.type_name(a0()?)?;
                Expr::new(
                    if owner.is_empty() {
                        format!("new {ty}")
                    } else {
                        format!("new {ty} in {}", wrap(&owner, precedence::unary()))
                    },
                    precedence::unary(),
                )
            }
            Op::Delete => Expr::new(
                format!("delete {}", wrap(&self.parse_expr()?, precedence::unary())),
                precedence::unary(),
            ),
            Op::Constructor => {
                let count = usize::try_from(a0()?).map_err(|_| {
                    DecompilerError("Invalid struct constructor argument count.".into())
                })?;
                let ty = self.type_name(a1()?)?;
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    values.push(self.parse_expr()?.text);
                }
                Expr::new(
                    format!("{ty}({})", values.join(", ")),
                    precedence::primary(),
                )
            }
            Op::ArrayClear
            | Op::ArraySize
            | Op::ArrayResize
            | Op::ArrayFindFirst
            | Op::ArrayFindFirstFast
            | Op::ArrayFindLast
            | Op::ArrayFindLastFast
            | Op::ArrayContains
            | Op::ArrayContainsFast
            | Op::ArrayPushBack
            | Op::ArrayPopBack
            | Op::ArrayInsert
            | Op::ArrayRemove
            | Op::ArrayRemoveFast
            | Op::ArrayGrow
            | Op::ArrayErase
            | Op::ArrayEraseFast
            | Op::ArrayLast
            | Op::ArrayElement => {
                let array_type = self.type_name(a0()?)?;
                self.array_operation(instruction.op, &array_type)?
            }
            Op::StaticArraySize
            | Op::StaticArrayFindFirst
            | Op::StaticArrayFindFirstFast
            | Op::StaticArrayFindLast
            | Op::StaticArrayFindLastFast
            | Op::StaticArrayContains
            | Op::StaticArrayContainsFast
            | Op::StaticArrayLast
            | Op::StaticArrayElement => self.static_array_operation(instruction.op)?,
            Op::MapClear
            | Op::MapSize
            | Op::MapContains
            | Op::MapErase
            | Op::MapElement
            | Op::MapTryGet
            | Op::MapKey => self.map_operation(instruction.op)?,
            Op::IntToEnum => {
                let mut value = self.parse_expr()?;
                let ty = self.type_name(a0()?)?;
                if let Some(literal) = value.literal {
                    if let Some(constant) = self.enums.find(&ty, literal)? {
                        Expr::new(constant, precedence::primary())
                    } else {
                        value.enum_type = Some(ty);
                        value
                    }
                } else {
                    value.enum_type = Some(ty);
                    value
                }
            }
            Op::EnumToInt => {
                let mut value = self.parse_expr()?;
                let ty = self.type_name(a0()?)?;
                if let Some(encoded) = value.literal {
                    value = int_expr(self.enums.decode_constant(&ty, encoded, value.storage_bits));
                }
                let text = if let Some(literal) = value.literal {
                    if let Some(constant) = self.enums.find(&ty, literal)? {
                        constant.to_owned()
                    } else {
                        format!("({ty}){literal}")
                    }
                } else {
                    format!("(int){}", wrap(&value, precedence::unary()))
                };
                let mut result = Expr::new(text, precedence::unary());
                result.enum_type = Some(ty);
                result.inner = Some(Box::new(value));
                result
            }
            Op::DynamicCast => {
                let ty = self.type_name(a0()?)?;
                let operand = self.parse_expr()?;
                let mut result = Expr::new(
                    format!("({ty}){}", wrap(&operand, precedence::unary())),
                    precedence::unary(),
                );
                result.type_name = Some(ty);
                result
            }
            Op::FloatToInt | Op::StringToInt | Op::BoolToInt => Expr::new(
                format!(
                    "(int){}",
                    wrap(&explicit(self.parse_expr()?, false), precedence::unary())
                ),
                precedence::unary(),
            ),
            Op::StringToFloat | Op::BoolToFloat => Expr::new(
                format!(
                    "(float){}",
                    wrap(&explicit(self.parse_expr()?, false), precedence::unary())
                ),
                precedence::unary(),
            ),
            Op::IntToByte | Op::FloatToByte | Op::StringToByte | Op::BoolToByte => Expr::new(
                format!(
                    "(byte){}",
                    wrap(&explicit(self.parse_expr()?, false), precedence::unary())
                ),
                precedence::unary(),
            ),
            Op::ByteToBool
            | Op::ByteToInt
            | Op::ByteToFloat
            | Op::ByteToString
            | Op::BoolToString
            | Op::IntToBool
            | Op::IntToFloat
            | Op::IntToString
            | Op::FloatToBool
            | Op::FloatToString
            | Op::NameToBool
            | Op::NameToString
            | Op::StringToBool
            | Op::ObjectToBool
            | Op::ObjectToString => {
                let value = explicit(self.parse_expr()?, false);
                if matches!(
                    instruction.op,
                    Op::IntToBool | Op::IntToFloat | Op::IntToString
                ) && value.enum_type.is_some()
                    && value
                        .inner
                        .as_ref()
                        .is_some_and(|inner| inner.literal.is_some())
                    && !value.text.starts_with('(')
                {
                    Expr::new(format!("(int){}", value.text), precedence::unary())
                } else {
                    let implicit = match instruction.op {
                        Op::ByteToInt => "int",
                        Op::ByteToFloat | Op::IntToFloat => "float",
                        Op::ByteToBool
                        | Op::IntToBool
                        | Op::FloatToBool
                        | Op::NameToBool
                        | Op::StringToBool
                        | Op::ObjectToBool => "bool",
                        _ => "string",
                    };
                    let mut result = value;
                    result.implicit = Some(implicit.into());
                    result
                }
            }
            Op::EnumToString => {
                let ty = self.type_name(a0()?)?;
                let raw_value = self.parse_expr()?;
                let mut value = self.as_enum(Some(&ty), raw_value)?;
                if value.type_name.as_deref() != Some(ty.as_str()) {
                    value = Expr::new(
                        format!(
                            "({ty}){}",
                            wrap(&explicit(value, false), precedence::unary())
                        ),
                        precedence::unary(),
                    );
                    value.type_name = Some(ty);
                }
                value.implicit = Some("string".into());
                value
            }
            _ => {
                return Err(DecompilerError(format!(
                    "{:?} cannot appear inside an expression.",
                    instruction.op
                )))
            }
        };
        Ok(result)
    }

    fn variable(&self, name_index: i32, scope: &[ScriptProperty]) -> Result<Expr, DecompilerError> {
        let name = self.name(name_index)?.to_owned();
        let mut value = Expr::new(name.clone(), precedence::primary());
        value.type_name = scope
            .iter()
            .find(|property| property.name == name)
            .map(|property| property.type_name.clone());
        Ok(value)
    }

    fn current_owner(&self, function: &ScriptFunction) -> String {
        if let Some(class_name) = function.class.as_deref() {
            if let Some(class) = self
                .blob
                .classes
                .iter()
                .find(|class| class.name == class_name)
            {
                if class.is_state {
                    return format!("{}State{}", class.state_of, class.name);
                }
                return class.name.clone();
            }
        }
        function.owner.clone()
    }

    fn is_known_base(&self, owner: &str, target: &str) -> bool {
        static NATIVE: OnceLock<HashMap<String, Option<String>>> = OnceLock::new();
        let native = NATIVE.get_or_init(|| {
            Rtti::load_built_in()
                .map(|rtti| {
                    rtti.classes.into_iter().fold(
                        HashMap::<String, Option<String>>::new(),
                        |mut parents, class| {
                            parents.entry(class.name).or_insert(class.base);
                            parents
                        },
                    )
                })
                .unwrap_or_default()
        });
        let mut current = owner.to_owned();
        for _ in 0..64 {
            if current.is_empty() {
                break;
            }
            current = self
                .blob
                .classes
                .iter()
                .find(|class| !class.is_state && class.name == current)
                .map(|class| class.base.clone())
                .or_else(|| native.get(&current).cloned().flatten())
                .unwrap_or_default();
            if current == target {
                return true;
            }
        }
        false
    }

    fn member_type(&self, type_index: i32, name: &str) -> Option<String> {
        let owner = usize::try_from(type_index)
            .ok()
            .and_then(|index| self.blob.types.get(index))
            .map(|value| value.0.as_str())?;
        self.blob
            .classes
            .iter()
            .find(|class| class.name == owner)
            .and_then(|class| {
                class
                    .properties
                    .iter()
                    .find(|property| property.name == name)
            })
            .map(|property| property.type_name.clone())
            .or_else(|| {
                self.blob
                    .structs
                    .iter()
                    .find(|structure| structure.name == owner)
                    .and_then(|structure| {
                        structure
                            .properties
                            .iter()
                            .find(|property| property.name == name)
                    })
                    .map(|property| property.type_name.clone())
            })
            .or_else(|| {
                self.blob
                    .added_fields
                    .iter()
                    .find(|field| field.owner == owner && field.name == name)
                    .map(|field| field.type_name.clone())
            })
    }

    fn as_enum(&self, ty: Option<&str>, value: Expr) -> Result<Expr, DecompilerError> {
        let (Some(ty), Some(raw)) = (ty, value.literal) else {
            return Ok(value);
        };
        let decoded = self.enums.decode_constant(ty, raw, value.storage_bits);
        if let Some(constant) = self.enums.find(ty, decoded)? {
            let mut result = Expr::new(constant, precedence::primary());
            result.type_name = Some(ty.to_owned());
            result.literal = Some(decoded);
            return Ok(result);
        }
        Ok(value)
    }

    fn parse_args(&mut self) -> Result<Vec<Expr>, DecompilerError> {
        let mut args = Vec::new();
        while self.position < self.code.len() {
            match self.code[self.position].op {
                Op::ParamEnd => {
                    self.position += 1;
                    break;
                }
                Op::Skip => self.position += 1,
                _ => args.push(self.parse_expr()?),
            }
        }
        Ok(args)
    }

    fn array_operation(
        &mut self,
        operation: Op,
        array_type: &str,
    ) -> Result<Expr, DecompilerError> {
        let array = self.parse_expr()?;
        let target = wrap(&array, precedence::primary());
        let result = match operation {
            Op::ArrayClear => Expr::new(format!("{target}.Clear()"), precedence::primary()),
            Op::ArraySize => Expr::new(format!("{target}.Size()"), precedence::primary()),
            Op::ArrayPopBack => Expr::new(format!("{target}.PopBack()"), precedence::primary()),
            Op::ArrayLast => Expr::new(format!("{target}.Last()"), precedence::primary()),
            Op::ArrayResize => Expr::new(
                format!("{target}.Resize({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayGrow => Expr::new(
                format!("{target}.Grow({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayFindFirst | Op::ArrayFindFirstFast => Expr::new(
                format!("{target}.FindFirst({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayFindLast | Op::ArrayFindLastFast => Expr::new(
                format!("{target}.FindLast({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayContains | Op::ArrayContainsFast => Expr::new(
                format!("{target}.Contains({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayPushBack => Expr::new(
                format!("{target}.PushBack({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayRemove | Op::ArrayRemoveFast => Expr::new(
                format!("{target}.Remove({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayErase => Expr::new(
                format!("{target}.Erase({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayEraseFast => Expr::new(
                format!("{target}.EraseFast({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::ArrayInsert => {
                let index = self.parse_expr()?;
                let value = self.parse_expr()?;
                Expr::new(
                    format!("{target}.Insert({}, {})", index.text, value.text),
                    precedence::primary(),
                )
            }
            Op::ArrayElement => {
                let index = self.parse_expr()?;
                let mut value =
                    Expr::new(format!("{target}[{}]", index.text), precedence::primary());
                let inner = array_type
                    .strip_prefix("array<")
                    .and_then(|value| value.strip_suffix('>'))
                    .unwrap_or(array_type);
                value.type_name = Some(inner.to_owned());
                value
            }
            _ => {
                return Err(DecompilerError(format!(
                    "Unsupported array operation {operation:?}."
                )))
            }
        };
        Ok(result)
    }

    fn static_array_operation(&mut self, operation: Op) -> Result<Expr, DecompilerError> {
        let array = self.parse_expr()?;
        let target = wrap(&array, precedence::primary());
        Ok(match operation {
            Op::StaticArraySize => Expr::new(format!("{target}.Size()"), precedence::primary()),
            Op::StaticArrayLast => Expr::new(format!("{target}.Last()"), precedence::primary()),
            Op::StaticArrayFindFirst | Op::StaticArrayFindFirstFast => Expr::new(
                format!("{target}.FindFirst({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::StaticArrayFindLast | Op::StaticArrayFindLastFast => Expr::new(
                format!("{target}.FindLast({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::StaticArrayContains | Op::StaticArrayContainsFast => Expr::new(
                format!("{target}.Contains({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::StaticArrayElement => Expr::new(
                format!("{target}[{}]", self.parse_expr()?.text),
                precedence::primary(),
            ),
            _ => {
                return Err(DecompilerError(format!(
                    "Unsupported static-array operation {operation:?}."
                )))
            }
        })
    }

    fn map_operation(&mut self, operation: Op) -> Result<Expr, DecompilerError> {
        let target = wrap(&self.parse_expr()?, precedence::primary());
        Ok(match operation {
            Op::MapClear => Expr::new(format!("{target}.Clear()"), precedence::primary()),
            Op::MapSize => Expr::new(format!("{target}.Size()"), precedence::primary()),
            Op::MapContains => {
                let mut value = Expr::new(
                    format!("{target}.Contains({})", self.parse_expr()?.text),
                    precedence::primary(),
                );
                value.type_name = Some("Bool".into());
                value
            }
            Op::MapErase => {
                let mut value = Expr::new(
                    format!("{target}.Erase({})", self.parse_expr()?.text),
                    precedence::primary(),
                );
                value.type_name = Some("Bool".into());
                value
            }
            Op::MapKey => Expr::new(
                format!("{target}.Key({})", self.parse_expr()?.text),
                precedence::primary(),
            ),
            Op::MapTryGet => {
                let key = self.parse_expr()?;
                let output = self.parse_expr()?;
                let mut value = Expr::new(
                    format!("{target}.TryGet({}, {})", key.text, output.text),
                    precedence::primary(),
                );
                value.type_name = Some("Bool".into());
                value
            }
            Op::MapElement => Expr::new(
                format!("{target}[{}]", self.parse_expr()?.text),
                precedence::primary(),
            ),
            _ => {
                return Err(DecompilerError(format!(
                    "Unsupported map operation {operation:?}."
                )))
            }
        })
    }
}

fn int_expr(value: i64) -> Expr {
    let mut result = Expr::new(
        value.to_string(),
        if value < 0 {
            precedence::unary()
        } else {
            precedence::primary()
        },
    );
    result.literal = Some(value);
    result
}

fn wrap(value: &Expr, minimum: i32) -> String {
    if value.prec < minimum {
        format!("({})", value.text)
    } else {
        value.text.clone()
    }
}

fn explicit(mut value: Expr, operator_operand: bool) -> Expr {
    if let Some(ty) = value.implicit.clone() {
        if !operator_operand || matches!(ty.as_str(), "int" | "float" | "string") {
            value.implicit = None;
            let text = format!("({ty}){}", wrap(&value, precedence::primary()));
            return Expr::new(text, precedence::unary());
        }
    }
    value
}

fn quote(value: &str, delimiter: char) -> String {
    let escaped = value.replace(delimiter, &format!("\\{delimiter}"));
    format!("{delimiter}{escaped}{delimiter}")
}

fn format_float(value: f32) -> Result<String, DecompilerError> {
    crate::recovery::source_writer::format_float(value)
        .map_err(|error| DecompilerError(error.to_string()))
}

fn call(name: &str, args: &[Expr]) -> Expr {
    let mut used = args.len();
    while used > 0 && args[used - 1].is_empty() {
        used -= 1;
    }
    Expr::new(
        format!(
            "{name}({})",
            args[..used]
                .iter()
                .map(|argument| explicit(argument.clone(), false).text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        precedence::primary(),
    )
}

fn operator(id: i32, args: &[Expr]) -> Result<Expr, DecompilerError> {
    let (symbol, prec) = operators::try_get(id).ok_or_else(|| {
        DecompilerError(format!(
            "Compiled operator {id} cannot be preserved in source."
        ))
    })?;
    if args.is_empty() || args.len() > 2 {
        return Err(DecompilerError(format!(
            "Compiled operator {id} cannot be preserved in source."
        )));
    }
    if args.len() == 1 {
        return Ok(Expr::new(
            format!(
                "{symbol}{}",
                wrap(&explicit(args[0].clone(), true), precedence::primary())
            ),
            precedence::unary(),
        ));
    }
    Ok(binary(
        explicit(args[0].clone(), true),
        symbol,
        prec,
        explicit(args[1].clone(), true),
    ))
}

fn binary(mut left: Expr, symbol: &str, prec: i32, mut right: Expr) -> Expr {
    if left.enum_type.is_some()
        && left.enum_type == right.enum_type
        && left.inner.is_some()
        && right.inner.is_some()
    {
        if left
            .inner
            .as_ref()
            .is_some_and(|inner| inner.literal.is_none())
        {
            left = *left.inner.take().unwrap();
        }
        if right
            .inner
            .as_ref()
            .is_some_and(|inner| inner.literal.is_none())
        {
            right = *right.inner.take().unwrap();
        }
    }
    if prec == precedence::assign() {
        return Expr::new(format!("{} {symbol} {}", left.text, right.text), prec);
    }
    let left_text = wrap(&left, prec);
    let mut right_text = if right.prec <= prec {
        format!("({})", right.text)
    } else {
        right.text.clone()
    };
    if matches!(symbol, "&&" | "||") && right.prec == prec && right.text.contains(symbol) {
        right_text = right.text;
    }
    Expr::new(format!("{left_text} {symbol} {right_text}"), prec)
}

/// Convenience function for consumers that only need the first expression.
pub fn decompile_expression(
    blob: &ScriptBlob,
    function: &ScriptFunction,
    enums: &EnumResolver,
) -> Result<RecoveredExpression, DecompilerError> {
    let mut decompiler = Decompiler::new(blob, enums);
    decompiler
        .decompile_expression(function)
        .map(|value| value.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_blob::{ScriptEnum, ScriptProperty};

    fn function(code: Vec<u8>) -> ScriptFunction {
        let runtime_size = decode(&code)
            .unwrap()
            .last()
            .map(|instruction| instruction.rt_end)
            .unwrap_or(0);
        ScriptFunction {
            name: "Run".into(),
            owner: "C".into(),
            flags: 0,
            returns: vec![],
            params: vec![],
            locals: vec![],
            runtime_size,
            code,
            kind: FunctionKind::Method,
            class: Some("C".into()),
        }
    }

    #[test]
    fn recovers_literals_and_exact_float_spelling() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let integer =
            decompile_expression(&blob, &function(vec![Op::IntConst as u8, 5]), &enums).unwrap();
        assert_eq!(integer.text, "5");
        assert_eq!(integer.literal, Some(5));
        let float = decompile_expression(
            &blob,
            &function(vec![Op::FloatConst as u8, 0, 0, 128, 63]),
            &enums,
        )
        .unwrap();
        assert_eq!(float.text, "1.0");
    }

    #[test]
    fn recovers_byte_width_and_escaped_literals() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let byte =
            decompile_expression(&blob, &function(vec![Op::ByteConst as u8, 255]), &enums).unwrap();
        assert_eq!(byte.storage_bits, 8);
        let string = decompile_expression(
            &blob,
            &function(vec![Op::StringConst as u8, 2, b'a', b'"']),
            &enums,
        )
        .unwrap();
        assert_eq!(string.text, "\"a\\\"\"");
    }

    #[test]
    fn resolves_integer_enum_constants_and_keeps_unknown_enum_provenance() {
        let mut blob = ScriptBlob::default();
        blob.types.push(("E".into(), 3));
        blob.enums.push(ScriptEnum {
            name: "E".into(),
            members: vec![("First".into(), 0)],
        });
        let enums = EnumResolver::empty(&blob).unwrap();
        let known = decompile_expression(
            &blob,
            &function(vec![Op::IntToEnum as u8, 0, Op::IntZero as u8]),
            &enums,
        )
        .unwrap();
        assert_eq!(known.text, "First");
        let unknown = decompile_expression(
            &blob,
            &function(vec![Op::IntToEnum as u8, 0, Op::IntConst as u8, 7]),
            &enums,
        )
        .unwrap();
        assert_eq!(unknown.text, "7");
        assert_eq!(unknown.enum_type.as_deref(), Some("E"));
    }

    #[test]
    fn recovers_native_operator_calls_from_final_function_opcodes() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        // FinalFunc(h, h, f=-2) followed by two integer arguments and ParamEnd.
        let code = vec![
            Op::FinalFunc as u8,
            0,
            0,
            0,
            0,
            0x82,
            Op::IntConst as u8,
            2,
            Op::IntConst as u8,
            3,
            Op::ParamEnd as u8,
        ];
        let recovered = decompile_expression(&blob, &function(code), &enums).unwrap();
        assert_eq!(recovered.text, "2 + 3");
    }

    #[test]
    fn preserves_operator_precedence_for_nested_prefix_expressions() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        // 2 * (3 + 4), with each FinalFunc terminated by its own ParamEnd.
        let code = vec![
            Op::FinalFunc as u8,
            0,
            0,
            0,
            0,
            0x84,
            Op::IntConst as u8,
            2,
            Op::FinalFunc as u8,
            0,
            0,
            0,
            0,
            0x82,
            Op::IntConst as u8,
            3,
            Op::IntConst as u8,
            4,
            Op::ParamEnd as u8,
            Op::ParamEnd as u8,
        ];
        let recovered = decompile_expression(&blob, &function(code), &enums).unwrap();
        assert_eq!(recovered.text, "2 * (3 + 4)");
    }

    #[test]
    fn recovers_array_element_type_and_map_boolean_result_type() {
        let mut blob = ScriptBlob::default();
        blob.names.push("items".into());
        blob.types.push(("array:2,0,Int32".into(), 0));
        blob.types.push(("map:2,0,String,Int32".into(), 0));
        let enums = EnumResolver::empty(&blob).unwrap();
        let mut array_function = function(vec![
            Op::ArrayElement as u8,
            0,
            Op::LocalVar as u8,
            0,
            Op::IntZero as u8,
        ]);
        array_function.locals.push(ScriptProperty {
            name: "items".into(),
            flags: 0,
            type_name: "array:2,0,Int32".into(),
            owner: "C".into(),
            hint: String::new(),
            binding: String::new(),
        });
        let element = decompile_expression(&blob, &array_function, &enums).unwrap();
        assert_eq!(element.text, "items[0]");
        assert_eq!(element.type_name.as_deref(), Some("int"));

        let mut map_function = function(vec![
            Op::MapContains as u8,
            1,
            Op::LocalVar as u8,
            0,
            Op::StringConst as u8,
            1,
            b'k',
        ]);
        map_function.locals.push(ScriptProperty {
            name: "items".into(),
            flags: 0,
            type_name: "map:2,0,String,Int32".into(),
            owner: "C".into(),
            hint: String::new(),
            binding: String::new(),
        });
        let contains = decompile_expression(&blob, &map_function, &enums).unwrap();
        assert_eq!(contains.text, "items.Contains(\"k\")");
        assert_eq!(contains.type_name.as_deref(), Some("Bool"));
    }

    #[test]
    fn rejects_expression_streams_with_missing_operands() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let error = decompile_expression(
            &blob,
            &function(vec![Op::Assign as u8, Op::IntConst as u8, 1]),
            &enums,
        )
        .unwrap_err();
        assert!(error.to_string().contains("middle of an expression"));
    }

    #[test]
    fn recovers_member_and_local_types_from_blob_metadata() {
        let mut blob = ScriptBlob::default();
        blob.names.push("value".into());
        blob.types.push(("C".into(), 7));
        blob.classes.push(crate::script_blob::ScriptClass {
            name: "C".into(),
            base: "".into(),
            state_of: "".into(),
            is_state: false,
            flags: 0,
            properties: vec![ScriptProperty {
                name: "value".into(),
                flags: 0,
                type_name: "Int32".into(),
                owner: "C".into(),
                hint: String::new(),
                binding: String::new(),
            }],
            functions: vec![],
            defaults: vec![],
        });
        let enums = EnumResolver::empty(&blob).unwrap();
        let member = function(vec![Op::StructMember as u8, 0, 0, Op::This as u8]);
        let recovered_member = decompile_expression(&blob, &member, &enums).unwrap();
        assert_eq!(recovered_member.text, "this.value");
        assert_eq!(recovered_member.type_name.as_deref(), Some("Int32"));

        let mut local_function = function(vec![Op::LocalVar as u8, 1]);
        local_function.locals.push(ScriptProperty {
            name: "local".into(),
            flags: 0,
            type_name: "Int32".into(),
            owner: "C".into(),
            hint: String::new(),
            binding: String::new(),
        });
        blob.names.push("local".into());
        let recovered_local = decompile_expression(&blob, &local_function, &enums).unwrap();
        assert_eq!(recovered_local.text, "local");
        assert_eq!(recovered_local.type_name.as_deref(), Some("Int32"));
    }

    #[test]
    fn reconstructs_linear_statements_and_return_values() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let function = function(vec![
            Op::IntConst as u8,
            42,
            Op::Return as u8,
            Op::IntConst as u8,
            7,
        ]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(lines, vec!["42;", "return 7;"]);
        assert!(decompiler.is_body_complete());
    }

    #[test]
    fn reconstructs_if_branch_from_jump_target() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        // JumpIfFalse skips the true branch to the end of the function.
        let function = function(vec![
            Op::JumpIfFalse as u8,
            6,
            0,
            Op::BoolTrue as u8,
            Op::IntConst as u8,
            42,
        ]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(lines, vec!["if (true)", "{", "\t42;", "}"]);
        assert!(decompiler.is_body_complete());
    }

    #[test]
    fn reconstructs_while_and_do_while_loops() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        // while (true) { 42; } — the final jump returns to the condition.
        let while_function = function(vec![
            Op::JumpIfFalse as u8,
            9,
            0,
            Op::BoolTrue as u8,
            Op::IntConst as u8,
            42,
            Op::Jump as u8,
            0xF4,
            0xFF,
        ]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&while_function, 0).unwrap();
        assert_eq!(lines, vec!["while (true)", "{", "\t42;", "}"]);
        assert!(decompiler.is_body_complete());

        // do { 42; } while (true); — condition is followed by a back jump.
        let do_function = function(vec![
            Op::IntConst as u8,
            42,
            Op::JumpIfFalse as u8,
            4,
            0,
            Op::BoolTrue as u8,
            Op::Jump as u8,
            0xF4,
            0xFF,
        ]);
        let lines = decompiler.decompile_body(&do_function, 0).unwrap();
        assert_eq!(lines, vec!["do", "{", "\t42;", "} while (true);"]);
        assert!(decompiler.is_body_complete());
    }

    #[test]
    fn reconstructs_switch_case_chain_and_default() {
        let mut blob = ScriptBlob::default();
        blob.names.push("choice".into());
        blob.types.push(("Int32".into(), 0));
        let enums = EnumResolver::empty(&blob).unwrap();
        // Switch -> case 1 -> body 10 -> default -> body 20.
        let mut function = function(vec![
            Op::Switch as u8,
            0,
            9,
            0,
            Op::LocalVar as u8,
            0,
            Op::SwitchLabel as u8,
            12,
            0,
            0,
            0,
            Op::IntConst as u8,
            1,
            Op::IntConst as u8,
            10,
            Op::SwitchDefault as u8,
            Op::IntConst as u8,
            20,
        ]);
        function.locals.push(ScriptProperty {
            name: "choice".into(),
            flags: 0,
            type_name: "Int32".into(),
            owner: "C".into(),
            hint: String::new(),
            binding: String::new(),
        });
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(
            lines,
            vec![
                "switch (choice)",
                "{",
                "\tcase 1:",
                "\t\t10;",
                "\tdefault:",
                "\t\t20;",
                "}",
            ]
        );
        assert!(decompiler.is_body_complete());
    }

    #[test]
    fn marks_unstructured_jumps_as_incomplete_instead_of_claiming_recovery() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let function = function(vec![Op::Jump as u8, 97, 0]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(
            lines,
            vec!["// (jump to offset 100 could not be structured)"]
        );
        assert!(!decompiler.is_body_complete());
    }

    #[test]
    fn reconstructs_if_else_branches() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        // False branch jumps to the else expression; the then branch jumps past it.
        let function = function(vec![
            Op::JumpIfFalse as u8,
            9,
            0,
            Op::BoolTrue as u8,
            Op::IntConst as u8,
            1,
            Op::Jump as u8,
            5,
            0,
            Op::IntConst as u8,
            2,
        ]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(
            lines,
            vec!["if (true)", "{", "\t1;", "}", "else", "{", "\t2;", "}"]
        );
        assert!(decompiler.is_body_complete());
    }

    #[test]
    fn reconstructs_for_loop_from_same_line_init_condition_and_step() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let function = function(vec![
            Op::IntConst as u8,
            0,
            Op::JumpIfFalse as u8,
            14,
            0,
            Op::BoolTrue as u8,
            Op::IntConst as u8,
            42,
            Op::IntConst as u8,
            1,
            Op::Jump as u8,
            0xEF,
            0xFF,
        ]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(lines, vec!["for (0; true; 1)", "{", "\t42;", "}"]);
        assert!(decompiler.is_body_complete());
    }

    #[test]
    fn skips_latent_save_point_values_without_emitting_source_statements() {
        let blob = ScriptBlob::default();
        let enums = EnumResolver::empty(&blob).unwrap();
        let function = function(vec![
            Op::SavePoint as u8,
            0,
            0,
            0,
            Op::SaveValue as u8,
            0,
            Op::IntConst as u8,
            0x63,
            0x01,
            Op::SavePointEnd as u8,
            Op::IntConst as u8,
            1,
        ]);
        let mut decompiler = Decompiler::new(&blob, &enums);
        let lines = decompiler.decompile_body(&function, 0).unwrap();
        assert_eq!(lines, vec!["1;"]);
        assert!(decompiler.is_body_complete());
    }
}
