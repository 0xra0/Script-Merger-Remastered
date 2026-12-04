//! Declaration and dependency analysis ported from
//! `WitcherScriptMerger.Engine/Merging/DeclarationCatalog.cs`.
//!
//! Type inference is intentionally conservative: an unresolved expression
//! contributes no inferred member dependency, and the compiler remains the
//! final authority when a planned output is compiled.

use std::collections::{HashMap, HashSet};

use wscompiler_core::ast::{
    AnnotationKind, Expr, ExprKind, FieldDecl, FunctionDecl, Item, SourceFile, Stmt, StmtKind,
    SwitchItem, TypeRef,
};
use wscompiler_core::blob_references;
use wscompiler_core::rtti::Rtti;
use wscompiler_core::symbols::Symbols;

use crate::merge_plan::MergeModule;

/// Return symbols introduced by an item, excluding imports and wrapper-only
/// declarations exactly as the C# merge planner does.
pub fn defines(item: &Item) -> Vec<String> {
    let mut result = Vec::new();
    match item {
        Item::ClassItem(class) => {
            let owner = Symbols::class_key(class);
            if !class.is_import {
                result.push(format!("type:{owner}"));
            }
            for method in &class.methods {
                if !method.specifiers.is_import {
                    result.push(format!("function:{owner}.{}", method.name));
                }
            }
            for field in &class.fields {
                if !field.specifiers.is_import {
                    for name in &field.names {
                        result.push(format!("field:{owner}.{name}"));
                    }
                }
            }
        }
        Item::EnumItem(enumeration) => {
            result.push(format!("enum:{}", enumeration.name));
            result.extend(
                enumeration
                    .members
                    .iter()
                    .map(|(name, _)| format!("member:{name}")),
            );
        }
        Item::FunctionItem(function)
            if !function.specifiers.is_import
                && function.annotation.as_ref().map(|value| value.kind)
                    != Some(AnnotationKind::WrapMethod) =>
        {
            result.push(format!("function:{}", function_key(function)));
        }
        Item::FunctionItem(_) => {}
        Item::FieldItem(field) => {
            let owner = field
                .annotation
                .as_ref()
                .and_then(|annotation| annotation.class.as_deref());
            for name in &field.names {
                match owner {
                    Some(owner) => result.push(format!("field:{owner}.{name}")),
                    None => result.push(format!("field:{name}")),
                }
            }
        }
    }
    result
}

/// Return symbols referenced by source identity. Unlike `defines`, this
/// includes imported class members and wrapper/replace function declarations.
pub fn declares(item: &Item) -> Vec<String> {
    match item {
        Item::ClassItem(class) => {
            let owner = Symbols::class_key(class);
            let mut result = vec![format!("type:{owner}")];
            result.extend(
                class
                    .methods
                    .iter()
                    .map(|method| format!("function:{owner}.{}", method.name)),
            );
            for field in &class.fields {
                result.extend(
                    field
                        .names
                        .iter()
                        .map(|name| format!("field:{owner}.{name}")),
                );
            }
            result
        }
        Item::FunctionItem(function) => {
            vec![format!("function:{}", function_key(function))]
        }
        _ => defines(item),
    }
}

pub fn function_key(function: &FunctionDecl) -> String {
    match function
        .annotation
        .as_ref()
        .and_then(|annotation| annotation.class.as_deref())
        .filter(|owner| !owner.is_empty())
    {
        Some(owner) => format!("{owner}.{}", function.name),
        None => function.name.clone(),
    }
}

/// Source-level declaration and dependency catalog. `providers` stores module
/// indices so returned references retain the caller's module identity/order.
pub struct DeclarationCatalog<'a> {
    modules: &'a [MergeModule],
    functions: HashMap<String, FunctionDecl>,
    globals: HashMap<String, TypeRef>,
    fields: HashMap<String, TypeRef>,
    providers: HashMap<String, Vec<usize>>,
    enum_members: HashSet<String>,
    parents: HashMap<String, Option<String>>,
    machines: HashMap<String, Option<String>>,
}

