//! Canonical control-flow graph comparison ported from
//! `WSCompiler.Core/Recovery/ControlFlowComparison.cs`.
//!
//! The graph is numbered in breadth-first traversal order, so equivalent
//! functions remain comparable when the compiler changes physical jump
//! layout. Unsupported expression/control-flow encodings are rejected rather
//! than silently treated as equivalent.

use super::blob_comparison::function_identity;
use super::enum_resolver::{EnumMap, EnumResolver, RecoveryEnumError};
use crate::ast::{EnumDecl, FieldDecl, FunctionDecl, Item, SourceFile, TypeRef};
use crate::bytecode::{decode, BytecodeError, Instruction, Op};
use crate::operators;
use crate::rtti::{Rtti, RttiError};
use crate::script_blob::{ScriptBlob, ScriptFunction};
use crate::symbols::Symbols;
use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error;
use std::fmt;

/// Canonical graph and the representation differences ignored while building it.
///
/// `normalizations` is an insertion-ordered vector to retain the observable
/// ordering of the original .NET dictionary without adding a map dependency.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComparedControlFlow {
    pub graph: Vec<String>,
    pub normalizations: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlFlowComparisonError(pub String);

impl fmt::Display for ControlFlowComparisonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for ControlFlowComparisonError {}
impl From<BytecodeError> for ControlFlowComparisonError {
    fn from(value: BytecodeError) -> Self {
        Self(value.to_string())
    }
}
impl From<RecoveryEnumError> for ControlFlowComparisonError {
    fn from(value: RecoveryEnumError) -> Self {
        Self(value.to_string())
    }
}
impl From<RttiError> for ControlFlowComparisonError {
    fn from(value: RttiError) -> Self {
        Self(value.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FunctionSignature {
    parameters: Vec<String>,
    return_type: Option<String>,
}

/// Declaration context used to qualify fields and method calls while comparing
/// compiled bodies. Script declarations take precedence over built-in RTTI.
#[derive(Debug, Clone, Default)]
pub struct ControlFlowContext {
    functions: HashMap<String, FunctionSignature>,
    parents: HashMap<String, String>,
    machines: HashMap<String, String>,
    fields: HashMap<String, String>,
    enum_values: EnumMap,
}

impl ControlFlowContext {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_declarations(
        declarations: &[SourceFile],
    ) -> Result<Self, ControlFlowComparisonError> {
        let rtti = Rtti::load_built_in()?;
        let mut enum_declarations: Vec<EnumDecl> = rtti
            .enums
            .iter()
            .map(|value| EnumDecl {
                name: value.name.clone(),
                members: value
                    .options
                    .iter()
                    .map(|(name, number)| (name.clone(), Some(i64::from(*number))))
                    .collect(),
                lines: Vec::new(),
            })
            .collect();
        enum_declarations.extend(
            declarations
                .iter()
                .flat_map(|file| file.items.iter())
                .filter_map(|item| {
                    if let Item::EnumItem(declaration) = item {
                        Some(declaration.clone())
                    } else {
                        None
                    }
                }),
        );
        let enum_values = EnumResolver::read_enums(&enum_declarations)?;

        let mut symbols = Symbols::default();
        symbols.add_type_names(declarations);
        symbols.add_rtti_classes(&rtti);
        symbols.resolve_state_parents();

        let mut result = Self {
            enum_values,
            ..Self::default()
        };
        for class in symbols.classes.values() {
            result
                .parents
                .entry(class.name.clone())
                .or_insert_with(|| class.parent.clone().unwrap_or_default());
            if let Some(machine) = &class.state_machine {
                result
                    .machines
                    .entry(class.name.clone())
                    .or_insert_with(|| machine.clone());
            }
        }

        for file in declarations {
            for item in &file.items {
                match item {
                    Item::ClassItem(declaration) => {
                        let owner = Symbols::class_key(declaration);
                        for field in &declaration.fields {
                            result.add_field(&owner, field);
                        }
                        for method in &declaration.methods {
                            result.add_function(&owner, method);
                        }
                    }
                    Item::FieldItem(field) => {
                        result.add_field(
                            field
                                .annotation
                                .as_ref()
                                .and_then(|annotation| annotation.class.as_deref())
                                .unwrap_or(""),
                            field,
                        );
                    }
                    Item::FunctionItem(function) => {
                        result.add_function(
                            function
                                .annotation
                                .as_ref()
                                .and_then(|annotation| annotation.class.as_deref())
                                .unwrap_or(""),
                            function,
                        );
                    }
                    Item::EnumItem(_) => {}
                }
            }
        }

        for class in &rtti.classes {
            for (name, type_name) in &class.properties {
                result
                    .fields
                    .entry(format!("{}.{}", class.name, name))
                    .or_insert_with(|| type_name.clone());
            }
        }
        Ok(result)
    }

    fn add_field(&mut self, owner: &str, field: &FieldDecl) {
        let type_name = format_type_ref(&field.type_ref);
        for name in &field.names {
            self.fields
                .entry(format!("{owner}.{name}"))
                .or_insert_with(|| type_name.clone());
        }
    }

    fn add_function(&mut self, owner: &str, function: &FunctionDecl) {
        let key = if owner.is_empty() {
            function.name.clone()
        } else {
            format!("{owner}.{}", function.name)
        };
        let signature = FunctionSignature {
            parameters: function
                .params
                .iter()
                .map(|parameter| format_type_ref(&parameter.type_ref))
                .collect(),
            return_type: function.return_type.as_ref().map(format_type_ref),
        };
        self.functions.entry(key).or_insert(signature);
    }

    fn machine(&self, owner: &str) -> Option<&str> {
        self.machines.get(owner).map(String::as_str)
    }

    fn field(&self, owner: &str, name: &str) -> Option<&str> {
        let mut current = strip_handle(owner);
        for _ in 0..64 {
            if current.is_empty() {
                break;
            }
            if let Some(value) = self.fields.get(&format!("{current}.{name}")) {
                return Some(value);
            }
            current = self.parents.get(current).map(String::as_str).unwrap_or("");
        }
        None
    }

    fn find(&self, owner: &str, name: &str) -> Option<&FunctionSignature> {
        let mut current = strip_handle(owner);
        if current.is_empty() {
            return self.functions.get(name);
        }
        for _ in 0..64 {
            if current.is_empty() {
                break;
            }
            if let Some(value) = self.functions.get(&format!("{current}.{name}")) {
                return Some(value);
            }
            current = self.parents.get(current).map(String::as_str).unwrap_or("");
        }
        None
    }
}

fn strip_handle(value: &str) -> &str {
    value.strip_prefix("handle:").unwrap_or(value)
}

fn format_type_ref(value: &TypeRef) -> String {
    match (value.name.as_str(), value.args.as_slice()) {
        ("array", [element]) => format!("array:2,0,{}", format_type_ref(element)),
        ("map", [key, element]) => format!(
            "map:2,0,{},{}",
            format_type_ref(key),
            format_type_ref(element)
        ),
        _ => value.name.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    start: i32,
    label: String,
    targets: Vec<i32>,
    forward: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Expression {
    text: String,
    end: i32,
    empty: bool,
    number: Option<i64>,
    enum_type: Option<String>,
    type_name: Option<String>,
    skipped: Option<Box<Expression>>,
    logic: Option<String>,
    terms: Option<Vec<Expression>>,
    conditional: Option<Vec<Expression>>,
    storage_bits: i32,
}

impl Expression {
    fn new(text: String, end: i32) -> Self {
        Self {
            text,
            end,
            empty: false,
            number: None,
            enum_type: None,
            type_name: None,
            skipped: None,
            logic: None,
            terms: None,
            conditional: None,
            storage_bits: 0,
        }
    }
    fn empty(end: i32) -> Self {
        let mut value = Self::new("omitted".into(), end);
        value.empty = true;
        value
    }
}

/// Compare a compiled function's reachable control-flow graph independently of
/// physical jump layout and the known representation normalizations.
pub struct ControlFlowComparison;

impl ControlFlowComparison {
    pub fn read(
        blob: &ScriptBlob,
        function: &ScriptFunction,
    ) -> Result<ComparedControlFlow, ControlFlowComparisonError> {
        Self::read_with_context(blob, function, None, None)
    }

    pub fn read_with_context(
        blob: &ScriptBlob,
        function: &ScriptFunction,
        context: Option<&ControlFlowContext>,
        type_corrections: Option<&HashMap<String, String>>,
    ) -> Result<ComparedControlFlow, ControlFlowComparisonError> {
        let empty_context = ControlFlowContext::empty();
        Reader::new(
            blob,
            function,
            context.unwrap_or(&empty_context),
            type_corrections,
        )
        .read()
    }
}

struct Reader<'a> {
    blob: &'a ScriptBlob,
    function: &'a ScriptFunction,
    context: &'a ControlFlowContext,
    type_corrections: Option<&'a HashMap<String, String>>,
    code: Vec<Instruction>,
    changes: Vec<(String, usize)>,
    nodes: HashMap<i32, Node>,
    cases: HashMap<i32, Expression>,
    switches: Vec<(i32, String)>,
    position: usize,
    depth: usize,
    receiver: Option<String>,
    enums: Option<EnumResolver>,
}

impl<'a> Reader<'a> {
    fn new(
        blob: &'a ScriptBlob,
        function: &'a ScriptFunction,
        context: &'a ControlFlowContext,
        type_corrections: Option<&'a HashMap<String, String>>,
    ) -> Self {
        Self {
            blob,
            function,
            context,
            type_corrections,
            code: Vec::new(),
            changes: Vec::new(),
            nodes: HashMap::new(),
            cases: HashMap::new(),
            switches: Vec::new(),
            position: 0,
            depth: 0,
            receiver: None,
            enums: None,
        }
    }

    fn owner(&self) -> String {
        if let Some(class_name) = &self.function.class {
            if let Some(class) = self
                .blob
                .classes
                .iter()
                .find(|class| &class.name == class_name)
            {
                if class.is_state {
                    return Symbols::state_class_key(&class.state_of, &class.name);
                }
                return class.name.clone();
            }
        }
        self.function
            .class
            .clone()
            .unwrap_or_else(|| self.function.owner.clone())
    }

    fn read(mut self) -> Result<ComparedControlFlow, ControlFlowComparisonError> {
        if self.function.flags & 1 != 0 {
            let mut normalizations = Vec::new();
            if !self.function.code.is_empty() {
                normalizations.push(("nonexecutable-import-payload".into(), 1));
            }
            return Ok(ComparedControlFlow {
                graph: vec![format!(
                    "native:{}",
                    function_identity(self.blob, self.function)
                )],
                normalizations,
            });
        }

        self.code = decode(&self.function.code)?;
        while self.position < self.code.len() {
            let instruction = self.code[self.position].clone();
            self.position += 1;
            let start = instruction.rt;
            let node = match instruction.op {
                Op::Line | Op::Target | Op::Nop => {
                    if instruction.op == Op::Nop {
                        self.changed("statement-noop", 1);
                    }
                    Node {
                        start,
                        label: String::new(),
                        targets: vec![instruction.rt_end],
                        forward: true,
                    }
                }
                Op::Jump => {
                    self.changed("jump-forwarding", 1);
                    Node {
                        start,
                        label: String::new(),
                        targets: vec![instruction.jump_target()],
                        forward: true,
                    }
                }
                Op::JumpIfFalse => {
                    let condition = self.expr()?;
                    Node {
                        start,
                        label: format!("if:{}", condition.text),
                        targets: vec![condition.end, instruction.jump_target()],
                        forward: false,
                    }
                }
                Op::Return => {
                    let mut value = self.expr()?;
                    if let Some(return_type) = self.function.returns.first() {
                        value = self.as_enum(value, Some(&return_type.type_name))?;
                    }
                    let no_value = value.empty
                        && self.function.returns.is_empty()
                        && self.function.flags & 0x20 == 0;
                    Node {
                        start,
                        label: if no_value {
                            "end".into()
                        } else {
                            format!("return:{}", value.text)
                        },
                        targets: Vec::new(),
                        forward: false,
                    }
                }
                Op::Switch => {
                    let selector = self.expr()?;
                    let type_index = arg(&instruction, 0)?;
                    let type_name = self.raw_type(type_index)?.to_owned();
                    self.switches.push((start, type_name));
                    let target = instruction
                        .rt_end
                        .checked_add(arg(&instruction, 1)?)
                        .ok_or_else(|| invalid("Switch target overflow."))?;
                    Node {
                        start,
                        label: format!("switch:{}:{}", self.type_label(type_index)?, selector.text),
                        targets: vec![target],
                        forward: false,
                    }
                }
                Op::SwitchLabel => {
                    let label = self.expr()?;
                    self.cases.insert(start, label.clone());
                    let expected = instruction
                        .rt_end
                        .checked_add(arg(&instruction, 1)?)
                        .ok_or_else(|| invalid("Switch-label boundary overflow."))?;
                    if label.end != expected {
                        return Err(invalid("Switch-label body boundary changed."));
                    }
                    let branch = instruction
                        .rt
                        .checked_add(3)
                        .and_then(|value| value.checked_add(arg(&instruction, 0).ok()?))
                        .ok_or_else(|| invalid("Switch-label target overflow."))?;
                    Node {
                        start,
                        label: format!("case:{}", label.text),
                        targets: vec![label.end, branch],
                        forward: false,
                    }
                }
                Op::SwitchDefault => Node {
                    start,
                    label: "default".into(),
                    targets: vec![instruction.rt_end],
                    forward: false,
                },
                _ => {
                    self.position -= 1;
                    let expression = self.expr()?;
                    Node {
                        start,
                        label: format!("expression:{}", expression.text),
                        targets: vec![expression.end],
                        forward: false,
                    }
                }
            };
            if self.nodes.insert(start, node).is_some() {
                return Err(invalid(
                    "Two instructions share a runtime statement boundary.",
                ));
            }
        }

        if self
            .code
            .last()
            .is_some_and(|instruction| instruction.rt_end != self.function.runtime_size)
        {
            return Err(invalid("The function runtime boundary is inconsistent."));
        }
        self.nodes.insert(
            self.function.runtime_size,
            Node {
                start: self.function.runtime_size,
                label: "end".into(),
                targets: Vec::new(),
                forward: false,
            },
        );

        for (switch_start, enum_type) in self.switches.clone() {
            let first_target = self
                .nodes
                .get(&switch_start)
                .and_then(|node| node.targets.first())
                .copied()
                .ok_or_else(|| invalid("Switch node has no dispatch target."))?;
            let mut at = self.resolve(first_target)?;
            let mut visited = HashSet::new();
            while visited.insert(at) {
                let Some(label) = self.cases.get(&at).cloned() else {
                    break;
                };
                let normalized = self.as_enum(label, Some(&enum_type))?;
                let next = self
                    .nodes
                    .get(&at)
                    .and_then(|node| node.targets.get(1))
                    .copied()
                    .ok_or_else(|| invalid("Switch-label node has no case-chain target."))?;
                if let Some(node) = self.nodes.get_mut(&at) {
                    node.label = format!("case:{}", normalized.text);
                }
                at = self.resolve(next)?;
            }
        }

        let entry = self.resolve(0)?;
        let mut ids = HashMap::from([(entry, 0_usize)]);
        let mut pending = VecDeque::from([entry]);
        let mut graph = Vec::new();
        while let Some(at) = pending.pop_front() {
            let node = self
                .nodes
                .get(&at)
                .cloned()
                .ok_or_else(|| invalid("A reachable node is missing."))?;
            let mut targets = Vec::with_capacity(node.targets.len());
            for target in node.targets {
                let resolved = self.resolve(target)?;
                let id = if let Some(id) = ids.get(&resolved) {
                    *id
                } else {
                    let id = ids.len();
                    ids.insert(resolved, id);
                    pending.push_back(resolved);
                    id
                };
                targets.push(id.to_string());
            }
            graph.push(format!(
                "{{\"Label\":{},\"targets\":[{}]}}",
                json_string(&node.label),
                targets.join(",")
            ));
        }

        let unreachable = self
            .nodes
            .values()
            .filter(|node| !node.forward && !ids.contains_key(&node.start))
            .count();
        self.changed("unreachable-statements", unreachable);
        Ok(ComparedControlFlow {
            graph,
            normalizations: self.changes,
        })
    }

    /// Forward markers and jumps are removed. A cycle of jumps is retained as
    /// an explicit empty-loop node so it cannot become accidental fallthrough.
    fn resolve(&mut self, mut target: i32) -> Result<i32, ControlFlowComparisonError> {
        let mut visited = HashSet::new();
        loop {
            let node = self.nodes.get(&target).cloned().ok_or_else(|| {
                invalid("A control-flow edge does not address a statement boundary.")
            })?;
            if !node.forward {
                return Ok(target);
            }
            if !visited.insert(target) {
                self.nodes.insert(
                    target,
                    Node {
                        start: target,
                        label: "empty-loop".into(),
                        targets: vec![target],
                        forward: false,
                    },
                );
                return Ok(target);
            }
            target = *node
                .targets
                .first()
                .ok_or_else(|| invalid("A forwarding node has no target."))?;
            if node.targets.len() != 1 {
                return Err(invalid("A forwarding node has an invalid target count."));
            }
        }
    }

    fn expr(&mut self) -> Result<Expression, ControlFlowComparisonError> {
        self.depth += 1;
        if self.depth > 256 {
            self.depth -= 1;
            return Err(invalid("Expression nesting exceeds the comparison limit."));
        }
        let result = self.expression_core();
        self.depth -= 1;
        result
    }

    fn expression_core(&mut self) -> Result<Expression, ControlFlowComparisonError> {
        while self.position < self.code.len()
            && matches!(self.code[self.position].op, Op::Line | Op::Target)
        {
            self.position += 1;
        }
        if self.position >= self.code.len() {
            return Err(invalid("An expression ends unexpectedly."));
        }
        let instruction = self.code[self.position].clone();
        self.position += 1;
        let mut head = format!("{:?}", instruction.op);
        let mut children: Vec<String> = Vec::new();
        let mut end = instruction.rt_end;
        let mut number = None;
        let mut enumeration = None;
        let mut type_name = None;
        let mut skipped = None;
        let mut logic = None;
        let mut terms: Option<Vec<Expression>> = None;
        let mut conditional: Option<Vec<Expression>> = None;
        let mut storage_bits = 0;

        match instruction.op {
            Op::Nop => return Ok(Expression::empty(end)),
            Op::IntZero | Op::IntOne | Op::IntConst => {
                number = Some(match instruction.op {
                    Op::IntZero => 0,
                    Op::IntOne => 1,
                    _ => i64::from(arg(&instruction, 0)?),
                });
                head = format!("integer:{}", number.unwrap());
            }
            Op::ShortConst | Op::ByteConst => {
                number = Some(i64::from(arg(&instruction, 0)?));
                if instruction.op == Op::ByteConst {
                    storage_bits = 8;
                }
                head = format!("{head}:{}", arg(&instruction, 0)?);
            }
            Op::NameConst | Op::LocalVar | Op::ParamVar => {
                let name = self.name(arg(&instruction, 0)?)?.to_owned();
                head = format!("{head}:{name}");
                type_name = match instruction.op {
                    Op::LocalVar => self
                        .function
                        .locals
                        .iter()
                        .find(|property| property.name == name)
                        .map(|property| property.type_name.clone()),
                    Op::ParamVar => self
                        .function
                        .params
                        .iter()
                        .find(|property| property.name == name)
                        .map(|property| property.type_name.clone()),
                    _ => None,
                };
            }
            Op::ObjectVar | Op::BindableVar | Op::DefaultVar => {
                let name = self.name(arg(&instruction, 0)?)?.to_owned();
                let owner = arg(&instruction, 1)?;
                head = format!("{head}:{name}:{}", self.type_label(owner)?);
                type_name = self.property_type(owner, &name)?;
            }
            Op::StringConst => {
                head = format!(
                    "{head}:{}",
                    json_string(instruction.text.as_deref().unwrap_or(""))
                )
            }
            Op::FloatConst => head = format!("{head}:{:08X}", instruction.float.to_bits()),
            Op::This => type_name = Some(self.owner()),
            Op::TheGame => type_name = Some("CR4Game".into()),
            Op::ThePlayer => type_name = Some("CR4Player".into()),
            Op::TheCamera => type_name = Some("CCameraDirector".into()),
            Op::TheSound => type_name = Some("CScriptSoundSystem".into()),
            Op::TheDebug => type_name = Some("CDebugAttributesManager".into()),
            Op::TheTimer => type_name = Some("CTimerScriptKeyword".into()),
            Op::TheInput => type_name = Some("CInputManager".into()),
            Op::TheTelemetry => type_name = Some("CR4TelemetryScriptProxy".into()),
            Op::TheHud => type_name = Some("CR4Hud".into()),
            Op::Null | Op::BoolTrue | Op::BoolFalse => {}
            Op::Parent => {
                let owner = self.owner();
                let state_of = self
                    .function
                    .class
                    .as_deref()
                    .and_then(|name| {
                        self.blob
                            .classes
                            .iter()
                            .find(|class| class.name.as_str() == name)
                    })
                    .map(|class| class.state_of.as_str())
                    .filter(|value| !value.is_empty());
                type_name = self.context.machine(&owner).or(state_of).map(str::to_owned);
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            Op::Delete => {
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            Op::Assign => {
                let target = self.expr()?;
                let assigned = self.expr()?;
                let assigned = self.as_enum(assigned, target.type_name.as_deref())?;
                children.push(target.text);
                children.push(assigned.text);
                end = assigned.end;
            }
            Op::StructMember => {
                let name = self.name(arg(&instruction, 0)?)?.to_owned();
                let owner = arg(&instruction, 1)?;
                head = format!("{head}:{name}:{}", self.type_label(owner)?);
                type_name = self.property_type(owner, &name)?;
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            Op::Context => {
                let instance = self.expr()?;
                let previous = std::mem::replace(&mut self.receiver, instance.type_name.clone());
                let member = self.expr()?;
                self.receiver = previous;
                type_name = member.type_name.clone();
                children.push(instance.text);
                children.push(member.text);
                end = member.end;
                let expected = instruction
                    .rt
                    .checked_add(3)
                    .and_then(|value| value.checked_add(arg(&instruction, 0).ok()?))
                    .ok_or_else(|| invalid("Context expression boundary overflow."))?;
                boundary(expected, end)?;
            }
            Op::Skip => {
                let child = self.expr()?;
                end = child.end;
                boundary(instruction.jump_target(), end)?;
                children.push(child.text.clone());
                skipped = Some(Box::new(child));
            }
            Op::Conditional => {
                let test = self.expr()?;
                let when_true = self.expr()?;
                let first_boundary = instruction
                    .rt
                    .checked_add(3)
                    .and_then(|value| value.checked_add(arg(&instruction, 0).ok()?))
                    .ok_or_else(|| invalid("Conditional true-branch boundary overflow."))?;
                boundary(first_boundary, when_true.end)?;
                let when_false = self.expr()?;
                let second_boundary = instruction
                    .rt
                    .checked_add(5)
                    .and_then(|value| value.checked_add(arg(&instruction, 1).ok()?))
                    .ok_or_else(|| invalid("Conditional false-branch boundary overflow."))?;
                boundary(second_boundary, when_false.end)?;
                type_name = if when_true.type_name == when_false.type_name {
                    when_true.type_name.clone()
                } else {
                    None
                };
                end = when_false.end;
                children.extend([
                    test.text.clone(),
                    when_true.text.clone(),
                    when_false.text.clone(),
                ]);
                conditional = Some(vec![test, when_true, when_false]);
            }
            Op::Constructor => {
                let count = arg(&instruction, 0)?;
                let type_index = arg(&instruction, 1)?;
                if !(0..=256).contains(&count) {
                    return Err(invalid("Invalid constructor argument count."));
                }
                head = format!("{head}:{count}:{}", self.type_label(type_index)?);
                type_name = Some(self.raw_type(type_index)?.to_owned());
                for _ in 0..count {
                    let child = self.expr()?;
                    children.push(child.text);
                    end = child.end;
                }
            }
            Op::FinalFunc | Op::VirtualFunc | Op::VirtualParentFunc | Op::EntryFunc => {
                let function_ref = if instruction.op == Op::FinalFunc {
                    arg(&instruction, 2)?
                } else {
                    0
                };
                let mut method = if instruction.op == Op::FinalFunc && function_ref > 0 {
                    self.blob
                        .function_refs
                        .get(function_ref as usize - 1)
                        .map(|value| value.0.clone())
                        .ok_or_else(|| invalid("Invalid function reference."))?
                } else if instruction.op == Op::FinalFunc {
                    self.function.name.clone()
                } else {
                    let index = arg(
                        &instruction,
                        if instruction.op == Op::EntryFunc {
                            1
                        } else {
                            2
                        },
                    )?;
                    self.name(index)?.to_owned()
                };
                if method == "@self" {
                    method = self.function.name.clone();
                }
                let call_owner = if instruction.op == Op::FinalFunc && function_ref > 0 {
                    let owner_index = self.blob.function_refs[function_ref as usize - 1].1;
                    if owner_index >= 0 {
                        self.raw_type(owner_index)?.to_owned()
                    } else {
                        String::new()
                    }
                } else {
                    self.receiver.clone().unwrap_or_else(|| self.owner())
                };
                let signature = if instruction.op == Op::FinalFunc && function_ref < -1 {
                    None
                } else {
                    self.context.find(&call_owner, &method).cloned()
                };
                type_name = signature
                    .as_ref()
                    .and_then(|value| value.return_type.clone());
                self.receiver = None;
                let call_target = if instruction.op == Op::FinalFunc {
                    self.function_reference(function_ref)?
                } else {
                    method.clone()
                };
                head = format!("{head}:{call_target}");

                let mut arguments = Vec::new();
                while self.position < self.code.len() && self.code[self.position].op != Op::ParamEnd
                {
                    arguments.push(self.expr()?);
                }
                if self.position >= self.code.len() {
                    return Err(invalid("An argument list has no ParamEnd."));
                }
                end = self.code[self.position].rt_end;
                self.position += 1;
                let encoded_size = (arg(&instruction, 0)? as u16) as i32;
                let expected = instruction
                    .rt
                    .checked_add(3)
                    .and_then(|value| value.checked_add(encoded_size))
                    .ok_or_else(|| invalid("Function argument boundary overflow."))?;
                boundary(expected, end)?;

                if let Some(signature) = &signature {
                    for index in 0..arguments.len().min(signature.parameters.len()) {
                        arguments[index] = self.as_enum(
                            arguments[index].clone(),
                            Some(&signature.parameters[index]),
                        )?;
                    }
                }
                while arguments.last().is_some_and(|value| value.empty) {
                    arguments.pop();
                    self.changed("trailing-argument-placeholder", 1);
                }

                let neg_id = -operators::index_of("Neg_Int32") - 2;
                if instruction.op == Op::FinalFunc && function_ref == neg_id && arguments.len() == 1
                {
                    if let Some(integer) = arguments[0].number.filter(|value| {
                        *value >= i64::from(i32::MIN)
                            && *value <= i64::from(i32::MAX)
                            && *value != i64::from(i32::MIN)
                    }) {
                        let negated = -integer;
                        self.changed("negative-integer-constant", 1);
                        let mut value = Expression::new(
                            text("integer:".to_owned() + &negated.to_string(), &[]),
                            end,
                        );
                        value.number = Some(negated);
                        value.type_name = Some("Int32".into());
                        return Ok(value);
                    }
                }

                if instruction.op == Op::FinalFunc && arguments.len() == 2 {
                    if let Some(right) = arguments[1].skipped.as_deref() {
                        let logical = ["LogicAnd_Bool_Bool", "LogicOr_Bool_Bool"]
                            .into_iter()
                            .find(|name| function_ref == -operators::index_of(name) - 2);
                        if let Some(logical) = logical {
                            let mut grouped = if arguments[0].logic.as_deref() == Some(logical) {
                                arguments[0]
                                    .terms
                                    .clone()
                                    .unwrap_or_else(|| vec![arguments[0].clone()])
                            } else {
                                vec![arguments[0].clone()]
                            };
                            if right.logic.as_deref() == Some(logical) {
                                grouped.extend(
                                    right.terms.clone().unwrap_or_else(|| vec![right.clone()]),
                                );
                            } else {
                                grouped.push(right.clone());
                            }
                            logic = Some(logical.to_owned());
                            terms = Some(grouped.clone());
                            head = format!("short-circuit:{logical}");
                            arguments = grouped;
                            self.changed("short-circuit-grouping", 1);
                        }
                    }
                }
                children.extend(arguments.into_iter().map(|value| value.text));
            }
            Op::TestEqual | Op::TestNotEqual => {
                let type_index = arg(&instruction, 0)?;
                head = format!("{head}:{}", self.type_label(type_index)?);
                let left = self.expr()?;
                let right = self.expr()?;
                children.extend([left.text, right.text]);
                end = right.end;
            }
            Op::New => {
                let type_index = arg(&instruction, 0)?;
                head = format!("{head}:{}", self.type_label(type_index)?);
                type_name = Some(self.raw_type(type_index)?.to_owned());
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            Op::IntToEnum => {
                let type_index = arg(&instruction, 0)?;
                head = format!("{head}:{}", self.type_label(type_index)?);
                let operand = self.expr()?;
                end = operand.end;
                enumeration = Some(self.raw_type(type_index)?.to_owned());
                type_name = enumeration.clone();
                let mut operand = operand;
                operand.storage_bits = 0;
                let normalized = self.as_enum(operand, enumeration.as_deref())?;
                if normalized.enum_type == enumeration {
                    return Ok(normalized);
                }
                children.push(normalized.text);
            }
            Op::EnumToInt => {
                let type_index = arg(&instruction, 0)?;
                head = format!("{head}:{}", self.type_label(type_index)?);
                let converted = self.expr()?;
                end = converted.end;
                let enum_name = self.raw_type(type_index)?.to_owned();
                let converted_number = if let Some(value) = converted.number {
                    Some(self.decode_enum_constant(&enum_name, value, converted.storage_bits)?)
                } else {
                    None
                };
                if let Some(constant) = converted_number {
                    if self.known_enum_value(&enum_name, constant)?
                        && converted
                            .enum_type
                            .as_deref()
                            .map_or(true, |value| value == enum_name)
                    {
                        number = Some(constant);
                        head = format!("integer:{constant}");
                        self.changed("enum-constant-conversion", 1);
                    } else {
                        children.push(converted.text);
                    }
                } else {
                    children.push(converted.text);
                }
            }
            Op::DynamicCast => {
                let type_index = arg(&instruction, 0)?;
                type_name = Some(self.raw_type(type_index)?.to_owned());
                head = format!("{head}:{}", self.type_label(type_index)?);
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            Op::EnumToString => {
                let type_index = arg(&instruction, 0)?;
                head = format!("{head}:{}", self.type_label(type_index)?);
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            op if (Op::BoolToByte as u8..=Op::ObjectToString as u8).contains(&(op as u8)) => {
                let child = self.expr()?;
                children.push(child.text);
                end = child.end;
            }
            op if (Op::ArrayClear as u8..=Op::ArrayElement as u8).contains(&(op as u8)) => {
                let type_index = arg(&instruction, 0)?;
                let container = self.raw_type(type_index)?.to_owned();
                head = format!("{head}:{}", self.type_label(type_index)?);
                let array = self.expr()?;
                children.push(array.text);
                end = array.end;
                let element = array_element_type(&container);
                if !matches!(
                    op,
                    Op::ArrayClear | Op::ArraySize | Op::ArrayPopBack | Op::ArrayLast
                ) {
                    let argument = self.expr()?;
                    end = argument.end;
                    let convert = matches!(
                        op,
                        Op::ArrayFindFirst
                            | Op::ArrayFindFirstFast
                            | Op::ArrayFindLast
                            | Op::ArrayFindLastFast
                            | Op::ArrayContains
                            | Op::ArrayContainsFast
                            | Op::ArrayPushBack
                            | Op::ArrayRemove
                            | Op::ArrayRemoveFast
                    );
                    children.push(if convert {
                        self.as_enum(argument, element)?.text
                    } else {
                        argument.text
                    });
                }
                if op == Op::ArrayInsert {
                    let inserted = self.expr()?;
                    end = inserted.end;
                    children.push(self.as_enum(inserted, element)?.text);
                }
                if matches!(op, Op::ArrayLast | Op::ArrayElement) {
                    type_name = element.map(str::to_owned);
                }
            }
            op if (Op::StaticArraySize as u8..=Op::StaticArrayElement as u8)
                .contains(&(op as u8)) =>
            {
                let array = self.expr()?;
                end = array.end;
                let element = array.type_name.as_deref().and_then(array_element_type);
                children.push(array.text);
                if !matches!(op, Op::StaticArraySize | Op::StaticArrayLast) {
                    let argument = self.expr()?;
                    end = argument.end;
                    children.push(if op != Op::StaticArrayElement {
                        self.as_enum(argument, element)?.text
                    } else {
                        argument.text
                    });
                }
                if matches!(op, Op::StaticArrayLast | Op::StaticArrayElement) {
                    type_name = element.map(str::to_owned);
                }
            }
            op @ (Op::MapClear
            | Op::MapSize
            | Op::MapContains
            | Op::MapErase
            | Op::MapElement
            | Op::MapKey
            | Op::MapTryGet) => {
                let type_index = arg(&instruction, 0)?;
                let map_type = self.raw_type(type_index)?.to_owned();
                head = format!("{head}:{}", self.type_label(type_index)?);
                let map_value = self.expr()?;
                end = map_value.end;
                children.push(map_value.text);
                let (key_type, value_type) = map_types(&map_type)?;
                if !matches!(op, Op::MapClear | Op::MapSize) {
                    let key = self.expr()?;
                    end = key.end;
                    children.push(if op != Op::MapKey {
                        self.as_enum(key, Some(&key_type))?.text
                    } else {
                        key.text
                    });
                }
                if op == Op::MapTryGet {
                    let output = self.expr()?;
                    end = output.end;
                    children.push(output.text);
                }
                type_name = match op {
                    Op::MapElement => Some(value_type),
                    Op::MapKey => Some(key_type),
                    _ => None,
                };
            }
            _ => {
                return Err(invalid(&format!(
                    "Unqualified expression opcode: {:?}",
                    instruction.op
                )))
            }
        }

        Ok(Expression {
            text: text(head, &children),
            end,
            empty: false,
            number,
            enum_type: enumeration,
            type_name,
            skipped,
            logic,
            terms,
            conditional,
            storage_bits,
        })
    }

    fn as_enum(
        &mut self,
        mut expression: Expression,
        expected: Option<&str>,
    ) -> Result<Expression, ControlFlowComparisonError> {
        let Some(enum_type) = expected else {
            return Ok(expression);
        };
        if expression
            .enum_type
            .as_deref()
            .is_some_and(|value| value != enum_type)
        {
            return Ok(expression);
        }
        if let Some(parts) = expression
            .conditional
            .clone()
            .filter(|parts| parts.len() == 3)
        {
            let first = self.as_enum(parts[1].clone(), Some(enum_type))?;
            let second = self.as_enum(parts[2].clone(), Some(enum_type))?;
            if first.number.is_none()
                || second.number.is_none()
                || first.enum_type.as_deref() != Some(enum_type)
                || second.enum_type.as_deref() != Some(enum_type)
            {
                return Ok(expression);
            }
            self.changed("typed-enum-conditional", 1);
            let children = vec![
                parts[0].text.clone(),
                first.text.clone(),
                second.text.clone(),
            ];
            expression.text = text("Conditional".into(), &children);
            expression.enum_type = Some(enum_type.to_owned());
            expression.type_name = Some(enum_type.to_owned());
            expression.conditional = Some(vec![parts[0].clone(), first, second]);
            return Ok(expression);
        }
        let Some(encoded) = expression.number else {
            return Ok(expression);
        };
        let number = self.decode_enum_constant(enum_type, encoded, expression.storage_bits)?;
        if !self.known_enum_value(enum_type, number)? {
            return Ok(expression);
        }
        self.changed("typed-enum-constant", 1);
        expression.text = text(format!("enum:{enum_type}:{number}"), &[]);
        expression.number = Some(number);
        expression.enum_type = Some(enum_type.to_owned());
        expression.type_name = Some(enum_type.to_owned());
        expression.storage_bits = 0;
        Ok(expression)
    }

    fn property_type(
        &self,
        owner_index: i32,
        name: &str,
    ) -> Result<Option<String>, ControlFlowComparisonError> {
        let owner = self.raw_type(owner_index)?;
        if let Some(class) = self.blob.classes.iter().find(|value| value.name == owner) {
            if let Some(property) = class.properties.iter().find(|value| value.name == name) {
                return Ok(Some(property.type_name.clone()));
            }
        }
        if let Some(structure) = self.blob.structs.iter().find(|value| value.name == owner) {
            if let Some(property) = structure.properties.iter().find(|value| value.name == name) {
                return Ok(Some(property.type_name.clone()));
            }
        }
        if let Some((_, _, type_index)) =
            self.blob
                .imported_properties
                .iter()
                .find(|(property_name, owner_type, _)| {
                    *owner_type == owner_index && property_name.as_str() == name
                })
        {
            return Ok(Some(self.raw_type(*type_index)?.to_owned()));
        }
        if let Some(field) = self
            .blob
            .added_fields
            .iter()
            .find(|value| value.owner == owner && value.name == name)
        {
            return Ok(Some(field.type_name.clone()));
        }
        Ok(self.context.field(owner, name).map(str::to_owned))
    }

    fn known_enum_value(
        &mut self,
        enum_type: &str,
        number: i64,
    ) -> Result<bool, ControlFlowComparisonError> {
        if self.enums.is_none() {
            self.enums = Some(EnumResolver::new(
                self.blob,
                self.context.enum_values.clone(),
            )?);
        }
        Ok(self
            .enums
            .as_ref()
            .expect("enum resolver initialized")
            .find(enum_type, number)?
            .is_some())
    }

    fn decode_enum_constant(
        &mut self,
        enum_type: &str,
        number: i64,
        storage_bits: i32,
    ) -> Result<i64, ControlFlowComparisonError> {
        if self.enums.is_none() {
            self.enums = Some(EnumResolver::new(
                self.blob,
                self.context.enum_values.clone(),
            )?);
        }
        Ok(self
            .enums
            .as_ref()
            .expect("enum resolver initialized")
            .decode_constant(enum_type, number, storage_bits))
    }

    fn raw_type(&self, index: i32) -> Result<&str, ControlFlowComparisonError> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.blob.types.get(index))
            .map(|value| value.0.as_str())
            .ok_or_else(|| invalid("Invalid type reference."))
    }

    fn type_label(&self, index: i32) -> Result<String, ControlFlowComparisonError> {
        let (name, kind) = usize::try_from(index)
            .ok()
            .and_then(|index| self.blob.types.get(index))
            .ok_or_else(|| invalid("Invalid type reference."))?;
        let corrected = self
            .type_corrections
            .and_then(|values| values.get(name))
            .unwrap_or(name);
        Ok(format!("{corrected}#{kind}"))
    }

    fn name(&self, index: i32) -> Result<&str, ControlFlowComparisonError> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.blob.names.get(index))
            .map(String::as_str)
            .ok_or_else(|| invalid("Invalid name reference."))
    }

    fn function_reference(&self, index: i32) -> Result<String, ControlFlowComparisonError> {
        if index <= 0 {
            return Ok(index.to_string());
        }
        let (name, owner_type) = self
            .blob
            .function_refs
            .get(index as usize - 1)
            .ok_or_else(|| invalid("Invalid function reference."))?;
        let owner = if *owner_type < 0 {
            "global".to_owned()
        } else {
            self.type_label(*owner_type)?
        };
        Ok(format!("{owner}.{name}"))
    }

    fn changed(&mut self, name: &str, count: usize) {
        if count == 0 {
            return;
        }
        if let Some((_, value)) = self
            .changes
            .iter_mut()
            .find(|(candidate, _)| candidate.as_str() == name)
        {
            *value += count;
        } else {
            self.changes.push((name.to_owned(), count));
        }
    }
}

fn arg(instruction: &Instruction, index: usize) -> Result<i32, ControlFlowComparisonError> {
    instruction.args.get(index).copied().ok_or_else(|| {
        invalid(&format!(
            "Missing operand {index} for {:?}.",
            instruction.op
        ))
    })
}

fn boundary(expected: i32, actual: i32) -> Result<(), ControlFlowComparisonError> {
    if expected != actual {
        return Err(invalid(&format!(
            "An expression skip does not match its parsed boundary: {expected} != {actual}"
        )));
    }
    Ok(())
}

fn array_element_type(type_name: &str) -> Option<&str> {
    type_name
        .strip_prefix("array:")
        .and_then(|value| value.splitn(3, ',').nth(2))
}

/// Parse nested `map:2,0,key,value` metadata without splitting inside nested containers.
fn map_types(type_name: &str) -> Result<(String, String), ControlFlowComparisonError> {
    let parts: Vec<&str> = type_name.split(',').collect();
    if !type_name.starts_with("map:") || parts.len() < 4 || parts[1] != "0" {
        return Err(invalid("Invalid map type."));
    }
    fn read(
        parts: &[&str],
        at: &mut usize,
        depth: usize,
    ) -> Result<String, ControlFlowComparisonError> {
        if depth > 64 || *at >= parts.len() {
            return Err(invalid("Invalid nested map type."));
        }
        let start = *at;
        let part = parts[*at];
        *at += 1;
        if part.starts_with("map:") || part.starts_with("array:") {
            if *at >= parts.len() || parts[*at] != "0" {
                return Err(invalid("Invalid container type metadata."));
            }
            *at += 1;
            read(parts, at, depth + 1)?;
            if part.starts_with("map:") {
                read(parts, at, depth + 1)?;
            }
        }
        Ok(parts[start..*at].join(","))
    }
    let mut at = 2;
    let key = read(&parts, &mut at, 0)?;
    let value = read(&parts, &mut at, 0)?;
    if at != parts.len() {
        return Err(invalid("Trailing map type metadata."));
    }
    Ok((key, value))
}

/// Length-prefix the expression tree. C# `string.Length` counts UTF-16 code units.
fn text(head: String, children: &[String]) -> String {
    let head_length = head.encode_utf16().count();
    let child_text = children
        .iter()
        .map(|child| format!("{}:{}", child.encode_utf16().count(), child))
        .collect::<String>();
    format!("{head_length}:{head}:{}[{child_text}]", children.len())
}

/// Match System.Text.Json's default JavaScriptEncoder escaping for strings.
fn json_string(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for character in value.chars() {
        match character {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\u{0008}' => result.push_str("\\b"),
            '\u{000C}' => result.push_str("\\f"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '<' => result.push_str("\\u003C"),
            '>' => result.push_str("\\u003E"),
            '&' => result.push_str("\\u0026"),
            '\'' => result.push_str("\\u0027"),
            value if (value as u32) <= 0x1F || (value as u32) >= 0x7F => {
                let scalar = value as u32;
                if scalar <= 0xFFFF {
                    result.push_str(&format!("\\u{scalar:04X}"));
                } else {
                    let scalar = scalar - 0x1_0000;
                    let high = 0xD800 + (scalar >> 10);
                    let low = 0xDC00 + (scalar & 0x3FF);
                    result.push_str(&format!("\\u{high:04X}\\u{low:04X}"));
                }
            }
            value => result.push(value),
        }
    }
    result.push('"');
    result
}

fn invalid(message: &str) -> ControlFlowComparisonError {
    ControlFlowComparisonError(message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_blob::{FunctionKind, ScriptEnum};

    fn function(code: Vec<u8>, runtime_size: i32) -> ScriptFunction {
        ScriptFunction {
            name: "Run".into(),
            owner: "C".into(),
            flags: 0,
            returns: Vec::new(),
            params: Vec::new(),
            locals: Vec::new(),
            runtime_size,
            code,
            kind: FunctionKind::Method,
            class: Some("C".into()),
        }
    }

    #[test]
    fn return_graph_uses_canonical_expression_text() {
        let blob = ScriptBlob::default();
        let function = function(vec![Op::Return as u8, Op::IntOne as u8], 2);
        let compared = ControlFlowComparison::read(&blob, &function).unwrap();
        assert_eq!(
            compared.graph,
            vec!["{\"Label\":\"return:9:integer:1:0[]\",\"targets\":[]}"]
        );
        assert_eq!(
            compared.normalizations,
            vec![("unreachable-statements".into(), 1)]
        );
    }

    #[test]
    fn jump_forwarding_does_not_change_the_graph() {
        let blob = ScriptBlob::default();
        let plain = function(vec![Op::Return as u8, Op::IntOne as u8], 2);
        let jumped = function(
            vec![Op::Jump as u8, 0, 0, Op::Return as u8, Op::IntOne as u8],
            5,
        );
        let left = ControlFlowComparison::read(&blob, &plain).unwrap();
        let right = ControlFlowComparison::read(&blob, &jumped).unwrap();
        assert_eq!(left.graph, right.graph);
        assert!(right
            .normalizations
            .contains(&("jump-forwarding".into(), 1)));
    }

    #[test]
    fn conditional_graph_numbers_reachable_nodes_in_breadth_first_order() {
        let blob = ScriptBlob::default();
        let code = vec![
            Op::JumpIfFalse as u8,
            6,
            0,
            Op::BoolTrue as u8,
            Op::Return as u8,
            Op::IntOne as u8,
            Op::Jump as u8,
            0,
            0,
            Op::Return as u8,
            Op::IntZero as u8,
        ];
        let function = function(code, 11);
        let compared = ControlFlowComparison::read(&blob, &function).unwrap();
        assert_eq!(compared.graph.len(), 3);
        assert!(compared.graph[0].contains("\"targets\":[1,2]"));
        assert!(compared.graph[1].contains("return:9:integer:1"));
        assert!(compared.graph[2].contains("return:9:integer:0"));
    }

    #[test]
    fn typed_enum_constants_are_normalized_using_enum_metadata() {
        let mut blob = ScriptBlob::default();
        blob.types.push(("E".into(), 5));
        blob.enums.push(ScriptEnum {
            name: "E".into(),
            members: vec![("One".into(), 1)],
        });
        let function = function(
            vec![Op::Return as u8, Op::IntToEnum as u8, 0, Op::IntOne as u8],
            11,
        );
        let compared = ControlFlowComparison::read(&blob, &function).unwrap();
        assert!(compared.graph[0].contains("enum:E:1"));
        assert!(compared
            .normalizations
            .contains(&("typed-enum-constant".into(), 1)));
    }

    #[test]
    fn imported_functions_compare_by_native_identity() {
        let blob = ScriptBlob::default();
        let mut function = function(vec![Op::Nop as u8], 1);
        function.flags = 1;
        let compared = ControlFlowComparison::read(&blob, &function).unwrap();
        assert_eq!(compared.graph, vec!["native:C:Method:Run()"]);
        assert_eq!(
            compared.normalizations,
            vec![("nonexecutable-import-payload".into(), 1)]
        );
    }

    #[test]
    fn nested_map_type_metadata_is_split_at_container_boundaries() {
        assert_eq!(
            map_types("map:2,0,array:2,0,Int32,map:2,0,String,Int32").unwrap(),
            ("array:2,0,Int32".into(), "map:2,0,String,Int32".into())
        );
    }

    #[test]
    fn declaration_context_prefers_script_fields_and_resolves_inheritance() {
        use crate::ast::{
            ClassDecl, FieldDecl, FieldSpecifiers, FunctionDecl, FunctionSpecifiers, Param,
            Visibility,
        };

        let base_field = FieldDecl {
            names: vec!["Value".into()],
            type_ref: TypeRef::new("Int32"),
            specifiers: FieldSpecifiers {
                visibility: Visibility::Public,
                ..FieldSpecifiers::default()
            },
            annotation: None,
            initializer: None,
            line: 1,
            is_binding: false,
            binding: None,
        };
        let method = FunctionDecl {
            name: "ReadValue".into(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![Param {
                name: "fallback".into(),
                type_ref: TypeRef::new("String"),
                is_out: false,
                is_optional: false,
            }],
            return_type: Some(TypeRef::new("Int32")),
            body: None,
            annotation: None,
            compiled_flags: None,
            line: 2,
            uses_wrapped_method: false,
        };
        let base = ClassDecl {
            name: "Base".into(),
            fields: vec![base_field],
            methods: vec![method],
            ..ClassDecl::default()
        };
        let child = ClassDecl {
            name: "Child".into(),
            parent: Some("Base".into()),
            ..ClassDecl::default()
        };
        let source = SourceFile::new(
            "context.ws",
            vec![Item::ClassItem(base), Item::ClassItem(child)],
        );
        let context = ControlFlowContext::from_declarations(&[source]).unwrap();

        assert_eq!(context.field("handle:Child", "Value"), Some("Int32"));
        let signature = context.find("Child", "ReadValue").unwrap();
        assert_eq!(signature.parameters, vec!["String"]);
        assert_eq!(signature.return_type.as_deref(), Some("Int32"));
    }

    #[test]
    fn graph_json_uses_system_text_json_escaping() {
        assert_eq!(json_string("é<&>"), "\"\\u00E9\\u003C\\u0026\\u003E\"");
    }

    #[test]
    fn expression_text_length_uses_utf16_code_units() {
        assert_eq!(text("😀".into(), &[]), "2:😀:0[]");
    }
}
