//! Native `.rsblob` assembly ported from `Standalone/Assembler.cs`.
//!
//! This module deliberately mirrors the C# section order, declaration planning,
//! class ordering, table first-use order, flags and binary writer layout. The
//! original C# assembler remains the compatibility reference for differential
//! fixture testing.

use crate::ast::{
    AnnotationKind, ClassDecl, EnumDecl, FieldDecl, FunctionDecl, Item, SourceFile, Visibility,
};
use crate::codegen::{CompiledBody, FunctionCompileError, FunctionCompiler, Wrap, WrapKind};
use crate::compile_problem::CompileProblem;
use crate::compiler::PreparedCompilation;
use crate::default_values::DefaultValues;
use crate::emit::{BlobWriter, Emit};
use crate::script_blob::{ScriptDefault, ScriptDefaultNode};
use crate::symbols::{CompileException, Symbols, Ty, TyKind};
use crate::tables::Tables;
use std::collections::HashMap;

const IMPLICIT_ENUM_VALUE: i32 = 0x7fff_ffff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledBlob {
    pub bytes: Vec<u8>,
    /// Warnings are deferred until assembly has completed, matching the CLI's
    /// post-assembly W001 emission path.
    pub warnings: Vec<CompileProblem>,
}

/// Compilation errors and deferred warnings are kept separate, as in the C#
/// `CompileFailedException.Problems` plus the assembler's warning output list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyFailure {
    pub problems: Vec<CompileProblem>,
    pub warnings: Vec<CompileProblem>,
}

#[derive(Debug, Clone)]
struct PropDef {
    name: i32,
    hint: String,
    flags: i32,
    ty: i32,
    class: i32,
    binding: i32,
}

#[derive(Debug, Clone)]
struct FuncDef {
    name: i32,
    override_class: i32,
    flags: i32,
    returns: Option<PropDef>,
    params: Vec<PropDef>,
    locals: Vec<PropDef>,
    code: Vec<u8>,
}

#[derive(Debug, Clone)]
struct DefaultDef {
    name: i32,
    value_name: i32,
    value: String,
    children: Vec<ScriptDefaultNode>,
}

#[derive(Debug, Clone)]
struct FunctionPlan {
    decl: FunctionDecl,
    label: String,
    file: String,
    override_class: String,
    flags: i32,
    this_class: Option<String>,
    wrap: Wrap,
    compiled: Option<CompiledBody>,
}

#[derive(Debug, Clone)]
struct ClassPlan {
    decl: ClassDecl,
    file: String,
    methods: Vec<FunctionPlan>,
}

#[derive(Debug, Default)]
struct FreePlans {
    global: Vec<FunctionPlan>,
    replace_global: Vec<FunctionPlan>,
    replace_class: Vec<FunctionPlan>,
    add: Vec<FunctionPlan>,
    wrap: Vec<FunctionPlan>,
}

/// Stateless entry point for compiling a prepared source tree to `.rsblob`.
pub struct Assembler;

impl Assembler {
    /// Assemble a semantic-preparation result. This is the intended entry point
    /// for the CLI and egui engine.
    pub fn assemble_prepared(
        prepared: &PreparedCompilation,
    ) -> Result<AssembledBlob, AssemblyFailure> {
        Self::assemble(
            &prepared.symbols,
            &prepared.project,
            prepared.warnings.clone(),
        )
    }

    /// Assemble declarations using an already prepared symbol environment.
    ///
    /// The returned bytes use the same container header, declaration sections,
    /// imported reference tables and trailing name-table pointer as C#.
    pub fn assemble(
        symbols: &Symbols,
        mod_files: &[SourceFile],
        warnings: Vec<CompileProblem>,
    ) -> Result<AssembledBlob, AssemblyFailure> {
        AssemblerRun {
            symbols,
            tables: Tables::default(),
            problems: Vec::new(),
            warnings,
        }
        .run(mod_files)
    }
}

struct AssemblerRun<'a> {
    symbols: &'a Symbols,
    tables: Tables,
    problems: Vec<CompileProblem>,
    warnings: Vec<CompileProblem>,
}