impl<'a> DeclarationCatalog<'a> {
    pub fn new(vanilla: &[SourceFile], modules: &'a [MergeModule]) -> Result<Self, String> {
        let mut catalog = Self {
            modules,
            functions: HashMap::new(),
            globals: HashMap::new(),
            fields: HashMap::new(),
            providers: HashMap::new(),
            enum_members: HashSet::new(),
            parents: HashMap::new(),
            machines: HashMap::new(),
        };

        for (name, ty) in [
            ("theGame", "CR4Game"),
            ("thePlayer", "CR4Player"),
            ("theCamera", "CCameraDirector"),
            ("theSound", "CScriptSoundSystem"),
            ("theDebug", "CDebugAttributesManager"),
            ("theTimer", "CTimerScriptKeyword"),
            ("theInput", "CInputManager"),
            ("theTelemetry", "CR4TelemetryScriptProxy"),
            ("theHud", "CR4Hud"),
        ] {
            catalog.globals.insert(name.to_owned(), TypeRef::new(ty));
        }

        let all_files: Vec<&SourceFile> = vanilla
            .iter()
            .chain(modules.iter().flat_map(|module| module.files.iter()))
            .collect();

        for file in &all_files {
            for item in &file.items {
                match item {
                    Item::ClassItem(class) => {
                        let owner = Symbols::class_key(class);
                        for function in &class.methods {
                            catalog
                                .functions
                                .entry(format!("{owner}.{}", function.name))
                                .or_insert_with(|| function.clone());
                        }
                        for field in &class.fields {
                            for name in &field.names {
                                catalog
                                    .fields
                                    .entry(format!("{owner}.{name}"))
                                    .or_insert_with(|| field.type_ref.clone());
                            }
                        }
                    }
                    Item::FunctionItem(function)
                        if !matches!(
                            function.annotation.as_ref().map(|value| value.kind),
                            Some(AnnotationKind::WrapMethod | AnnotationKind::ReplaceMethod)
                        ) =>
                    {
                        catalog
                            .functions
                            .entry(function_key(function))
                            .or_insert_with(|| function.clone());
                    }
                    Item::FunctionItem(_) => {}
                    Item::EnumItem(enumeration) => {
                        catalog
                            .enum_members
                            .extend(enumeration.members.iter().map(|(name, _)| name.clone()));
                    }
                    Item::FieldItem(field) if field.annotation.is_none() => {
                        for name in &field.names {
                            // C# assigns globals rather than TryAdd: later source
                            // declarations replace the earlier type information.
                            catalog.globals.insert(name.clone(), field.type_ref.clone());
                        }
                    }
                    Item::FieldItem(field) => {
                        if let Some(owner) = field
                            .annotation
                            .as_ref()
                            .and_then(|annotation| annotation.class.as_deref())
                        {
                            for name in &field.names {
                                catalog
                                    .fields
                                    .entry(format!("{owner}.{name}"))
                                    .or_insert_with(|| field.type_ref.clone());
                            }
                        }
                    }
                }
            }
        }

        let rtti = Rtti::load_built_in().map_err(|error| error.to_string())?;
        for class in &rtti.classes {
            for (name, raw_type) in &class.properties {
                let ty = blob_references::type_ref(raw_type).map_err(|error| error.to_string())?;
                catalog
                    .fields
                    .entry(format!("{}.{}", class.name, name))
                    .or_insert(ty);
            }
        }

        let files: Vec<SourceFile> = all_files.iter().map(|file| (**file).clone()).collect();
        let mut hierarchy = Symbols::default();
        hierarchy.add_type_names(&files);
        hierarchy.add_rtti_classes(&rtti);
        hierarchy.resolve_state_parents();
        for (name, class) in hierarchy.classes.iter() {
            catalog
                .parents
                .insert(name.to_owned(), class.parent.clone());
            catalog
                .machines
                .insert(name.to_owned(), class.state_machine.clone());
        }

        for (module_index, module) in modules.iter().enumerate() {
            let mut module_symbols = HashSet::new();
            for item in module.files.iter().flat_map(|file| file.items.iter()) {
                module_symbols.extend(defines(item));
            }
            for symbol in module_symbols {
                catalog
                    .providers
                    .entry(symbol)
                    .or_default()
                    .push(module_index);
            }
        }

        Ok(catalog)
    }

