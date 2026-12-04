//! Stable compiler string/type/function table construction ported from
//! `Standalone/Tables.cs`.

use crate::symbols::{Symbols, Ty, TyKind};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum TypeKind {
    Simple = 0,
    Enum = 1,
    Class = 2,
    Array = 3,
    Handle = 7,
    Fundamental = 11,
    Map = 12,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tables {
    pub strings: Vec<String>,
    /// (name string index, type kind)
    pub import_types: Vec<(i32, i32)>,
    /// (name string index, scope type index; -1 means global)
    pub import_functions: Vec<(i32, i32)>,
    string_index: HashMap<String, i32>,
    type_index: HashMap<String, i32>,
    function_index: HashMap<(String, Option<String>), i32>,
}

impl Tables {
    pub const NO_TYPE: i32 = -1;

    /// Assign a string-table index on first use.
    pub fn name(&mut self, value: &str) -> i32 {
        if let Some(index) = self.string_index.get(value) {
            return *index;
        }
        let index = self.strings.len() as i32;
        self.strings.push(value.to_owned());
        self.string_index.insert(value.to_owned(), index);
        index
    }

    pub fn import_type_named(&mut self, name: &str, kind: TypeKind) -> i32 {
        if let Some(index) = self.type_index.get(name) {
            return *index;
        }
        let index = self.import_types.len() as i32;
        let name_index = self.name(name);
        self.import_types.push((name_index, kind as i32));
        self.type_index.insert(name.to_owned(), index);
        index
    }

    /// Preserve `NativeName` when it is available from compiled metadata.
    pub fn import_type(&mut self, ty: &Ty, symbols: &Symbols) -> i32 {
        let kind = match ty.kind {
            TyKind::Primitive if symbols.simple_types.contains(&ty.name) => TypeKind::Simple,
            TyKind::Bool | TyKind::Int | TyKind::Float | TyKind::Byte | TyKind::Primitive => {
                TypeKind::Fundamental
            }
            TyKind::String | TyKind::Name | TyKind::Void | TyKind::Null => TypeKind::Simple,
            TyKind::Enum => TypeKind::Enum,
            TyKind::Map => TypeKind::Map,
            TyKind::Struct => TypeKind::Class,
            TyKind::Class => TypeKind::Handle,
            _ => TypeKind::Array,
        };
        let name = ty.native_name.clone().unwrap_or_else(|| match ty.kind {
            TyKind::Class => format!("handle:{}", symbols.blob_name(&ty.name)),
            TyKind::Array => format!(
                "array:2,0,{}",
                Self::import_element_name(ty.element.as_deref().expect("array element"), symbols)
            ),
            TyKind::Map => format!(
                "map:2,0,{},{}",
                Self::import_element_name(ty.key.as_deref().expect("map key"), symbols),
                Self::import_element_name(ty.element.as_deref().expect("map value"), symbols)
            ),
            _ => ty.rtti_name(),
        });
        self.import_type_named(&name, kind)
    }

    pub fn class_type(&mut self, class_name: &str, symbols: &Symbols) -> i32 {
        self.import_type_named(symbols.blob_name(class_name), TypeKind::Class)
    }

    pub fn import_function(
        &mut self,
        name: &str,
        scope_class: Option<&str>,
        symbols: &Symbols,
    ) -> i32 {
        let scope_name = scope_class.map(|class_name| symbols.blob_name(class_name).to_owned());
        let key = (name.to_owned(), scope_name.clone());
        if let Some(index) = self.function_index.get(&key) {
            return *index;
        }
        let index = self.import_functions.len() as i32;
        let name_index = self.name(name);
        let scope_index = match scope_name.as_deref() {
            Some(scope) => self.class_type(scope, symbols),
            None => Self::NO_TYPE,
        };
        self.import_functions.push((name_index, scope_index));
        self.function_index.insert(key, index);
        index
    }

    fn import_element_name(ty: &Ty, symbols: &Symbols) -> String {
        ty.native_name.clone().unwrap_or_else(|| match ty.kind {
            TyKind::Class => format!("handle:{}", symbols.blob_name(&ty.name)),
            TyKind::Array => format!(
                "array:2,0,{}",
                Self::import_element_name(ty.element.as_deref().expect("array element"), symbols)
            ),
            TyKind::Map => format!(
                "map:2,0,{},{}",
                Self::import_element_name(ty.key.as_deref().expect("map key"), symbols),
                Self::import_element_name(ty.element.as_deref().expect("map value"), symbols)
            ),
            _ => ty.rtti_name(),
        })
    }

    pub fn definition_type_name(ty: &Ty, symbols: &Symbols) -> String {
        match ty.kind {
            TyKind::Class | TyKind::Struct => symbols.blob_name(&ty.name).to_owned(),
            TyKind::Array => format!(
                "array:2,0,{}",
                Self::definition_type_name(ty.element.as_deref().expect("array element"), symbols)
            ),
            TyKind::Map => format!(
                "map:2,0,{},{}",
                Self::definition_type_name(ty.key.as_deref().expect("map key"), symbols),
                Self::definition_type_name(ty.element.as_deref().expect("map value"), symbols)
            ),
            _ => ty.rtti_name(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::{ClassInfo, Symbols};

    #[test]
    fn string_and_type_indices_are_assigned_once_in_first_use_order() {
        let mut tables = Tables::default();
        assert_eq!(tables.name("alpha"), 0);
        assert_eq!(tables.name("beta"), 1);
        assert_eq!(tables.name("alpha"), 0);
        assert_eq!(tables.import_type_named("Int32", TypeKind::Fundamental), 0);
        assert_eq!(tables.import_type_named("String", TypeKind::Simple), 1);
        assert_eq!(tables.import_type_named("Int32", TypeKind::Simple), 0);
        assert_eq!(tables.strings, vec!["alpha", "beta", "Int32", "String"]);
    }

    #[test]
    fn import_types_preserve_native_names_and_class_blob_names() {
        let mut symbols = Symbols::default();
        let mut class = ClassInfo::new("Player".into(), "CPlayer".into(), None, false, 0);
        class.blob_name = "CPlayer".into();
        symbols.classes.insert("Player", class);
        let mut tables = Tables::default();
        let index = tables.import_type(&Ty::class("Player"), &symbols);
        assert_eq!(
            tables.import_types[index as usize].1,
            TypeKind::Handle as i32
        );
        assert_eq!(tables.strings[0], "handle:CPlayer");

        let mut native = Ty::array_of(Ty::int());
        native.native_name = Some("array:2,7,NativeInt".into());
        let native_index = tables.import_type(&native, &symbols);
        assert_eq!(
            tables.strings[tables.import_types[native_index as usize].0 as usize],
            "array:2,7,NativeInt"
        );
    }

    #[test]
    fn import_function_keys_include_resolved_scope() {
        let mut symbols = Symbols::default();
        symbols.classes.insert(
            "Player",
            ClassInfo::new("Player".into(), "CPlayer".into(), None, false, 0),
        );
        let mut tables = Tables::default();
        let global = tables.import_function("Tick", None, &symbols);
        let method = tables.import_function("Tick", Some("Player"), &symbols);
        assert_ne!(global, method);
        assert_eq!(
            tables.import_function("Tick", Some("Player"), &symbols),
            method
        );
        assert_eq!(tables.import_functions[global as usize].1, Tables::NO_TYPE);
        assert_eq!(
            tables.strings[tables.import_functions[method as usize].0 as usize],
            "Tick"
        );
    }
}