impl<'a> AssemblerRun<'a> {
    fn run(mut self, mod_files: &[SourceFile]) -> Result<AssembledBlob, AssemblyFailure> {
        // Keep the original file/item traversal order. It affects both emitted
        // declaration order and first-use string/import table indices.
        let items: Vec<(String, Item)> = mod_files
            .iter()
            .flat_map(|file| {
                file.items
                    .iter()
                    .cloned()
                    .map(|item| (file.path.clone(), item))
            })
            .collect();

        let enums: Vec<EnumDecl> = items
            .iter()
            .filter_map(|(_, item)| match item {
                Item::EnumItem(decl) => Some(decl.clone()),
                _ => None,
            })
            .collect();
        let structs: Vec<(String, ClassDecl)> = items
            .iter()
            .filter_map(|(file, item)| match item {
                Item::ClassItem(decl) if decl.is_struct => Some((file.clone(), decl.clone())),
                _ => None,
            })
            .collect();
        let classes: Vec<(String, ClassDecl)> = items
            .iter()
            .filter_map(|(file, item)| match item {
                Item::ClassItem(decl) if !decl.is_struct => Some((file.clone(), decl.clone())),
                _ => None,
            })
            .collect();
        let plain: Vec<(String, ClassDecl)> = classes
            .iter()
            .filter(|(_, decl)| decl.state_machine_of.is_none())
            .cloned()
            .collect();
        let states: Vec<(String, ClassDecl)> = classes
            .iter()
            .filter(|(_, decl)| decl.state_machine_of.is_some())
            .cloned()
            .collect();

        let mut class_plans: Vec<ClassPlan> = self
            .class_order(plain)
            .into_iter()
            .chain(self.class_order(states))
            .map(|(file, decl)| ClassPlan {
                methods: self.method_plans(&file, &decl),
                decl,
                file,
            })
            .collect();

        let mut free = FreePlans::default();
        for (file, item) in &items {
            if let Item::FunctionItem(function) = item {
                if let Err(error) = self.plan_free(file, function, &mut free) {
                    self.problem(
                        Some(file.as_str()),
                        error.line,
                        format!("function {}: {}", function.name, error.message),
                    );
                }
            }
        }

        let fields: Vec<(String, FieldDecl)> = items
            .iter()
            .filter_map(|(file, item)| match item {
                Item::FieldItem(field) => Some((file.clone(), field.clone())),
                _ => None,
            })
            .collect();

        // This exact sequence is observable through first-use string and import
        // table indices and matches the C# Assembler.Run plan concatenation.
        for plan in &mut free.global {
            self.compile(plan);
        }
        for class in &mut class_plans {
            for plan in &mut class.methods {
                self.compile(plan);
            }
        }
        for plan in &mut free.replace_global {
            self.compile(plan);
        }
        for plan in &mut free.replace_class {
            self.compile(plan);
        }
        for plan in &mut free.add {
            self.compile(plan);
        }
        for plan in &mut free.wrap {
            self.compile(plan);
        }

        let enum_defs: Vec<(i32, Vec<(i32, i32)>)> = enums
            .iter()
            .map(|decl| self.enum_definition(decl))
            .collect();

        let mut struct_defs = Vec::new();
        for (file, decl) in &structs {
            match self.struct_definition(decl) {
                Ok(definition) => struct_defs.push(definition),
                Err(error) => self.problem(
                    Some(file.as_str()),
                    error.line,
                    format!("{}: {}", decl.name, error.message),
                ),
            }
        }

        let mut class_defs = Vec::new();
        for plan in &class_plans {
            match self.class_definition(plan) {
                Ok(bytes) => class_defs.push(bytes),
                Err(error) => self.problem(
                    Some(plan.file.as_str()),
                    error.line,
                    format!("{}: {}", plan.decl.name, error.message),
                ),
            }
        }

        let global = self.function_definitions(&free.global);
        let replace_global = self.function_definitions(&free.replace_global);
        let replace_class = self.function_definitions(&free.replace_class);
        let add = self.function_definitions(&free.add);
        let wrap = self.function_definitions(&free.wrap);

        let mut added_fields = Vec::new();
        for (file, field) in &fields {
            let Some(class_name) = field
                .annotation
                .as_ref()
                .and_then(|annotation| annotation.class.as_deref())
            else {
                self.problem(
                    Some(file.as_str()),
                    0,
                    "a var outside a class needs @addField(Class)",
                );
                continue;
            };
            for name in &field.names {
                match self.class_property(field, name, class_name) {
                    Ok(property) => added_fields.push(property),
                    Err(error) => self.problem(Some(file.as_str()), error.line, error.message),
                }
            }
        }

        if !self.problems.is_empty() {
            return Err(AssemblyFailure {
                problems: self.problems,
                warnings: self.warnings,
            });
        }

        let mut writer = BlobWriter::new();
        writer.u32(1); // format version
        writer.string("x64");
        writer.string("1048625");
        writer.u32(0x7ea5_4400);
        writer.u32(0x045e_e5ed);
        writer.string("Release");

        write_array(&mut writer, &enum_defs, write_enum);
        write_array(&mut writer, &struct_defs, |out, value| {
            self.write_struct(out, value)
        });
        writer.compressed(class_defs.len() as i32);
        for bytes in &class_defs {
            writer.bytes(bytes);
        }
        write_array(&mut writer, &global, write_function);
        write_array(&mut writer, &replace_global, write_function);
        write_array(&mut writer, &replace_class, write_function);
        write_array(&mut writer, &add, write_function);
        write_array(&mut writer, &wrap, write_function);
        write_array(&mut writer, &added_fields, write_property);

        write_array(&mut writer, &self.tables.import_types, |out, item| {
            out.compressed(item.0);
            out.compressed(item.1);
        });
        writer.compressed(0); // C# emits no imported-property table.
        write_array(&mut writer, &self.tables.import_functions, |out, item| {
            out.compressed(item.0);
            out.compressed(item.1);
        });

        let table_offset = writer.len();
        writer.u32(self.tables.strings.len() as u32);
        for value in &self.tables.strings {
            writer.string(value);
        }
        writer.u32(table_offset as u32);

        Ok(AssembledBlob {
            bytes: writer.into_bytes(),
            warnings: self.warnings,
        })
    }