    /// Prefer loose type definitions over copies carried in compiled blobs.
    pub fn providers(&self, symbol: &str) -> Vec<&'a MergeModule> {
        let Some(indices) = self.providers.get(symbol) else {
            return Vec::new();
        };
        let modules: &'a [MergeModule] = self.modules;
        let values: Vec<&'a MergeModule> = indices
            .iter()
            .filter_map(|index| modules.get(*index))
            .collect();
        if symbol.starts_with("type:") && values.iter().any(|module| !module.is_blob) {
            values
                .into_iter()
                .filter(|module| !module.is_blob)
                .collect()
        } else {
            values
        }
    }

    pub fn wraps_native(&self, item: &Item) -> bool {
        let Item::FunctionItem(function) = item else {
            return false;
        };
        let Some(annotation) = &function.annotation else {
            return false;
        };
        if !matches!(
            annotation.kind,
            AnnotationKind::WrapMethod | AnnotationKind::ReplaceMethod
        ) {
            return false;
        }
        self.find_function(annotation.class.as_deref().unwrap_or(""), &function.name)
            .is_some_and(|value| value.specifiers.is_import)
    }

    pub fn uses(&self, item: &Item) -> Result<Vec<String>, String> {
        self.read_uses(item, false)
    }

    pub fn phase_dependencies(&self, item: &Item) -> Result<Vec<String>, String> {
        let mut result = self.uses(item)?;
        if let Item::EnumItem(enumeration) = item {
            let dependency = format!("enum:{}", enumeration.name);
            if !result.contains(&dependency) {
                result.push(dependency);
            }
        }
        Ok(result)
    }

    pub fn signature_uses(&self, item: &Item) -> Result<Vec<String>, String> {
        self.read_uses(item, true)
    }

    pub fn resolve_method(&self, owner: &str, name: &str) -> String {
        let target = self.find_owner(owner, name);
        format!(
            "function:{}.{}",
            if target.is_empty() { owner } else { &target },
            name
        )
    }

    fn read_uses(&self, item: &Item, signatures_only: bool) -> Result<Vec<String>, String> {
        let mut result = OrderedStringSet::default();
        match item {
            Item::ClassItem(class) => {
                let owner = Symbols::class_key(class);
                if let Some(parent) = &class.parent {
                    result.insert(format!("type:{parent}"));
                }
                if let Some(machine) = &class.state_machine_of {
                    result.insert(format!("type:{machine}"));
                }
                for field in &class.fields {
                    self.read_field(field, &owner, &mut result)?;
                }
                for function in &class.methods {
                    self.read_function(function, &owner, &mut result, signatures_only)?;
                }
                if !signatures_only {
                    for assignment in &class.defaults {
                        self.read_expr(&assignment.value, &owner, &HashMap::new(), &mut result, 0)?;
                    }
                }
            }
            Item::FunctionItem(function) => {
                let owner = function
                    .annotation
                    .as_ref()
                    .and_then(|annotation| annotation.class.as_deref())
                    .unwrap_or("");
                if !owner.is_empty() {
                    result.insert(format!("type:{owner}"));
                }
                if matches!(
                    function
                        .annotation
                        .as_ref()
                        .map(|annotation| annotation.kind),
                    Some(AnnotationKind::WrapMethod | AnnotationKind::ReplaceMethod)
                ) {
                    result.insert(format!("function:{}", function_key(function)));
                }
                self.read_function(function, owner, &mut result, signatures_only)?;
            }
            Item::FieldItem(field) => {
                let owner = field
                    .annotation
                    .as_ref()
                    .and_then(|annotation| annotation.class.as_deref())
                    .unwrap_or("");
                if !owner.is_empty() {
                    result.insert(format!("type:{owner}"));
                }
                self.read_field(field, owner, &mut result)?;
            }
            Item::EnumItem(_) => {}
        }
        Ok(result.into_vec())
    }

    fn read_type(&self, ty: &TypeRef, result: &mut OrderedStringSet) {
        result.insert(format!("type:{}", ty.name));
        result.insert(format!("enum:{}", ty.name));
        for argument in &ty.args {
            self.read_type(argument, result);
        }
    }

    fn read_field(
        &self,
        field: &FieldDecl,
        owner: &str,
        result: &mut OrderedStringSet,
    ) -> Result<(), String> {
        self.read_type(&field.type_ref, result);
        if let Some(initializer) = &field.initializer {
            self.read_expr(initializer, owner, &HashMap::new(), result, 0)?;
        }
        Ok(())
    }

    fn read_function(
        &self,
        function: &FunctionDecl,
        owner: &str,
        result: &mut OrderedStringSet,
        signatures_only: bool,
    ) -> Result<(), String> {
        if let Some(return_type) = &function.return_type {
            self.read_type(return_type, result);
        }
        let mut variables = HashMap::new();
        for parameter in &function.params {
            self.read_type(&parameter.type_ref, result);
            variables.insert(parameter.name.clone(), parameter.type_ref.clone());
        }
        if !signatures_only {
            if let Some(body) = &function.body {
                for statement in body {
                    self.read_statement(statement, owner, &mut variables, result)?;
                }
            }
        }
        Ok(())
    }

    fn read_statement(
        &self,
        statement: &Stmt,
        owner: &str,
        variables: &mut HashMap<String, TypeRef>,
        result: &mut OrderedStringSet,
    ) -> Result<(), String> {
        match &statement.kind {
            StmtKind::VarStmt(field) => {
                self.read_field(field, owner, result)?;
                for name in &field.names {
                    variables.insert(name.clone(), field.type_ref.clone());
                }
            }
            StmtKind::ExprStmt(expression) => {
                self.read_expr(expression, owner, variables, result, 0)?
            }
            StmtKind::IfStmt {
                cond,
                then_branch,
                else_branch,
            } => {
                self.read_expr(cond, owner, variables, result, 0)?;
                self.read_statement(then_branch, owner, variables, result)?;
                if let Some(branch) = else_branch {
                    self.read_statement(branch, owner, variables, result)?;
                }
            }
            StmtKind::WhileStmt { cond, body } => {
                self.read_expr(cond, owner, variables, result, 0)?;
                self.read_statement(body, owner, variables, result)?;
            }
            StmtKind::DoWhileStmt { body, cond } => {
                self.read_statement(body, owner, variables, result)?;
                self.read_expr(cond, owner, variables, result, 0)?;
            }
            StmtKind::ForStmt {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(value) = init {
                    self.read_expr(value, owner, variables, result, 0)?;
                }
                if let Some(value) = cond {
                    self.read_expr(value, owner, variables, result, 0)?;
                }
                if let Some(value) = step {
                    self.read_expr(value, owner, variables, result, 0)?;
                }
                self.read_statement(body, owner, variables, result)?;
            }
            StmtKind::SwitchStmt { value, items } => {
                self.read_expr(value, owner, variables, result, 0)?;
                for child in items {
                    match child {
                        SwitchItem::CaseItem(label) => {
                            self.read_expr(label, owner, variables, result, 0)?
                        }
                        SwitchItem::StmtItem(body) => {
                            self.read_statement(body, owner, variables, result)?
                        }
                        SwitchItem::DefaultItem => {}
                    }
                }
            }
            StmtKind::ReturnStmt(Some(value)) | StmtKind::DeleteStmt(value) => {
                self.read_expr(value, owner, variables, result, 0)?;
            }
            StmtKind::BlockStmt(children) => {
                for child in children {
                    self.read_statement(child, owner, variables, result)?;
                }
            }
            StmtKind::ReturnStmt(None)
            | StmtKind::BreakStmt
            | StmtKind::ContinueStmt
            | StmtKind::EmptyStmt => {}
        }
        Ok(())
    }

    fn type_of(
        &self,
        expression: &Expr,
        owner: &str,
        variables: &HashMap<String, TypeRef>,
        depth: usize,
    ) -> Result<Option<TypeRef>, String> {
        if depth > 64 {
            return Err("Expression type nesting is too deep.".to_owned());
        }
        let value = match &expression.kind {
            ExprKind::Ident(name) => variables
                .get(name)
                .cloned()
                .or_else(|| self.globals.get(name).cloned())
                .or_else(|| self.find_field(owner, name).cloned()),
            ExprKind::ThisExpr => Some(TypeRef::new(owner)),
            ExprKind::ParentExpr | ExprKind::VirtualParentExpr => self
                .machines
                .get(owner)
                .and_then(|machine| machine.as_ref())
                .map(|machine| TypeRef::new(machine)),
            ExprKind::SuperExpr => self
                .parents
                .get(owner)
                .and_then(|parent| parent.as_ref())
                .map(|parent| TypeRef::new(parent)),
            ExprKind::Cast { type_ref, .. } | ExprKind::New { type_ref, .. } => {
                Some(type_ref.clone())
            }
            ExprKind::Member { object, name } => self
                .type_of(object, owner, variables, depth + 1)?
                .and_then(|receiver| self.find_field(&receiver.name, name).cloned()),
            ExprKind::Call { callee, .. } => match &callee.kind {
                ExprKind::Ident(name) => self
                    .find_function(owner, name)
                    .and_then(|function| function.return_type.clone()),
                ExprKind::Member { object, name } => self
                    .type_of(object, owner, variables, depth + 1)?
                    .and_then(|receiver| self.find_function(&receiver.name, name))
                    .and_then(|function| function.return_type.clone()),
                _ => None,
            },
            ExprKind::Index { array, .. } => self
                .type_of(array, owner, variables, depth + 1)?
                .and_then(|ty| ty.args.last().cloned()),
            ExprKind::Ternary { then_expr, .. } => {
                self.type_of(then_expr, owner, variables, depth + 1)?
            }
            _ => None,
        };
        Ok(value)
    }

    fn read_expr(
        &self,
        expression: &Expr,
        owner: &str,
        variables: &HashMap<String, TypeRef>,
        result: &mut OrderedStringSet,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 256 {
            return Err("Expression dependency nesting is too deep.".to_owned());
        }
        match &expression.kind {
            ExprKind::Sequence(values) | ExprKind::DefaultArray(values) => {
                for child in values {
                    self.read_expr(child, owner, variables, result, depth + 1)?;
                }
            }
            ExprKind::DefaultStruct(fields) => {
                for field in fields {
                    self.read_expr(&field.value, owner, variables, result, depth + 1)?;
                }
            }
            ExprKind::Postfix { operand, .. } => {
                self.read_expr(operand, owner, variables, result, depth + 1)?
            }
            ExprKind::Ident(name) if self.enum_members.contains(name) => {
                result.insert(format!("member:{name}"));
            }
            ExprKind::Ident(name) => {
                if !variables.contains_key(name) {
                    if self.globals.contains_key(name) {
                        result.insert(format!("field:{name}"));
                    } else if self.find_field(owner, name).is_some() {
                        result.insert(format!("field:{}.{}", self.field_owner(owner, name), name));
                    }
                }
            }
            ExprKind::Cast { type_ref, operand } => {
                self.read_type(type_ref, result);
                self.read_expr(operand, owner, variables, result, depth + 1)?;
            }
            ExprKind::New {
                type_ref,
                owner: new_owner,
            } => {
                self.read_type(type_ref, result);
                if let Some(value) = new_owner {
                    self.read_expr(value, owner, variables, result, depth + 1)?;
                }
            }
            ExprKind::Call { callee, args } => {
                match &callee.kind {
                    ExprKind::Ident(name) => {
                        let function_owner = self.find_owner(owner, name);
                        result.insert(format!(
                            "function:{}{}",
                            if function_owner.is_empty() {
                                String::new()
                            } else {
                                format!("{function_owner}.")
                            },
                            name
                        ));
                    }
                    ExprKind::Member { object, name } => {
                        if let Some(receiver) = self.type_of(object, owner, variables, 0)? {
                            let function_owner = self.find_owner(&receiver.name, name);
                            result.insert(format!(
                                "function:{}.{}",
                                if function_owner.is_empty() {
                                    receiver.name
                                } else {
                                    function_owner
                                },
                                name
                            ));
                        }
                    }
                    _ => {}
                }
                self.read_expr(callee, owner, variables, result, depth + 1)?;
                for argument in args.iter().flatten() {
                    self.read_expr(argument, owner, variables, result, depth + 1)?;
                }
            }
            ExprKind::Member { object, name } => {
                if let Some(receiver) = self.type_of(object, owner, variables, 0)? {
                    result.insert(format!(
                        "field:{}.{}",
                        self.field_owner(&receiver.name, name),
                        name
                    ));
                }
                self.read_expr(object, owner, variables, result, depth + 1)?;
            }
            ExprKind::Index { array, index } => {
                self.read_expr(array, owner, variables, result, depth + 1)?;
                self.read_expr(index, owner, variables, result, depth + 1)?;
            }
            ExprKind::Unary { operand, .. } => {
                self.read_expr(operand, owner, variables, result, depth + 1)?
            }
            ExprKind::Binary { left, right, .. } => {
                self.read_expr(left, owner, variables, result, depth + 1)?;
                self.read_expr(right, owner, variables, result, depth + 1)?;
            }
            ExprKind::Assign { target, value, .. } => {
                self.read_expr(target, owner, variables, result, depth + 1)?;
                self.read_expr(value, owner, variables, result, depth + 1)?;
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.read_expr(cond, owner, variables, result, depth + 1)?;
                self.read_expr(then_expr, owner, variables, result, depth + 1)?;
                self.read_expr(else_expr, owner, variables, result, depth + 1)?;
            }
            ExprKind::IntLit(_)
            | ExprKind::FloatLit { .. }
            | ExprKind::StrLit(_)
            | ExprKind::NameLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::NullLit
            | ExprKind::ThisExpr
            | ExprKind::SuperExpr
            | ExprKind::ParentExpr
            | ExprKind::VirtualParentExpr => {}
        }
        Ok(())
    }

    fn find_function(&self, owner: &str, name: &str) -> Option<&FunctionDecl> {
        let target = self.find_owner(owner, name);
        let key = if target.is_empty() {
            name.to_owned()
        } else {
            format!("{target}.{name}")
        };
        self.functions.get(&key)
    }

    fn find_owner(&self, owner: &str, name: &str) -> String {
        let mut current = owner.to_owned();
        for _ in 0..=64 {
            if current.is_empty() {
                break;
            }
            if self.functions.contains_key(&format!("{current}.{name}")) {
                return current;
            }
            current = self
                .parents
                .get(&current)
                .and_then(|parent| parent.clone())
                .unwrap_or_default();
        }
        String::new()
    }

    fn find_field(&self, owner: &str, name: &str) -> Option<&TypeRef> {
        let declaring_owner = self.field_owner(owner, name);
        if declaring_owner.is_empty() {
            None
        } else {
            self.fields.get(&format!("{declaring_owner}.{name}"))
        }
    }

    fn field_owner(&self, owner: &str, name: &str) -> String {
        let mut current = owner.to_owned();
        for _ in 0..=64 {
            if current.is_empty() {
                break;
            }
            if self.fields.contains_key(&format!("{current}.{name}")) {
                return current;
            }
            current = self
                .parents
                .get(&current)
                .and_then(|parent| parent.clone())
                .unwrap_or_default();
        }
        String::new()
    }
}

