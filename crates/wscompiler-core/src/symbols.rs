//! Script/native symbol binding ported from `Standalone/Symbols.cs`.
//!
//! All maps whose insertion order can affect compiler output use
//! `OrderedMap`; membership-only sets use `HashSet`.

use crate::ast::{
    AnnotationKind, ClassDecl, FunctionDecl, FunctionSpecifiers, Item, SourceFile, TypeRef,
    Visibility,
};
use crate::ordered_map::OrderedMap;
use crate::rtti::Rtti;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TyKind {
    Void,
    Bool,
    Int,
    Float,
    Byte,
    String,
    Name,
    Null,
    Primitive,
    Enum,
    Struct,
    Class,
    Array,
    Map,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ty {
    pub kind: TyKind,
    pub name: String,
    pub element: Option<Box<Ty>>,
    pub key: Option<Box<Ty>>,
    pub native_name: Option<String>,
}

impl Ty {
    pub fn new(kind: TyKind) -> Self {
        Self {
            kind,
            name: String::new(),
            element: None,
            key: None,
            native_name: None,
        }
    }

    pub fn void() -> Self {
        Self::new(TyKind::Void)
    }
    pub fn bool() -> Self {
        Self::new(TyKind::Bool)
    }
    pub fn int() -> Self {
        Self::new(TyKind::Int)
    }
    pub fn float() -> Self {
        Self::new(TyKind::Float)
    }
    pub fn byte() -> Self {
        Self::new(TyKind::Byte)
    }
    pub fn string() -> Self {
        Self::new(TyKind::String)
    }
    pub fn name_type() -> Self {
        Self::new(TyKind::Name)
    }
    pub fn null() -> Self {
        Self::new(TyKind::Null)
    }

    pub fn class(name: impl Into<String>) -> Self {
        Self::named(TyKind::Class, name)
    }
    pub fn structure(name: impl Into<String>) -> Self {
        Self::named(TyKind::Struct, name)
    }
    pub fn enumeration(name: impl Into<String>) -> Self {
        Self::named(TyKind::Enum, name)
    }
    pub fn primitive(name: impl Into<String>) -> Self {
        Self::named(TyKind::Primitive, name)
    }

    fn named(kind: TyKind, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::new(kind)
        }
    }

    pub fn array_of(element: Ty) -> Self {
        Self {
            element: Some(Box::new(element)),
            ..Self::new(TyKind::Array)
        }
    }

    pub fn map_of(key: Ty, value: Ty) -> Self {
        Self {
            element: Some(Box::new(value)),
            key: Some(Box::new(key)),
            ..Self::new(TyKind::Map)
        }
    }

    pub fn is_class(&self) -> bool {
        matches!(self.kind, TyKind::Class | TyKind::Null)
    }

    pub fn rtti_name(&self) -> String {
        if let Some(native) = &self.native_name {
            return native.clone();
        }
        match self.kind {
            TyKind::Void => "void".to_owned(),
            TyKind::Bool => "Bool".to_owned(),
            TyKind::Int => "Int32".to_owned(),
            TyKind::Float => "Float".to_owned(),
            TyKind::Byte => "Uint8".to_owned(),
            TyKind::String => "String".to_owned(),
            TyKind::Name => "CName".to_owned(),
            TyKind::Null => "NULL".to_owned(),
            TyKind::Array => format!(
                "array:2,0,{}",
                self.element.as_deref().expect("array element").rtti_name()
            ),
            TyKind::Map => format!(
                "map:2,0,{},{}",
                self.key.as_deref().expect("map key").rtti_name(),
                self.element.as_deref().expect("map value").rtti_name()
            ),
            _ => self.name.clone(),
        }
    }

    pub fn display_name(&self) -> String {
        match self.kind {
            TyKind::Array => format!(
                "array<{}>",
                self.element
                    .as_deref()
                    .expect("array element")
                    .display_name()
            ),
            TyKind::Map => format!(
                "map<{}, {}>",
                self.key.as_deref().expect("map key").display_name(),
                self.element.as_deref().expect("map value").display_name()
            ),
            TyKind::Primitive | TyKind::Enum | TyKind::Struct | TyKind::Class => self.name.clone(),
            _ => self.rtti_name(),
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            TyKind::Array => write!(
                f,
                "array<{}>",
                self.element.as_deref().expect("array element")
            ),
            TyKind::Map => write!(
                f,
                "map<{}, {}>",
                self.key.as_deref().expect("map key"),
                self.element.as_deref().expect("map value")
            ),
            TyKind::Primitive | TyKind::Enum | TyKind::Struct | TyKind::Class => {
                f.write_str(&self.name)
            }
            _ => f.write_str(&self.rtti_name()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    pub name: String,
    pub ty: Ty,
    pub owner: String,
    pub is_bindable: bool,
    pub is_import: bool,
    pub is_const: bool,
    pub visibility: Visibility,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamInfo {
    pub name: String,
    pub ty: Ty,
    pub is_optional: bool,
    pub is_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionInfo {
    pub name: String,
    pub owner: Option<String>,
    pub params: Vec<ParamInfo>,
    pub return_type: Ty,
    pub specifiers: FunctionSpecifiers,
    /// Native signatures absent from RTTI pass arguments through unchanged.
    pub is_opaque: bool,
}

impl FunctionInfo {
    /// Globals and final methods bind statically; other methods dispatch at runtime.
    pub fn is_final_call(&self) -> bool {
        self.owner.is_none() || self.specifiers.is_final
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo {
    pub name: String,
    pub blob_name: String,
    pub parent: Option<String>,
    pub state_parent_name: Option<String>,
    pub short_name: String,
    pub is_struct: bool,
    pub state_machine: Option<String>,
    pub rank: usize,
    pub fields: OrderedMap<FieldInfo>,
    pub field_order: Vec<String>,
    pub methods: OrderedMap<FunctionInfo>,
}

impl ClassInfo {
    pub fn new(
        name: String,
        blob_name: String,
        parent: Option<String>,
        is_struct: bool,
        rank: usize,
    ) -> Self {
        Self {
            short_name: String::new(),
            name,
            blob_name,
            parent,
            state_parent_name: None,
            is_struct,
            state_machine: None,
            rank,
            fields: OrderedMap::new(),
            field_order: Vec::new(),
            methods: OrderedMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumInfo {
    pub name: String,
    pub values: Vec<(String, i32)>,
    pub is_script: bool,
}

impl EnumInfo {
    pub fn value_of(&self, member: &str) -> Option<i32> {
        self.values
            .iter()
            .find(|(name, _)| name == member)
            .map(|(_, value)| *value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Symbols {
    pub classes: OrderedMap<ClassInfo>,
    pub enums: OrderedMap<EnumInfo>,
    pub enum_members: OrderedMap<String>,
    pub functions: OrderedMap<FunctionInfo>,
    pub simple_types: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileException {
    pub message: String,
    pub line: i32,
}

impl CompileException {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            line: 0,
        }
    }

    pub fn at_line(message: impl Into<String>, line: i32) -> Self {
        Self {
            message: message.into(),
            line,
        }
    }
}

impl fmt::Display for CompileException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl Error for CompileException {}

impl Symbols {
    pub fn state_class_key(machine: &str, state: &str) -> String {
        format!("{machine}State{state}")
    }

    pub fn class_key(decl: &ClassDecl) -> String {
        decl.state_machine_of
            .as_deref()
            .map(|machine| Self::state_class_key(machine, &decl.name))
            .unwrap_or_else(|| decl.name.clone())
    }

    /// Script enum declarations take precedence over native ones.
    pub fn add_enums(&mut self, files: &[SourceFile], is_script: bool) {
        for file in files {
            for item in &file.items {
                let Item::EnumItem(decl) = item else { continue };
                if !is_script && self.enums.contains_key(&decl.name) {
                    continue;
                }
                let mut next: i64 = 0;
                let mut values = Vec::with_capacity(decl.members.len());
                for (name, explicit) in &decl.members {
                    let value = (*explicit).unwrap_or(next);
                    next = next.max(value.wrapping_add(1));
                    values.push((name.clone(), value as i32));
                }
                for (member, _) in &values {
                    self.enum_members.insert(member.clone(), decl.name.clone());
                }
                self.enums.insert(
                    decl.name.clone(),
                    EnumInfo {
                        name: decl.name.clone(),
                        values,
                        is_script,
                    },
                );
            }
        }
    }

    /// Extend enums without changing values already assigned by earlier sources.
    pub fn extend_enums<F>(
        &mut self,
        files: &[SourceFile],
        mut problem: Option<F>,
    ) -> Result<(), CompileException>
    where
        F: FnMut(&SourceFile, i32, String),
    {
        for file in files {
            for item in &file.items {
                let Item::EnumItem(declaration) = item else {
                    continue;
                };
                let Some(original) = self.enums.get(&declaration.name).cloned() else {
                    let only_enum = SourceFile::new(
                        file.path.clone(),
                        vec![Item::EnumItem(declaration.clone())],
                    );
                    self.add_enums(std::slice::from_ref(&only_enum), true);
                    continue;
                };
                let mut values = original.values.clone();
                let mut occupied: HashSet<i32> = values.iter().map(|(_, value)| *value).collect();
                let mut next: i32 = 0;
                for (index, (name, explicit_value)) in declaration.members.iter().enumerate() {
                    let line = declaration.lines.get(index).copied().unwrap_or(1);
                    if let Some((_, previous)) = values
                        .iter()
                        .find(|(candidate, _)| candidate.as_str() == name.as_str())
                    {
                        if let Some(given) = explicit_value {
                            if let Some(callback) = problem.as_mut() {
                                if *given != i64::from(*previous) {
                                    callback(file, line, format!(
                                        "Enumerator '{name}' in '{}' has an explicit value, but it does not match previous definition.",
                                        declaration.name
                                    ));
                                }
                            }
                        }
                        continue;
                    }
                    if explicit_value.is_some() && problem.is_some() {
                        if let Some(callback) = problem.as_mut() {
                            callback(file, line, format!(
                                "Enumerator '{name}' in '{}' has an explicit value, that is forbidden for new enumerators defined in enum extensions (mods) to prevent conflicts.",
                                declaration.name
                            ));
                        }
                        continue;
                    }
                    let value = if let Some(number) = explicit_value {
                        i32::try_from(*number).map_err(|_| {
                            CompileException::new("Arithmetic operation resulted in an overflow.")
                        })?
                    } else {
                        while occupied.contains(&next) {
                            next = next.wrapping_add(1);
                        }
                        next
                    };
                    values.push((name.clone(), value));
                    occupied.insert(value);
                }
                for (name, _) in &values {
                    self.enum_members
                        .insert(name.clone(), declaration.name.clone());
                }
                self.enums.insert(
                    declaration.name.clone(),
                    EnumInfo {
                        name: declaration.name.clone(),
                        values,
                        is_script: original.is_script,
                    },
                );
            }
        }
        Ok(())
    }

    /// Register names before resolving members. Project types are inserted first.
    pub fn add_type_names(&mut self, files: &[SourceFile]) {
        for file in files {
            for item in &file.items {
                let Item::ClassItem(decl) = item else {
                    continue;
                };
                let key = Self::class_key(decl);
                if self.classes.contains_key(&key) {
                    continue;
                }

                let parent = if let Some(machine) = &decl.state_machine_of {
                    Some(
                        decl.parent
                            .as_deref()
                            .map(|parent| Self::state_class_key(machine, parent))
                            .unwrap_or_else(|| "CScriptableState".to_owned()),
                    )
                } else if decl.parent.is_none()
                    && !decl.is_struct
                    && decl.name != "IScriptable"
                    && decl.name != "ISerializable"
                {
                    Some(
                        if decl.name == "CObject" {
                            "IScriptable"
                        } else {
                            "CObject"
                        }
                        .to_owned(),
                    )
                } else {
                    decl.parent.clone()
                };

                let mut info = ClassInfo::new(
                    key.clone(),
                    key.clone(),
                    parent,
                    decl.is_struct,
                    self.classes.len(),
                );
                info.short_name = decl.name.clone();
                info.state_machine = decl.state_machine_of.clone();
                info.state_parent_name = if decl.state_machine_of.is_some() {
                    decl.parent.clone()
                } else {
                    None
                };
                self.classes.insert(key, info);
            }
        }
    }

    pub fn resolve_state_parents(&mut self) {
        let keys: Vec<String> = self.classes.keys().map(str::to_owned).collect();
        for key in keys {
            let Some(info) = self.classes.get(&key).cloned() else {
                continue;
            };
            let Some(machine) = info.state_machine.as_deref() else {
                continue;
            };
            let wanted = info
                .state_parent_name
                .as_deref()
                .unwrap_or(&info.short_name)
                .to_owned();
            let mut current = Some(machine.to_owned());
            for _ in 0..=64 {
                let Some(current_name) = current else { break };
                let candidate = Self::state_class_key(&current_name, &wanted);
                if candidate != info.name && self.classes.contains_key(&candidate) {
                    if let Some(target) = self.classes.get_mut(&key) {
                        target.parent = Some(candidate);
                    }
                    break;
                }
                current = self
                    .classes
                    .get(&current_name)
                    .and_then(|parent| parent.parent.clone());
            }
        }
    }

    pub fn add_members<F>(&mut self, files: &[SourceFile], mut problem: F)
    where
        F: FnMut(&SourceFile, String),
    {
        for file in files {
            for item in &file.items {
                if let Err(error) = self.add_members_of(item) {
                    problem(file, error.message);
                }
            }
        }
    }

    fn add_members_of(&mut self, item: &Item) -> Result<(), CompileException> {
        match item {
            Item::ClassItem(decl) => {
                let key = Self::class_key(decl);
                for field in &decl.fields {
                    let ty = self.resolve(&field.type_ref)?;
                    for name in &field.names {
                        self.add_field(
                            &key,
                            name,
                            ty.clone(),
                            field.is_binding,
                            field.specifiers.is_import,
                            field.specifiers.is_const || field.is_binding,
                            field.specifiers.visibility,
                        );
                    }
                }
                for method in &decl.methods {
                    let info = self.function_info_of(method, Some(&key))?;
                    if let Some(class) = self.classes.get_mut(&key) {
                        class.methods.try_insert(method.name.clone(), info);
                    }
                }
            }
            Item::FunctionItem(decl) => match decl.annotation.as_ref() {
                None => {
                    let info = self.function_info_of(decl, None)?;
                    self.functions.try_insert(decl.name.clone(), info);
                }
                Some(annotation) if annotation.kind == AnnotationKind::AddMethod => {
                    if let Some(class_name) = annotation.class.as_deref() {
                        if !self.classes.contains_key(class_name) {
                            return Err(CompileException::new(format!(
                                "@addMethod: unknown class {class_name}"
                            )));
                        }
                        let info = self.function_info_of(decl, Some(class_name))?;
                        if let Some(class) = self.classes.get_mut(class_name) {
                            class.methods.insert(decl.name.clone(), info);
                        }
                    }
                }
                _ => {}
            },
            Item::FieldItem(field) => {
                if let Some(class_name) = field
                    .annotation
                    .as_ref()
                    .and_then(|annotation| annotation.class.as_deref())
                {
                    let class_name = class_name.to_owned();
                    let ty = self.resolve(&field.type_ref)?;
                    for name in &field.names {
                        self.add_field(
                            &class_name,
                            name,
                            ty.clone(),
                            false,
                            false,
                            field.specifiers.is_const,
                            field.specifiers.visibility,
                        );
                    }
                }
            }
            Item::EnumItem(_) => {}
        }
        Ok(())
    }

    pub fn add_rtti_enums(&mut self, rtti: &Rtti) {
        for native in &rtti.enums {
            if self.enums.contains_key(&native.name) {
                continue;
            }
            for (member, _) in &native.options {
                self.enum_members
                    .try_insert(member.clone(), native.name.clone());
            }
            self.enums.insert(
                native.name.clone(),
                EnumInfo {
                    name: native.name.clone(),
                    values: native.options.clone(),
                    is_script: false,
                },
            );
        }
    }

    /// Native metadata fills gaps left by script declarations.
    pub fn add_rtti_classes(&mut self, rtti: &Rtti) {
        for simple in &rtti.simple_types {
            self.simple_types.insert(simple.clone());
        }
        for native in &rtti.classes {
            if self.classes.contains_key(&native.name) {
                continue;
            }
            let info = ClassInfo::new(
                native.name.clone(),
                native.name.clone(),
                native.base.clone(),
                native.is_struct(),
                self.classes.len(),
            );
            self.classes.insert(native.name.clone(), info);
        }
    }

    /// Imported fields use their native types and retain the declaring ancestor as owner.
    pub fn add_rtti_properties(&mut self, rtti: &Rtti) {
        let mut declared: OrderedMap<(Option<String>, HashSet<String>)> = OrderedMap::new();
        for class in &rtti.classes {
            if !declared.contains_key(&class.name) {
                declared.insert(
                    class.name.clone(),
                    (
                        class.base.clone(),
                        class
                            .properties
                            .iter()
                            .map(|(name, _)| name.clone())
                            .collect(),
                    ),
                );
            }
        }

        for native in &rtti.classes {
            for (name, type_name) in &native.properties {
                let mut current = declared
                    .get(&native.name)
                    .and_then(|(base, _)| base.clone());
                let mut inherited = false;
                for _ in 0..64 {
                    let Some(parent) = current else { break };
                    let Some((base, properties)) = declared.get(&parent) else {
                        break;
                    };
                    if properties.contains(name) {
                        inherited = true;
                        break;
                    }
                    current = base.clone();
                }
                if inherited {
                    continue;
                }

                let parent = self
                    .classes
                    .get(&native.name)
                    .and_then(|info| info.parent.clone());
                if parent
                    .as_deref()
                    .is_some_and(|parent| self.find_field(parent, name).is_some())
                {
                    continue;
                }
                let actual = self.resolve_rtti(type_name);
                let previous = self
                    .classes
                    .get(&native.name)
                    .and_then(|owner| owner.fields.get(name))
                    .cloned();
                if let Some(previous) = previous {
                    if previous.is_import
                        && actual.native_name.is_some()
                        && same_shape(&previous.ty, &actual)
                    {
                        if let Some(owner) = self.classes.get_mut(&native.name) {
                            if let Some(field) = owner.fields.get_mut(name) {
                                field.ty = actual;
                            }
                        }
                    } else {
                        self.add_field(
                            &native.name,
                            name,
                            actual,
                            false,
                            false,
                            false,
                            Visibility::Default,
                        );
                    }
                } else {
                    self.add_field(
                        &native.name,
                        name,
                        actual,
                        false,
                        false,
                        false,
                        Visibility::Default,
                    );
                }
            }
        }
    }

    /// Missing native signatures are opaque declarations; their arguments are not type-checked.
    pub fn add_rtti_functions(&mut self, rtti: &Rtti) {
        for name in &rtti.global_functions {
            self.functions
                .try_insert(name.clone(), opaque_function(name, None));
        }
        for native in &rtti.classes {
            if !self.classes.contains_key(&native.name) {
                continue;
            }
            for name in &native.methods {
                if self.find_method(&native.name, name).is_none() {
                    if let Some(class) = self.classes.get_mut(&native.name) {
                        class
                            .methods
                            .insert(name.clone(), opaque_function(name, Some(&native.name)));
                    }
                }
            }
        }
    }

    fn resolve_rtti(&self, name: &str) -> Ty {
        if let Some(rest) = name.strip_prefix("array:") {
            let mut parts = rest.splitn(3, ',');
            let _version = parts.next();
            let _flags = parts.next();
            let element_name = parts.next().unwrap_or(rest);
            let mut ty = Ty::array_of(self.resolve_rtti(element_name));
            ty.native_name = Some(name.to_owned());
            return ty;
        }
        if let Some(rest) = name.strip_prefix("map:") {
            let parts: Vec<&str> = rest.splitn(4, ',').collect();
            if parts.len() == 4 {
                return Ty::map_of(self.resolve_rtti(parts[2]), self.resolve_rtti(parts[3]));
            }
            return Ty::primitive(name);
        }
        if let Some(class) = name
            .strip_prefix("handle:")
            .or_else(|| name.strip_prefix("ptr:"))
        {
            return Ty::class(class);
        }
        match self.resolve(&TypeRef::new(name)) {
            Ok(ty) if ty.kind == TyKind::Class && !self.classes.contains_key(&ty.name) => {
                Ty::primitive(ty.name)
            }
            Ok(ty) => ty,
            Err(_) => Ty::primitive(name),
        }
    }

    fn add_field(
        &mut self,
        class_name: &str,
        name: &str,
        ty: Ty,
        bindable: bool,
        is_import: bool,
        is_const: bool,
        visibility: Visibility,
    ) {
        let Some(class) = self.classes.get_mut(class_name) else {
            return;
        };
        if class.fields.contains_key(name) {
            return;
        }
        class.field_order.push(name.to_owned());
        class.fields.insert(
            name,
            FieldInfo {
                name: name.to_owned(),
                ty,
                owner: class_name.to_owned(),
                is_bindable: bindable,
                is_import,
                is_const,
                visibility,
            },
        );
    }

    pub fn function_info_of(
        &self,
        declaration: &FunctionDecl,
        owner: Option<&str>,
    ) -> Result<FunctionInfo, CompileException> {
        let result = (|| {
            let mut params = Vec::with_capacity(declaration.params.len());
            for param in &declaration.params {
                params.push(ParamInfo {
                    name: param.name.clone(),
                    ty: self.resolve(&param.type_ref)?,
                    is_optional: param.is_optional,
                    is_out: param.is_out,
                });
            }
            let return_type = self.return_type_of(declaration)?;
            Ok(FunctionInfo {
                name: declaration.name.clone(),
                owner: owner.map(str::to_owned),
                params,
                return_type,
                specifiers: declaration.specifiers.clone(),
                is_opaque: false,
            })
        })();
        result.map_err(|error: CompileException| {
            CompileException::new(format!("{}: {}", declaration.name, error.message))
        })
    }

    pub fn return_type_of(&self, declaration: &FunctionDecl) -> Result<Ty, CompileException> {
        let declared = match &declaration.return_type {
            Some(type_ref) => self.resolve(type_ref)?,
            None => Ty::void(),
        };
        // Events keep their implicit Boolean return even when written with : void.
        if declaration.specifiers.is_event && declared.kind == TyKind::Void {
            Ok(Ty::bool())
        } else {
            Ok(declared)
        }
    }

    pub fn resolve(&self, type_ref: &TypeRef) -> Result<Ty, CompileException> {
        if type_ref.name == "set" && !type_ref.args.is_empty() {
            return Err(CompileException::new(
                "Generic set<T> is not supported by the qualified Remastered 5.x toolchain. Keep this source for a toolchain that supports it.",
            ));
        }
        if type_ref.name == "array" {
            let Some(element) = type_ref.args.first() else {
                return Err(CompileException::new("array without an element type"));
            };
            return Ok(Ty::array_of(self.resolve(element)?));
        }
        if type_ref.name == "map" {
            if type_ref.args.len() != 2 {
                return Err(CompileException::new(
                    "map requires a key type and a value type",
                ));
            }
            return Ok(Ty::map_of(
                self.resolve(&type_ref.args[0])?,
                self.resolve(&type_ref.args[1])?,
            ));
        }
        let primitive = match type_ref.name.as_str() {
            "void" => Some(Ty::void()),
            "bool" | "Bool" => Some(Ty::bool()),
            "int" | "Int32" => Some(Ty::int()),
            "float" | "Float" => Some(Ty::float()),
            "byte" | "Uint8" => Some(Ty::byte()),
            "string" | "String" => Some(Ty::string()),
            "name" | "CName" => Some(Ty::name_type()),
            "Uint64" | "Int8" | "Int16" | "Uint16" | "Uint32" | "Int64" | "Double" => {
                Some(Ty::primitive(type_ref.name.clone()))
            }
            _ => None,
        };
        if let Some(ty) = primitive {
            return Ok(ty);
        }
        if self.simple_types.contains(&type_ref.name) && !self.classes.contains_key(&type_ref.name)
        {
            return Ok(Ty::primitive(type_ref.name.clone()));
        }
        if self.enums.contains_key(&type_ref.name) {
            return Ok(Ty::enumeration(type_ref.name.clone()));
        }
        if let Some(class) = self.classes.get(&type_ref.name) {
            return Ok(if class.is_struct {
                Ty::structure(type_ref.name.clone())
            } else {
                Ty::class(type_ref.name.clone())
            });
        }
        Ok(if type_ref.args.is_empty() {
            Ty::class(type_ref.name.clone())
        } else {
            Ty::primitive(type_ref.name.clone())
        })
    }

    /// Find imported fields on their native declaring class.
    pub fn find_field(&self, class_name: &str, name: &str) -> Option<&FieldInfo> {
        let mut found = None;
        let mut current = Some(class_name);
        for _ in 0..=64 {
            let Some(key) = current else { break };
            let Some(info) = self.classes.get(key) else {
                break;
            };
            if let Some(field) = info.fields.get(name) {
                if !field.is_import {
                    return Some(field);
                }
                found = Some(field);
            }
            current = info.parent.as_deref();
        }
        found
    }

    pub fn find_method(&self, class_name: &str, name: &str) -> Option<&FunctionInfo> {
        let mut current = Some(class_name);
        for _ in 0..=64 {
            let Some(key) = current else { break };
            let Some(info) = self.classes.get(key) else {
                return None;
            };
            if let Some(method) = info.methods.get(name) {
                return Some(method);
            }
            current = info.parent.as_deref();
        }
        None
    }

    pub fn is_subclass(&self, class_name: &str, ancestor: &str) -> bool {
        let mut current = Some(class_name);
        for _ in 0..=64 {
            let Some(key) = current else { break };
            if key == ancestor {
                return true;
            }
            current = self
                .classes
                .get(key)
                .and_then(|info| info.parent.as_deref());
        }
        false
    }

    pub fn blob_name<'a>(&'a self, class_name: &'a str) -> &'a str {
        self.classes
            .get(class_name)
            .map(|info| info.blob_name.as_str())
            .unwrap_or(class_name)
    }
}

fn same_shape(left: &Ty, right: &Ty) -> bool {
    left.kind == right.kind
        && left.name == right.name
        && match (&left.element, &right.element) {
            (None, None) => true,
            (Some(a), Some(b)) => same_shape(a, b),
            _ => false,
        }
        && match (&left.key, &right.key) {
            (None, None) => true,
            (Some(a), Some(b)) => same_shape(a, b),
            _ => false,
        }
}

fn opaque_function(name: &str, owner: Option<&str>) -> FunctionInfo {
    FunctionInfo {
        name: name.to_owned(),
        owner: owner.map(str::to_owned),
        params: Vec::new(),
        return_type: Ty::void(),
        specifiers: FunctionSpecifiers::default(),
        is_opaque: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{ClassDecl, EnumDecl};

    fn source(items: Vec<Item>) -> SourceFile {
        SourceFile::new("test.ws", items)
    }

    #[test]
    fn resolves_primitives_collections_and_known_classes() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Actor",
            ClassInfo::new("Actor".into(), "Actor".into(), None, false, 0),
        );
        symbols.enums.insert(
            "Mode",
            EnumInfo {
                name: "Mode".into(),
                values: vec![],
                is_script: true,
            },
        );
        assert_eq!(
            symbols.resolve(&TypeRef::new("int")).unwrap().rtti_name(),
            "Int32"
        );
        assert_eq!(
            symbols.resolve(&TypeRef::new("Actor")).unwrap().kind,
            TyKind::Class
        );
        assert_eq!(
            symbols.resolve(&TypeRef::new("Mode")).unwrap().kind,
            TyKind::Enum
        );
        let array = TypeRef::with_args("array", vec![TypeRef::new("Actor")]);
        assert_eq!(
            symbols.resolve(&array).unwrap().rtti_name(),
            "array:2,0,Actor"
        );
    }

    #[test]
    fn type_registration_uses_project_order_and_state_keys() {
        let mut state = ClassDecl::default();
        state.name = "Idle".into();
        state.state_machine_of = Some("Player".into());
        let mut player = ClassDecl::default();
        player.name = "Player".into();
        let files = [source(vec![
            Item::ClassItem(player),
            Item::ClassItem(state),
        ])];
        let mut symbols = Symbols::default();
        symbols.add_type_names(&files);
        assert!(symbols.classes.contains_key("Player"));
        assert!(symbols.classes.contains_key("PlayerStateIdle"));
        assert_eq!(
            symbols
                .classes
                .get("PlayerStateIdle")
                .unwrap()
                .parent
                .as_deref(),
            Some("CScriptableState")
        );
    }

    #[test]
    fn script_enum_values_follow_explicit_maximum() {
        let declaration = EnumDecl {
            name: "State".into(),
            members: vec![
                ("A".into(), None),
                ("B".into(), Some(5)),
                ("C".into(), None),
            ],
            lines: vec![1, 2, 3],
        };
        let mut symbols = Symbols::default();
        symbols.add_enums(&[source(vec![Item::EnumItem(declaration)])], true);
        assert_eq!(
            symbols.enums.get("State").unwrap().values,
            vec![("A".into(), 0), ("B".into(), 5), ("C".into(), 6),]
        );
    }

    #[test]
    fn enum_extensions_preserve_existing_values_and_report_conflicts() {
        let mut symbols = Symbols::default();
        symbols.enums.insert(
            "Mode",
            EnumInfo {
                name: "Mode".into(),
                values: vec![("Existing".into(), 0), ("Occupied".into(), 2)],
                is_script: false,
            },
        );
        let extension = EnumDecl {
            name: "Mode".into(),
            members: vec![
                ("Existing".into(), Some(1)),
                ("Added".into(), None),
                ("Conflicting".into(), Some(9)),
            ],
            lines: vec![4, 5, 6],
        };
        let file = source(vec![Item::EnumItem(extension)]);
        let mut diagnostics = Vec::new();
        symbols
            .extend_enums(
                &[file],
                Some(|source: &SourceFile, line, message| {
                    diagnostics.push((source.path.clone(), line, message));
                }),
            )
            .unwrap();
        assert_eq!(
            symbols.enums.get("Mode").unwrap().values,
            vec![
                ("Existing".into(), 0),
                ("Occupied".into(), 2),
                ("Added".into(), 1),
            ]
        );
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(diagnostics[0].1, 4);
        assert_eq!(diagnostics[1].1, 6);
    }

    #[test]
    fn inherited_lookup_prefers_script_override_and_respects_depth() {
        let mut symbols = Symbols::default();
        let mut parent = ClassInfo::new("Base".into(), "Base".into(), None, false, 0);
        parent.fields.insert(
            "health",
            FieldInfo {
                name: "health".into(),
                ty: Ty::int(),
                owner: "Base".into(),
                is_bindable: false,
                is_import: true,
                is_const: false,
                visibility: Visibility::Default,
            },
        );
        let mut child = ClassInfo::new(
            "Child".into(),
            "Child".into(),
            Some("Base".into()),
            false,
            1,
        );
        child.fields.insert(
            "health",
            FieldInfo {
                name: "health".into(),
                ty: Ty::float(),
                owner: "Child".into(),
                is_bindable: false,
                is_import: false,
                is_const: false,
                visibility: Visibility::Default,
            },
        );
        symbols.classes.insert("Base", parent);
        symbols.classes.insert("Child", child);
        assert_eq!(
            symbols.find_field("Child", "health").unwrap().ty.kind,
            TyKind::Float
        );
        assert!(symbols.is_subclass("Child", "Base"));
    }

    #[test]
    fn rtti_properties_keep_native_owner_and_skip_inherited_duplicates() {
        let rtti = Rtti {
            classes: vec![
                crate::rtti::RttiClass {
                    name: "Base".into(),
                    base: None,
                    properties: vec![("id".into(), "Int32".into())],
                    methods: vec![],
                },
                crate::rtti::RttiClass {
                    name: "Child".into(),
                    base: Some("Base".into()),
                    properties: vec![
                        ("id".into(), "Int32".into()),
                        ("label".into(), "String".into()),
                    ],
                    methods: vec![],
                },
            ],
            ..Rtti::default()
        };
        let mut symbols = Symbols::default();
        symbols.add_rtti_classes(&rtti);
        symbols.add_rtti_properties(&rtti);
        assert!(symbols
            .classes
            .get("Child")
            .unwrap()
            .fields
            .get("id")
            .is_none());
        assert_eq!(
            symbols
                .classes
                .get("Child")
                .unwrap()
                .fields
                .get("label")
                .unwrap()
                .owner,
            "Child"
        );
    }
}