    fn problem(&mut self, file: Option<&str>, line: i32, text: impl Into<String>) {
        self.problems
            .push(CompileProblem::new(file.map(str::to_owned), line, text));
    }

    /// REDkit class order: roots, native-base groups, then descendants.
    fn class_order(&self, classes: Vec<(String, ClassDecl)>) -> Vec<(String, ClassDecl)> {
        let mut keys = HashMap::<String, usize>::new();
        for (index, (_, declaration)) in classes.iter().enumerate() {
            keys.entry(Symbols::class_key(declaration)).or_insert(index);
        }

        let parent_key = |declaration: &ClassDecl| -> Option<String> {
            if declaration.parent.is_none() {
                return None;
            }
            if declaration.state_machine_of.is_some() {
                self.symbols
                    .classes
                    .get(&Symbols::class_key(declaration))
                    .and_then(|info| info.parent.clone())
            } else {
                declaration.parent.clone()
            }
        };
        let parent_of = |declaration: &ClassDecl| -> Option<usize> {
            parent_key(declaration).and_then(|key| keys.get(&key).copied())
        };

        let group_of = |mut index: usize| -> i64 {
            for _ in 0..64 {
                if let Some(parent) = parent_of(&classes[index].1) {
                    if parent != index {
                        index = parent;
                        continue;
                    }
                }
                let Some(outside_parent) = parent_key(&classes[index].1) else {
                    return -1;
                };
                return self
                    .symbols
                    .classes
                    .get(&outside_parent)
                    .map(|info| info.rank as i64)
                    .unwrap_or(i64::MAX);
            }
            i64::MAX
        };

        let mut children = vec![Vec::<usize>::new(); classes.len()];
        let mut roots = Vec::new();
        for (index, (_, declaration)) in classes.iter().enumerate() {
            if let Some(parent) = parent_of(declaration).filter(|parent| *parent != index) {
                children[parent].push(index);
            } else {
                roots.push(index);
            }
        }
        roots.sort_by_key(|index| (group_of(*index), *index));

        let mut order = Vec::with_capacity(classes.len());
        let mut stack: Vec<usize> = roots.into_iter().rev().collect();
        while let Some(index) = stack.pop() {
            order.push(classes[index].clone());
            for child in children[index].iter().rev() {
                stack.push(*child);
            }
        }
        order
    }

    fn method_plans(&self, file: &str, declaration: &ClassDecl) -> Vec<FunctionPlan> {
        let class_key = Symbols::class_key(declaration);
        declaration
            .methods
            .iter()
            .map(|method| FunctionPlan {
                decl: method.clone(),
                label: format!("{}::{}", declaration.name, method.name),
                file: file.to_owned(),
                override_class: String::new(),
                flags: visibility_function_flags(method.specifiers.visibility)
                    | kind_flags(&method.specifiers)
                    | (if method.body.is_none() { 0x200 } else { 0 }),
                this_class: Some(class_key.clone()),
                wrap: Wrap::default(),
                compiled: None,
            })
            .collect()
    }