#[derive(Default)]
struct OrderedStringSet {
    seen: HashSet<String>,
    values: Vec<String>,
}

impl OrderedStringSet {
    fn insert(&mut self, value: String) -> bool {
        if self.seen.insert(value.clone()) {
            self.values.push(value);
            true
        } else {
            false
        }
    }

    fn into_vec(self) -> Vec<String> {
        self.values
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wscompiler_core::ast::{
        Annotation, ClassDecl, EnumDecl, FieldDecl, FieldSpecifiers, FunctionSpecifiers, Param,
        StmtKind,
    };

    fn function(name: &str, is_import: bool, annotation: Option<Annotation>) -> FunctionDecl {
        FunctionDecl {
            name: name.into(),
            specifiers: FunctionSpecifiers {
                is_import,
                ..Default::default()
            },
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation,
            compiled_flags: None,
            line: 0,
            uses_wrapped_method: false,
        }
    }

    fn file(path: &str, items: Vec<Item>) -> SourceFile {
        SourceFile::new(path, items)
    }

    #[test]
    fn class_defines_exclude_imported_members_and_imported_types() {
        let class = ClassDecl {
            name: "CExample".into(),
            is_import: true,
            methods: vec![
                function("Native", true, None),
                function("Script", false, None),
            ],
            fields: vec![FieldDecl {
                names: vec!["nativeField".into(), "scriptField".into()],
                type_ref: TypeRef::new("Int32"),
                specifiers: FieldSpecifiers {
                    is_import: true,
                    ..Default::default()
                },
                annotation: None,
                initializer: None,
                line: 0,
                is_binding: false,
                binding: None,
            }],
            ..Default::default()
        };
        assert_eq!(
            defines(&Item::ClassItem(class)),
            vec!["function:CExample.Script"]
        );
    }

    #[test]
    fn enum_defines_enum_and_each_member() {
        let item = Item::EnumItem(EnumDecl {
            name: "EState".into(),
            members: vec![("Ready".into(), None), ("Done".into(), Some(7))],
            lines: vec![1, 2],
        });
        assert_eq!(
            defines(&item),
            vec!["enum:EState", "member:Ready", "member:Done"]
        );
    }

    #[test]
    fn wrappers_do_not_define_a_new_function_but_remain_declared() {
        let item = Item::FunctionItem(function(
            "Run",
            false,
            Some(Annotation::new(
                AnnotationKind::WrapMethod,
                Some("CActor".into()),
                1,
            )),
        ));
        assert!(defines(&item).is_empty());
        assert_eq!(declares(&item), vec!["function:CActor.Run"]);
    }

    #[test]
    fn unannotated_global_fields_define_unscoped_symbols() {
        let item = Item::FieldItem(FieldDecl {
            names: vec!["thePlayer".into()],
            type_ref: TypeRef::new("CR4Player"),
            specifiers: FieldSpecifiers::default(),
            annotation: None,
            initializer: None,
            line: 0,
            is_binding: false,
            binding: None,
        });
        assert_eq!(defines(&item), vec!["field:thePlayer"]);
    }

    #[test]
    fn state_class_keys_are_used_for_member_symbols() {
        let class = ClassDecl {
            name: "Combat".into(),
            state_machine_of: Some("CActor".into()),
            methods: vec![function("Enter", false, None)],
            ..Default::default()
        };
        assert_eq!(
            defines(&Item::ClassItem(class)),
            vec!["type:CActorStateCombat", "function:CActorStateCombat.Enter"]
        );
    }

    #[test]
    fn phase_dependencies_include_inherited_method_and_field_uses() {
        let vanilla = vec![file(
            "vanilla.ws",
            vec![Item::ClassItem(ClassDecl {
                name: "CBase".into(),
                fields: vec![FieldDecl {
                    names: vec!["Health".into()],
                    type_ref: TypeRef::new("Int32"),
                    specifiers: FieldSpecifiers::default(),
                    annotation: None,
                    initializer: None,
                    line: 0,
                    is_binding: false,
                    binding: None,
                }],
                methods: vec![function("Refresh", false, None)],
                ..Default::default()
            })],
        )];
        let modules = vec![MergeModule::new(
            "Mod",
            vec![file(
                "derived.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "CDerived".into(),
                    parent: Some("CBase".into()),
                    methods: vec![FunctionDecl {
                        name: "Run".into(),
                        specifiers: FunctionSpecifiers::default(),
                        params: vec![Param {
                            name: "value".into(),
                            type_ref: TypeRef::new("EState"),
                            is_out: false,
                            is_optional: false,
                        }],
                        return_type: Some(TypeRef::new("CBase")),
                        body: Some(vec![
                            Stmt {
                                line: 1,
                                kind: StmtKind::ExprStmt(Expr {
                                    line: 1,
                                    kind: ExprKind::Call {
                                        callee: Box::new(Expr {
                                            line: 1,
                                            kind: ExprKind::Ident("Refresh".into()),
                                        }),
                                        args: vec![],
                                    },
                                }),
                            },
                            Stmt {
                                line: 2,
                                kind: StmtKind::ExprStmt(Expr {
                                    line: 2,
                                    kind: ExprKind::Member {
                                        object: Box::new(Expr {
                                            line: 2,
                                            kind: ExprKind::ThisExpr,
                                        }),
                                        name: "Health".into(),
                                    },
                                }),
                            },
                        ]),
                        annotation: None,
                        compiled_flags: None,
                        line: 1,
                        uses_wrapped_method: false,
                    }],
                    ..Default::default()
                })],
            )],
        )];
        let catalog = DeclarationCatalog::new(&vanilla, &modules).unwrap();
        let item = &modules[0].files[0].items[0];
        let deps = catalog.phase_dependencies(item).unwrap();
        assert!(deps.contains(&"type:CBase".to_owned()));
        assert!(deps.contains(&"type:EState".to_owned()));
        assert!(deps.contains(&"enum:EState".to_owned()));
        assert!(deps.contains(&"function:CBase.Refresh".to_owned()));
        assert!(deps.contains(&"field:CBase.Health".to_owned()));
    }

    #[test]
    fn signature_uses_excludes_function_body_dependencies() {
        let function = FunctionDecl {
            name: "Run".into(),
            specifiers: FunctionSpecifiers::default(),
            params: vec![Param {
                name: "input".into(),
                type_ref: TypeRef::new("CInput"),
                is_out: false,
                is_optional: false,
            }],
            return_type: Some(TypeRef::new("CResult")),
            body: Some(vec![Stmt {
                line: 1,
                kind: StmtKind::ExprStmt(Expr {
                    line: 1,
                    kind: ExprKind::Call {
                        callee: Box::new(Expr {
                            line: 1,
                            kind: ExprKind::Ident("BodyOnly".into()),
                        }),
                        args: Vec::new(),
                    },
                }),
            }]),
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        };
        let modules = vec![MergeModule::new(
            "M",
            vec![file("m.ws", vec![Item::FunctionItem(function.clone())])],
        )];
        let catalog = DeclarationCatalog::new(&[], &modules).unwrap();
        let item = Item::FunctionItem(function);
        let signature = catalog.signature_uses(&item).unwrap();
        let full = catalog.uses(&item).unwrap();
        assert!(signature.contains(&"type:CInput".to_owned()));
        assert!(signature.contains(&"type:CResult".to_owned()));
        assert!(!signature.contains(&"function:BodyOnly".to_owned()));
        assert!(full.contains(&"function:BodyOnly".to_owned()));
    }

    #[test]
    fn provider_prefers_loose_type_over_blob_copy() {
        let modules = vec![
            MergeModule {
                name: "Blob".into(),
                is_blob: true,
                ..MergeModule::new(
                    "Blob",
                    vec![file(
                        "a.ws",
                        vec![Item::ClassItem(ClassDecl {
                            name: "C".into(),
                            ..Default::default()
                        })],
                    )],
                )
            },
            MergeModule::new(
                "Loose",
                vec![file(
                    "b.ws",
                    vec![Item::ClassItem(ClassDecl {
                        name: "C".into(),
                        ..Default::default()
                    })],
                )],
            ),
        ];
        let catalog = DeclarationCatalog::new(&[], &modules).unwrap();
        assert_eq!(
            catalog
                .providers("type:C")
                .iter()
                .map(|module| module.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Loose"]
        );
    }
}