    fn plan_free(
        &self,
        file: &str,
        declaration: &FunctionDecl,
        plans: &mut FreePlans,
    ) -> Result<(), CompileException> {
        let plan = |flags: i32, class: Option<String>, wrap: Wrap| FunctionPlan {
            decl: declaration.clone(),
            label: format!("function {}", declaration.name),
            file: file.to_owned(),
            override_class: class.clone().unwrap_or_default(),
            flags: declaration.compiled_flags.unwrap_or(flags),
            this_class: class,
            wrap,
            compiled: None,
        };

        let Some(annotation) = &declaration.annotation else {
            plans.global.push(plan(
                0x2 | (if declaration.specifiers.is_exec {
                    0x100
                } else {
                    0
                }) | (if declaration.body.is_none() { 0x200 } else { 0 })
                    | kind_flags(&declaration.specifiers),
                None,
                Wrap::default(),
            ));
            return Ok(());
        };

        match (annotation.kind, annotation.class.as_deref()) {
            (AnnotationKind::AddMethod, Some(class)) => {
                plans.add.push(plan(
                    0x80000
                        | visibility_function_flags(declaration.specifiers.visibility)
                        | kind_flags(&declaration.specifiers)
                        | (if declaration.body.is_none() { 0x200 } else { 0 }),
                    Some(class.to_owned()),
                    Wrap::default(),
                ));
            }
            (AnnotationKind::WrapMethod, Some(class)) => {
                let target = self
                    .symbols
                    .find_method(class, &declaration.name)
                    .cloned()
                    .ok_or_else(|| {
                        CompileException::new(format!(
                            "@wrapMethod target {}.{} not found",
                            class, declaration.name
                        ))
                    })?;
                plans.wrap.push(plan(
                    0x100000 | 0x10000 | event_timer_entry_flags(&target.specifiers),
                    Some(class.to_owned()),
                    Wrap {
                        kind: WrapKind::Class,
                        target: Some(target),
                    },
                ));
            }
            (AnnotationKind::WrapMethod, None) => {
                let target = self
                    .symbols
                    .functions
                    .get(&declaration.name)
                    .cloned()
                    .ok_or_else(|| {
                        CompileException::new(format!(
                            "@wrapMethod target {} not found",
                            declaration.name
                        ))
                    })?;
                plans.wrap.push(plan(
                    0x100000 | 0x2,
                    None,
                    Wrap {
                        kind: WrapKind::Global,
                        target: Some(target),
                    },
                ));
            }
            (AnnotationKind::ReplaceMethod, Some(class)) => {
                // Event replacements inherit the target's implicit Boolean return.
                let target = self.symbols.find_method(class, &declaration.name).cloned();
                let wrap = if target
                    .as_ref()
                    .is_some_and(|function| function.specifiers.is_event)
                {
                    Wrap {
                        kind: WrapKind::None,
                        target,
                    }
                } else {
                    Wrap::default()
                };
                plans
                    .replace_class
                    .push(plan(0x40000 | 0x10000, Some(class.to_owned()), wrap));
            }
            (AnnotationKind::ReplaceMethod, None) => {
                plans
                    .replace_global
                    .push(plan(0x40000 | 0x2, None, Wrap::default()));
            }
            _ => {
                return Err(CompileException::new(format!(
                    "unsupported annotation {:?}",
                    annotation.kind
                )));
            }
        }
        Ok(())
    }

    fn compile(&mut self, plan: &mut FunctionPlan) {
        match FunctionCompiler::compile_detailed(
            self.symbols,
            &mut self.tables,
            &plan.decl,
            plan.this_class.as_deref(),
            plan.wrap.clone(),
        ) {
            Ok(compiled) => {
                self.warnings
                    .extend(compiled.warnings.iter().map(|(line, message)| {
                        CompileProblem::new(Some(plan.file.clone()), *line, message.clone())
                    }));
                plan.compiled = Some(compiled);
            }
            Err(FunctionCompileError::Multiple(errors, warnings)) => {
                self.append_function_warnings(&plan.file, &warnings);
                for error in errors {
                    self.problem(Some(plan.file.as_str()), error.line, error.message);
                }
            }
            Err(FunctionCompileError::Single(error, warnings)) => {
                self.append_function_warnings(&plan.file, &warnings);
                self.problem(
                    Some(plan.file.as_str()),
                    error.line,
                    format!("{}: {}", plan.label, error.message),
                );
            }
        }
    }

    fn append_function_warnings(&mut self, file: &str, warnings: &[(i32, String)]) {
        self.warnings.extend(warnings.iter().map(|(line, message)| {
            CompileProblem::new(Some(file.to_owned()), *line, message.clone())
        }));
    }

    fn enum_definition(&mut self, declaration: &EnumDecl) -> (i32, Vec<(i32, i32)>) {
        let name = self.tables.name(&declaration.name);
        let members = declaration
            .members
            .iter()
            .map(|(member, value)| {
                (
                    self.tables.name(member),
                    (*value)
                        .map(|value| value as i32)
                        .unwrap_or(IMPLICIT_ENUM_VALUE),
                )
            })
            .collect();
        (name, members)
    }

    fn property(&mut self, name: &str, ty: &Ty, flags: i32, class: &str, binding: &str) -> PropDef {
        PropDef {
            name: self.tables.name(name),
            hint: String::new(),
            flags,
            ty: self
                .tables
                .name(&Tables::definition_type_name(ty, self.symbols)),
            class: self.tables.name(class),
            binding: self.tables.name(binding),
        }
    }

    fn class_property(
        &mut self,
        field: &FieldDecl,
        name: &str,
        class: &str,
    ) -> Result<PropDef, CompileException> {
        let ty = self.symbols.resolve(&field.type_ref)?;
        let visibility = match field.specifiers.visibility {
            Visibility::Private => 0x10000,
            Visibility::Protected => 0x20000,
            Visibility::Default | Visibility::Public => 0x40000,
        };
        Ok(self.property(
            name,
            &ty,
            0x20 | visibility | field_flags(field),
            class,
            field.binding.as_deref().unwrap_or(""),
        ))
    }

    /// Merge source defaults over recovered binary defaults without changing
    /// the insertion position of an existing property.
    fn default_values(
        &mut self,
        declaration: &ClassDecl,
    ) -> Result<Vec<DefaultDef>, CompileException> {
        let mut values = Vec::<ScriptDefault>::new();
        let mut positions = HashMap::<String, usize>::new();
        for value in &declaration.binary_defaults {
            if positions.contains_key(&value.property) {
                return Err(CompileException::new(format!(
                    "duplicate binary default for property '{}'",
                    value.property
                )));
            }
            positions.insert(value.property.clone(), values.len());
            values.push(value.clone());
        }
        for assignment in &declaration.defaults {
            let node = DefaultValues::to_node(&assignment.value, None)?;
            let value = ScriptDefault {
                property: assignment.field.clone(),
                value: node.value,
                children: node.children,
            };
            if let Some(index) = positions.get(&assignment.field).copied() {
                values[index] = value;
            } else {
                positions.insert(assignment.field.clone(), values.len());
                values.push(value);
            }
        }
        Ok(values
            .into_iter()
            .map(|value| DefaultDef {
                name: self.tables.name(&value.property),
                value_name: self.tables.name(""),
                value: value.value,
                children: value.children,
            })
            .collect())
    }

    fn struct_definition(
        &mut self,
        declaration: &ClassDecl,
    ) -> Result<(i32, i32, Vec<PropDef>, Vec<DefaultDef>), CompileException> {
        let name = self.tables.name(&declaration.name);
        let mut properties = Vec::new();
        for field in &declaration.fields {
            let ty = self.symbols.resolve(&field.type_ref)?;
            for field_name in &field.names {
                let mut property = self.property(field_name, &ty, field_flags(field), "", "");
                property.hint = declaration.hint(field_name).unwrap_or("").to_owned();
                properties.push(property);
            }
        }
        let defaults = self.default_values(declaration)?;
        Ok((
            name,
            if declaration.is_import { 2 } else { 0 },
            properties,
            defaults,
        ))
    }

    fn class_definition(&mut self, plan: &ClassPlan) -> Result<Vec<u8>, CompileException> {
        let declaration = &plan.decl;
        let name = self.tables.name(&declaration.name);
        let parent = self
            .tables
            .name(declaration.parent.as_deref().unwrap_or(""));
        let machine = self
            .tables
            .name(declaration.state_machine_of.as_deref().unwrap_or(""));

        let mut properties = Vec::new();
        for field in &declaration.fields {
            for field_name in &field.names {
                let mut property = self.class_property(field, field_name, "")?;
                property.hint = declaration.hint(field_name).unwrap_or("").to_owned();
                properties.push(property);
            }
        }
        let functions = self.function_definitions(&plan.methods);
        let defaults = self.default_values(declaration)?;

        let mut writer = BlobWriter::new();
        writer.compressed(name);
        writer.compressed(parent);
        writer.compressed(machine);
        writer.u8(if declaration.state_machine_of.is_some() {
            1
        } else {
            0
        });
        writer.compressed(
            (if declaration.is_abstract { 1 } else { 0 })
                | (if declaration.is_import { 2 } else { 0 })
                | (if declaration.is_state_machine {
                    0x400
                } else {
                    0
                }),
        );
        write_array(&mut writer, &properties, write_property);
        write_array(&mut writer, &functions, write_function);
        write_array(&mut writer, &defaults, |out, value| {
            self.write_default(out, value)
        });
        Ok(writer.into_bytes())
    }

    fn function_definitions(&mut self, plans: &[FunctionPlan]) -> Vec<FuncDef> {
        let mut definitions = Vec::new();
        for plan in plans {
            if plan.compiled.is_none() {
                continue;
            }
            match self.function_definition(plan) {
                Ok(definition) => definitions.push(definition),
                Err(error) => self.problem(
                    Some(plan.file.as_str()),
                    error.line,
                    format!("{}: {}", plan.label, error.message),
                ),
            }
        }
        definitions
    }

    fn function_definition(&mut self, plan: &FunctionPlan) -> Result<FuncDef, CompileException> {
        let declaration = &plan.decl;
        let name = self.tables.name(&declaration.name);
        let override_class = self.tables.name(&plan.override_class);

        let returns = if let Some(return_type) = &declaration.return_type {
            let ty = self.symbols.resolve(return_type)?;
            if ty.kind != TyKind::Void {
                Some(self.property("__return", &ty, 0x40, "", ""))
            } else {
                None
            }
        } else {
            None
        };

        let mut params = Vec::with_capacity(declaration.params.len());
        for parameter in &declaration.params {
            let flags = 0x80
                | (if parameter.is_out { 0x200 } else { 0 })
                | (if parameter.is_optional { 0x400 } else { 0 });
            let ty = self.symbols.resolve(&parameter.type_ref)?;
            params.push(self.property(&parameter.name, &ty, flags, "", ""));
        }

        let mut locals = Vec::new();
        for (local_name, ty) in &plan.compiled.as_ref().expect("compiled plan").locals {
            locals.push(self.property(local_name, ty, 0x100, "", ""));
        }
        let code = Emit::function(&plan.compiled.as_ref().expect("compiled plan").code);
        Ok(FuncDef {
            name,
            override_class,
            flags: plan.flags,
            returns,
            params,
            locals,
            code,
        })
    }

    fn write_default(&mut self, writer: &mut BlobWriter, value: &DefaultDef) {
        writer.compressed(value.name);
        writer.compressed(value.value_name);
        writer.string(&value.value);
        write_array(writer, &value.children, |out, child| {
            self.write_default_node(out, child)
        });
    }

    fn write_default_node(&mut self, writer: &mut BlobWriter, node: &ScriptDefaultNode) {
        writer.compressed(self.tables.name(&node.key));
        writer.string(&node.value);
        write_array(writer, &node.children, |out, child| {
            self.write_default_node(out, child)
        });
    }

    fn write_struct(
        &mut self,
        writer: &mut BlobWriter,
        structure: &(i32, i32, Vec<PropDef>, Vec<DefaultDef>),
    ) {
        writer.compressed(structure.0);
        writer.compressed(structure.1);
        write_array(writer, &structure.2, write_property);
        write_array(writer, &structure.3, |out, value| {
            self.write_default(out, value)
        });
    }
}

fn visibility_function_flags(visibility: Visibility) -> i32 {
    match visibility {
        Visibility::Private => 0x4000,
        Visibility::Protected => 0x8000,
        Visibility::Default | Visibility::Public => 0x10000,
    }
}

fn event_timer_entry_flags(specifiers: &crate::ast::FunctionSpecifiers) -> i32 {
    (if specifiers.is_event { 0x20 } else { 0 })
        | (if specifiers.is_timer { 0x400 } else { 0 })
        | (if specifiers.is_entry { 0x80 } else { 0 })
}

fn kind_flags(specifiers: &crate::ast::FunctionSpecifiers) -> i32 {
    event_timer_entry_flags(specifiers)
        | (if specifiers.is_final { 0x10 } else { 0 })
        | (if specifiers.is_latent { 0x40 } else { 0 })
        | (if specifiers.is_import { 0x1 } else { 0 })
        | (if specifiers.is_quest { 0x1000 } else { 0 })
        | (if specifiers.is_cleanup { 0x2000 } else { 0 })
        | (if specifiers.is_story_scene { 0x800 } else { 0 })
        | (if specifiers.is_reward { 0x20000 } else { 0 })
}

fn field_flags(field: &FieldDecl) -> i32 {
    let specifiers = &field.specifiers;
    (if specifiers.is_editable { 0x1 } else { 0 })
        | (if specifiers.is_const { 0x2 } else { 0 })
        | (if specifiers.is_inlined { 0x4 } else { 0 })
        | (if specifiers.is_import { 0x4000 } else { 0 })
        | (if specifiers.is_saved { 0x8000 } else { 0 })
        | (if field.is_binding {
            0x80000 | 0x2 | 0x8 | (if specifiers.is_optional { 0x100000 } else { 0 })
        } else {
            0
        })
}

fn write_array<T>(
    writer: &mut BlobWriter,
    values: &[T],
    mut write: impl FnMut(&mut BlobWriter, &T),
) {
    writer.compressed(values.len() as i32);
    for value in values {
        write(writer, value);
    }
}

fn write_property(writer: &mut BlobWriter, property: &PropDef) {
    writer.compressed(property.name);
    writer.string(&property.hint);
    writer.compressed(property.flags);
    writer.compressed(property.ty);
    writer.compressed(property.class);
    writer.compressed(property.binding);
}

fn write_enum(writer: &mut BlobWriter, enumeration: &(i32, Vec<(i32, i32)>)) {
    writer.compressed(enumeration.0);
    write_array(writer, &enumeration.1, |out, member| {
        out.compressed(member.0);
        out.compressed(member.1);
    });
}

fn write_function(writer: &mut BlobWriter, function: &FuncDef) {
    writer.compressed(function.name);
    writer.compressed(function.override_class);
    writer.compressed(function.flags);
    if let Some(return_property) = &function.returns {
        writer.u8(1);
        write_property(writer, return_property);
    } else {
        writer.u8(0);
    }
    write_array(writer, &function.params, write_property);
    write_array(writer, &function.locals, write_property);
    writer.compressed(function.code.len() as i32);
    writer.bytes(&function.code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{
        ClassDecl, EnumDecl, FieldSpecifiers, FunctionSpecifiers, Item, Stmt, StmtKind, TypeRef,
    };
    use crate::script_blob::ScriptBlob;
    use crate::symbols::{ClassInfo, Symbols};

    fn function(name: &str, body: Vec<Stmt>) -> FunctionDecl {
        FunctionDecl {
            name: name.to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: Some(body),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        }
    }

    #[test]
    fn emits_a_valid_empty_rsblob_with_the_original_header_and_name_table_pointer() {
        let result = Assembler::assemble(&Symbols::default(), &[], Vec::new()).unwrap();
        let blob = ScriptBlob::from_bytes(&result.bytes, "empty.rsblob").unwrap();
        assert_eq!(blob.version, 1);
        assert_eq!(blob.platform, "x64");
        assert_eq!(blob.build, "1048625");
        assert_eq!(blob.configuration, "Release");
        assert!(blob.enums.is_empty());
        assert!(blob.structs.is_empty());
        assert!(blob.classes.is_empty());
        assert!(blob.names.is_empty());
        assert!(result.bytes.len() >= 4);
    }

    #[test]
    fn preserves_enum_struct_class_and_function_section_shapes() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Point",
            ClassInfo::new("Point".to_owned(), "Point".to_owned(), None, true, 0),
        );
        symbols.classes.insert(
            "Player",
            ClassInfo::new("Player".to_owned(), "Player".to_owned(), None, false, 1),
        );

        let structure = ClassDecl {
            name: "Point".to_owned(),
            is_struct: true,
            fields: vec![FieldDecl {
                names: vec!["x".to_owned()],
                type_ref: TypeRef::new("int"),
                specifiers: FieldSpecifiers::default(),
                annotation: None,
                initializer: None,
                line: 2,
                is_binding: false,
                binding: None,
            }],
            ..ClassDecl::default()
        };
        let class = ClassDecl {
            name: "Player".to_owned(),
            fields: vec![FieldDecl {
                names: vec!["health".to_owned()],
                type_ref: TypeRef::new("int"),
                specifiers: FieldSpecifiers::default(),
                annotation: None,
                initializer: None,
                line: 3,
                is_binding: false,
                binding: None,
            }],
            methods: vec![function(
                "Tick",
                vec![Stmt {
                    line: 4,
                    kind: StmtKind::ReturnStmt(None),
                }],
            )],
            ..ClassDecl::default()
        };
        let enum_decl = EnumDecl {
            name: "EState".to_owned(),
            members: vec![("Ready".to_owned(), None), ("Done".to_owned(), Some(9))],
            lines: vec![1, 2],
        };
        let global = function(
            "Main",
            vec![Stmt {
                line: 5,
                kind: StmtKind::ReturnStmt(None),
            }],
        );
        let files = vec![SourceFile::new(
            "mod.ws",
            vec![
                Item::EnumItem(enum_decl),
                Item::ClassItem(structure),
                Item::ClassItem(class),
                Item::FunctionItem(global),
            ],
        )];

        let result = Assembler::assemble(&symbols, &files, Vec::new()).unwrap();
        let blob = ScriptBlob::from_bytes(&result.bytes, "mod.rsblob").unwrap();
        assert_eq!(blob.enums.len(), 1);
        assert_eq!(
            blob.enums[0].members,
            vec![
                ("Ready".to_owned(), IMPLICIT_ENUM_VALUE),
                ("Done".to_owned(), 9)
            ]
        );
        assert_eq!(blob.structs.len(), 1);
        assert_eq!(blob.structs[0].properties[0].name, "x");
        assert_eq!(blob.classes.len(), 1);
        assert_eq!(blob.classes[0].properties[0].name, "health");
        assert_eq!(blob.classes[0].functions[0].name, "Tick");
        assert_eq!(blob.globals[0].name, "Main");
        assert!(blob.classes[0].functions[0].runtime_size > 0);
    }

    #[test]
    fn assembly_failure_keeps_deferred_warnings_separate_from_errors() {
        let warning = CompileProblem::new(Some("mod.ws".to_owned()), 7, "deferred warning");
        let field = FieldDecl {
            names: vec!["outside".to_owned()],
            type_ref: TypeRef::new("int"),
            specifiers: FieldSpecifiers::default(),
            annotation: None,
            initializer: None,
            line: 4,
            is_binding: false,
            binding: None,
        };
        let files = vec![SourceFile::new("mod.ws", vec![Item::FieldItem(field)])];
        let failure =
            Assembler::assemble(&Symbols::default(), &files, vec![warning.clone()]).unwrap_err();
        assert_eq!(failure.problems.len(), 1);
        assert_eq!(
            failure.problems[0].text,
            "a var outside a class needs @addField(Class)"
        );
        assert_eq!(failure.warnings, vec![warning]);
    }

    #[test]
    fn class_order_emits_parent_before_child_and_preserves_sibling_order() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Base",
            ClassInfo::new("Base".to_owned(), "Base".to_owned(), None, false, 0),
        );
        symbols.classes.insert(
            "ChildA",
            ClassInfo::new(
                "ChildA".to_owned(),
                "ChildA".to_owned(),
                Some("Base".to_owned()),
                false,
                1,
            ),
        );
        symbols.classes.insert(
            "ChildB",
            ClassInfo::new(
                "ChildB".to_owned(),
                "ChildB".to_owned(),
                Some("Base".to_owned()),
                false,
                2,
            ),
        );
        let declarations = vec![
            (
                "a.ws".to_owned(),
                ClassDecl {
                    name: "ChildA".to_owned(),
                    parent: Some("Base".to_owned()),
                    ..ClassDecl::default()
                },
            ),
            (
                "b.ws".to_owned(),
                ClassDecl {
                    name: "Base".to_owned(),
                    ..ClassDecl::default()
                },
            ),
            (
                "c.ws".to_owned(),
                ClassDecl {
                    name: "ChildB".to_owned(),
                    parent: Some("Base".to_owned()),
                    ..ClassDecl::default()
                },
            ),
        ];
        let assembler = AssemblerRun {
            symbols: &symbols,
            tables: Tables::default(),
            problems: Vec::new(),
            warnings: Vec::new(),
        };
        let order = assembler.class_order(declarations);
        assert_eq!(
            order
                .iter()
                .map(|(_, class)| class.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Base", "ChildA", "ChildB"]
        );
    }

    #[test]
    fn source_default_replaces_binary_default_without_moving_its_slot() {
        let declaration = ClassDecl {
            name: "Player".to_owned(),
            binary_defaults: vec![
                ScriptDefault {
                    property: "first".to_owned(),
                    value: "1".to_owned(),
                    children: Vec::new(),
                },
                ScriptDefault {
                    property: "second".to_owned(),
                    value: "2".to_owned(),
                    children: Vec::new(),
                },
            ],
            defaults: vec![crate::ast::DefaultAssignment {
                field: "first".to_owned(),
                value: crate::ast::Expr {
                    line: 8,
                    kind: crate::ast::ExprKind::IntLit(7),
                },
            }],
            ..ClassDecl::default()
        };
        let symbols = Symbols::default();
        let mut assembler = AssemblerRun {
            symbols: &symbols,
            tables: Tables::default(),
            problems: Vec::new(),
            warnings: Vec::new(),
        };
        let defaults = assembler.default_values(&declaration).unwrap();
        assert_eq!(
            defaults
                .iter()
                .map(|item| item.value.as_str())
                .collect::<Vec<_>>(),
            vec!["7", "2"]
        );
        assert_eq!(
            assembler.tables.strings[defaults[0].name as usize].as_str(),
            "first"
        );
        assert_eq!(
            assembler.tables.strings[defaults[1].name as usize].as_str(),
            "second"
        );
    }
}
