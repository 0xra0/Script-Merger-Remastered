//! Declaration and dependency extraction from compiled `.rsblob` files.
//!
//! This mirrors `WSCompiler.Core/BlobReferences.cs`: blobs used as references
//! contribute declarations and symbol dependencies, but never contribute
//! emitted bytecode to the project being compiled.

use crate::ast::{
    Annotation, AnnotationKind, ClassDecl, EnumDecl, FieldDecl, FieldSpecifiers, FunctionDecl,
    FunctionSpecifiers, Item, Param, SourceFile, TypeRef, Visibility,
};
use crate::bytecode::{decode, Op};
use crate::script_blob::{ScriptBlob, ScriptFunction, ScriptProperty};
use crate::script_type_names::format_type;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobReferenceError(pub String);

impl fmt::Display for BlobReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for BlobReferenceError {}

impl From<crate::script_blob::BlobError> for BlobReferenceError {
    fn from(value: crate::script_blob::BlobError) -> Self {
        Self(value.to_string())
    }
}

impl From<crate::bytecode::BytecodeError> for BlobReferenceError {
    fn from(value: crate::bytecode::BytecodeError) -> Self {
        Self(value.to_string())
    }
}

impl From<crate::script_type_names::TypeNameError> for BlobReferenceError {
    fn from(value: crate::script_type_names::TypeNameError) -> Self {
        Self(value.to_string())
    }
}

/// Reads a blob and converts its declaration tables to source-level AST items.
pub fn read(path: impl AsRef<Path>) -> Result<SourceFile, BlobReferenceError> {
    let blob = ScriptBlob::open(path).map_err(BlobReferenceError::from)?;
    read_blob(&blob)
}

/// Reads a blob from memory. `identity` is retained as the resulting source path.
pub fn read_bytes(
    data: &[u8],
    identity: impl Into<String>,
) -> Result<SourceFile, BlobReferenceError> {
    let blob = ScriptBlob::from_bytes(data, identity).map_err(BlobReferenceError::from)?;
    read_blob(&blob)
}

/// Converts the declaration tables in an already decoded blob.
pub fn read_blob(blob: &ScriptBlob) -> Result<SourceFile, BlobReferenceError> {
    let mut items = Vec::new();

    for enumeration in &blob.enums {
        items.push(Item::EnumItem(EnumDecl {
            name: enumeration.name.clone(),
            members: enumeration
                .members
                .iter()
                .map(|(name, value)| {
                    (
                        name.clone(),
                        if *value == i32::MAX {
                            None
                        } else {
                            Some(i64::from(*value))
                        },
                    )
                })
                .collect(),
            lines: Vec::new(),
        }));
    }

    for structure in &blob.structs {
        items.push(Item::ClassItem(ClassDecl {
            name: structure.name.clone(),
            is_struct: true,
            is_import: structure.flags & 2 != 0,
            fields: structure
                .properties
                .iter()
                .map(field)
                .collect::<Result<Vec<_>, _>>()?,
            ..ClassDecl::default()
        }));
    }

    for class in &blob.classes {
        items.push(Item::ClassItem(ClassDecl {
            name: class.name.clone(),
            parent: (!class.base.is_empty()).then(|| class.base.clone()),
            state_machine_of: class.is_state.then(|| class.state_of.clone()),
            is_import: class.flags & 2 != 0,
            is_abstract: class.flags & 1 != 0,
            is_state_machine: class.flags & 0x400 != 0,
            fields: class
                .properties
                .iter()
                .map(field)
                .collect::<Result<Vec<_>, _>>()?,
            methods: class
                .functions
                .iter()
                .map(function)
                .collect::<Result<Vec<_>, _>>()?,
            ..ClassDecl::default()
        }));
    }

    for global in &blob.globals {
        items.push(Item::FunctionItem(function(global)?));
    }

    for added in &blob.added_methods {
        let mut declaration = function(added)?;
        declaration.annotation = Some(Annotation::new(
            AnnotationKind::AddMethod,
            Some(added.owner.clone()),
            0,
        ));
        items.push(Item::FunctionItem(declaration));
    }

    for added in &blob.added_fields {
        let mut declaration = field(added)?;
        declaration.annotation = Some(Annotation::new(
            AnnotationKind::AddField,
            Some(added.owner.clone()),
            0,
        ));
        items.push(Item::FieldItem(declaration));
    }

    Ok(SourceFile::new(blob.file_path.clone(), items))
}

/// Returns all declaration and bytecode-linked symbol keys referenced by a blob.
/// The vector preserves first-seen order while deduplicating with ordinal string
/// equality, matching the C# `HashSet<string>(StringComparer.Ordinal)` semantics.
pub fn linked_symbols(path: impl AsRef<Path>) -> Result<Vec<String>, BlobReferenceError> {
    let blob = ScriptBlob::open(path).map_err(BlobReferenceError::from)?;
    linked_symbols_blob(&blob)
}

pub fn linked_symbols_bytes(
    data: &[u8],
    identity: impl Into<String>,
) -> Result<Vec<String>, BlobReferenceError> {
    let blob = ScriptBlob::from_bytes(data, identity).map_err(BlobReferenceError::from)?;
    linked_symbols_blob(&blob)
}

pub fn linked_symbols_blob(blob: &ScriptBlob) -> Result<Vec<String>, BlobReferenceError> {
    let mut result = OrderedStringSet::default();

    for declaration in &blob.classes {
        for owner in [&declaration.name, &declaration.base, &declaration.state_of] {
            if !owner.is_empty() {
                result.insert(format!("owner:{owner}"));
            }
        }
    }

    for function in blob.all_functions() {
        if !function.owner.is_empty() {
            result.insert(format!("owner:{}", function.owner));
        }
    }

    for (raw_type, _) in &blob.types {
        add_type(&mut result, &type_ref(raw_type)?);
    }

    for (name, owner_type) in &blob.function_refs {
        let owner = owner_type_name(blob, *owner_type)?.unwrap_or_default();
        result.insert(format!(
            "function:{}{}",
            if owner.is_empty() {
                String::new()
            } else {
                format!("{owner}.")
            },
            name
        ));
    }

    for (name, owner_type, _) in &blob.imported_properties {
        if let Some(owner) = owner_type_name(blob, *owner_type)? {
            if !owner.is_empty() {
                result.insert(format!("field:{owner}.{name}"));
            }
        }
    }

    for function in blob.all_functions() {
        for instruction in decode(&function.code)? {
            if matches!(instruction.op, Op::VirtualFunc | Op::VirtualParentFunc)
                && instruction.args.len() > 2
            {
                let index = instruction.args[2];
                let name = usize::try_from(index)
                    .ok()
                    .and_then(|index| blob.names.get(index))
                    .ok_or_else(|| {
                        BlobReferenceError(
                            "A compiled call has an invalid name reference.".to_owned(),
                        )
                    })?;
                result.insert(format!("method:{name}"));
            }
        }
    }

    for function in blob
        .wrapped
        .iter()
        .chain(blob.replaced.iter())
        .chain(blob.replaced_globals.iter())
    {
        result.insert(format!(
            "function:{}{}",
            if function.owner.is_empty() {
                String::new()
            } else {
                format!("{}.", function.owner)
            },
            function.name
        ));
    }

    Ok(result.items)
}

/// Convert an engine type-table name into the source AST representation.
/// Handle and pointer prefixes intentionally strip only one prefix, as in C#.
pub fn type_ref(raw: &str) -> Result<TypeRef, BlobReferenceError> {
    if raw.starts_with("handle:") || raw.starts_with("ptr:") {
        let (_, rest) = raw
            .split_once(':')
            .ok_or_else(|| BlobReferenceError(format!("Invalid reference type: {raw}")))?;
        return Ok(TypeRef::new(rest));
    }

    if raw.starts_with("array:") {
        let parts = split_three(raw)?;
        return Ok(TypeRef::with_args("array", vec![type_ref(parts.2)?]));
    }

    if raw.starts_with("map:") {
        let parts = split_three(raw)?;
        let rest = parts.2;
        let split = type_end(rest, 0)?;
        if split >= rest.len() || rest.as_bytes()[split] != b',' {
            return Err(BlobReferenceError(format!(
                "Invalid map reference type: {raw}"
            )));
        }
        return Ok(TypeRef::with_args(
            "map",
            vec![type_ref(&rest[..split])?, type_ref(&rest[split + 1..])?],
        ));
    }

    Ok(TypeRef::new(raw))
}

fn split_three(raw: &str) -> Result<(&str, &str, &str), BlobReferenceError> {
    let first = raw
        .find(',')
        .ok_or_else(|| BlobReferenceError(format!("Invalid reference type: {raw}")))?;
    let second_rel = raw[first + 1..]
        .find(',')
        .ok_or_else(|| BlobReferenceError(format!("Invalid reference type: {raw}")))?;
    let second = first + 1 + second_rel;
    Ok((&raw[..first], &raw[first + 1..second], &raw[second + 1..]))
}

fn type_end(text: &str, start: usize) -> Result<usize, BlobReferenceError> {
    let rest = text
        .get(start..)
        .ok_or_else(|| BlobReferenceError("Invalid nested reference type".to_owned()))?;

    if rest.starts_with("array:") || rest.starts_with("map:") {
        let first = text[start..]
            .find(',')
            .map(|offset| start + offset)
            .ok_or_else(|| BlobReferenceError("Invalid nested reference type".to_owned()))?;
        let second = text[first + 1..]
            .find(',')
            .map(|offset| first + 1 + offset)
            .ok_or_else(|| BlobReferenceError("Invalid nested reference type".to_owned()))?;
        let end = type_end(text, second + 1)?;
        if rest.starts_with("map:") && end < text.len() {
            type_end(text, end + 1)
        } else {
            Ok(end)
        }
    } else {
        Ok(text[start..]
            .find(',')
            .map(|offset| start + offset)
            .unwrap_or(text.len()))
    }
}

fn owner_type_name(
    blob: &ScriptBlob,
    owner_type: i32,
) -> Result<Option<String>, BlobReferenceError> {
    let Ok(index) = usize::try_from(owner_type) else {
        return Ok(None);
    };
    let Some((raw, _)) = blob.types.get(index) else {
        return Ok(None);
    };
    format_type(raw).map(Some).map_err(BlobReferenceError::from)
}

fn add_type(result: &mut OrderedStringSet, ty: &TypeRef) {
    result.insert(format!("type:{}", ty.name));
    result.insert(format!("enum:{}", ty.name));
    result.insert(format!("owner:{}", ty.name));
    for argument in &ty.args {
        add_type(result, argument);
    }
}

fn field(property: &ScriptProperty) -> Result<FieldDecl, BlobReferenceError> {
    let visibility = if property.flags & 0x10000 != 0 {
        Visibility::Private
    } else if property.flags & 0x20000 != 0 {
        Visibility::Protected
    } else if property.flags & 0x40000 != 0 {
        Visibility::Public
    } else {
        Visibility::Default
    };

    Ok(FieldDecl {
        names: vec![property.name.clone()],
        type_ref: type_ref(&property.type_name)?,
        specifiers: FieldSpecifiers {
            visibility,
            is_import: property.flags & 0x4000 != 0,
            is_const: property.flags & 2 != 0,
            is_saved: property.flags & 0x8000 != 0,
            ..FieldSpecifiers::default()
        },
        annotation: None,
        initializer: None,
        line: 0,
        is_binding: property.flags & 0x80000 != 0,
        binding: None,
    })
}

fn function(source: &ScriptFunction) -> Result<FunctionDecl, BlobReferenceError> {
    let params = source
        .params
        .iter()
        .map(|parameter| {
            Ok(Param {
                name: parameter.name.clone(),
                type_ref: type_ref(&parameter.type_name)?,
                is_out: parameter.flags & 0x200 != 0,
                is_optional: parameter.flags & 0x400 != 0,
            })
        })
        .collect::<Result<Vec<_>, BlobReferenceError>>()?;

    let return_type = source
        .returns
        .first()
        .map(|property| type_ref(&property.type_name))
        .transpose()?;

    // 0x200 means no body. An empty body has no bytecode either, so retain an
    // empty body for functions whose flag or bytecode indicates implementation.
    let body = if source.flags & 0x200 == 0 || !source.code.is_empty() {
        Some(Vec::new())
    } else {
        None
    };

    Ok(FunctionDecl {
        name: source.name.clone(),
        specifiers: FunctionSpecifiers {
            is_import: source.flags & 1 != 0,
            is_final: source.flags & 0x10 != 0,
            is_event: source.flags & 0x20 != 0,
            is_latent: source.flags & 0x40 != 0,
            is_entry: source.flags & 0x80 != 0,
            is_exec: source.flags & 0x100 != 0,
            is_timer: source.flags & 0x400 != 0,
            is_story_scene: source.flags & 0x800 != 0,
            is_quest: source.flags & 0x1000 != 0,
            is_cleanup: source.flags & 0x2000 != 0,
            is_reward: source.flags & 0x20000 != 0,
            ..FunctionSpecifiers::default()
        },
        params,
        return_type,
        body,
        annotation: None,
        compiled_flags: None,
        line: 0,
        uses_wrapped_method: false,
    })
}

#[derive(Default)]
struct OrderedStringSet {
    seen: HashSet<String>,
    items: Vec<String>,
}

impl OrderedStringSet {
    fn insert(&mut self, value: String) {
        if self.seen.insert(value.clone()) {
            self.items.push(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_blob::{FunctionKind, ScriptClass, ScriptEnum, ScriptProperty, ScriptStruct};

    fn property(name: &str, raw_type: &str, flags: i32) -> ScriptProperty {
        ScriptProperty {
            name: name.to_owned(),
            flags,
            type_name: raw_type.to_owned(),
            owner: String::new(),
            hint: String::new(),
            binding: String::new(),
        }
    }

    #[test]
    fn converts_nested_array_and_map_reference_types() {
        assert_eq!(
            type_ref("array:2,0,map:2,0,Int32,String").unwrap(),
            TypeRef::with_args(
                "array",
                vec![TypeRef::with_args(
                    "map",
                    vec![TypeRef::new("Int32"), TypeRef::new("String")],
                )],
            )
        );
        assert_eq!(
            type_ref("map:2,0,array:2,0,Int32,String").unwrap(),
            TypeRef::with_args(
                "map",
                vec![
                    TypeRef::with_args("array", vec![TypeRef::new("Int32")]),
                    TypeRef::new("String"),
                ],
            )
        );
        assert_eq!(
            type_ref("map:2,0,map:2,0,Int32,String,Float").unwrap(),
            TypeRef::with_args(
                "map",
                vec![
                    TypeRef::with_args("map", vec![TypeRef::new("Int32"), TypeRef::new("String")]),
                    TypeRef::new("Float"),
                ],
            )
        );
    }

    #[test]
    fn strips_one_handle_or_pointer_prefix_without_recursive_interpretation() {
        assert_eq!(
            type_ref("handle:array:2,0,Int32").unwrap(),
            TypeRef::new("array:2,0,Int32")
        );
        assert_eq!(
            type_ref("ptr:handle:CActor").unwrap(),
            TypeRef::new("handle:CActor")
        );
    }

    #[test]
    fn maps_field_flags_and_visibility_exactly() {
        let declaration = field(&property(
            "health",
            "Int32",
            0x80000 | 0x4000 | 2 | 0x8000 | 0x20000,
        ))
        .unwrap();
        assert_eq!(declaration.names, vec!["health"]);
        assert!(declaration.is_binding);
        assert!(declaration.specifiers.is_import);
        assert!(declaration.specifiers.is_const);
        assert!(declaration.specifiers.is_saved);
        assert_eq!(declaration.specifiers.visibility, Visibility::Protected);
    }

    #[test]
    fn reads_blob_tables_as_source_declarations_only() {
        let mut blob = ScriptBlob::default();
        blob.file_path = "reference.rsblob".to_owned();
        blob.enums.push(ScriptEnum {
            name: "EState".to_owned(),
            members: vec![("First".to_owned(), 0), ("Auto".to_owned(), i32::MAX)],
        });
        blob.structs.push(ScriptStruct {
            name: "SData".to_owned(),
            flags: 2,
            properties: vec![property("value", "Int32", 0)],
            defaults: Vec::new(),
        });
        blob.classes.push(ScriptClass {
            name: "CActor".to_owned(),
            base: "CObject".to_owned(),
            state_of: String::new(),
            is_state: false,
            flags: 1,
            properties: Vec::new(),
            functions: Vec::new(),
            defaults: Vec::new(),
        });

        let source = read_blob(&blob).unwrap();
        assert_eq!(source.path, "reference.rsblob");
        assert_eq!(source.items.len(), 3);
        let Item::EnumItem(enumeration) = &source.items[0] else {
            panic!("expected enum")
        };
        assert_eq!(enumeration.members[1].1, None);
        let Item::ClassItem(structure) = &source.items[1] else {
            panic!("expected struct")
        };
        assert!(structure.is_struct);
        assert!(structure.is_import);
        let Item::ClassItem(class) = &source.items[2] else {
            panic!("expected class")
        };
        assert_eq!(class.parent.as_deref(), Some("CObject"));
        assert!(class.is_abstract);
    }

    #[test]
    fn maps_function_body_presence_and_compiled_flags() {
        let mut function_with_body = ScriptFunction {
            name: "Implemented".to_owned(),
            owner: String::new(),
            flags: 0x10 | 0x20 | 0x80 | 0x20000,
            returns: vec![property("__return", "Bool", 0)],
            params: vec![property("value", "Int32", 0x200 | 0x400)],
            locals: Vec::new(),
            runtime_size: 0,
            code: Vec::new(),
            kind: FunctionKind::Global,
            class: None,
        };
        let declaration = function(&function_with_body).unwrap();
        assert!(declaration.body.is_some());
        assert!(declaration.specifiers.is_final);
        assert!(declaration.specifiers.is_event);
        assert!(declaration.specifiers.is_entry);
        assert!(declaration.specifiers.is_reward);
        assert!(declaration.params[0].is_out);
        assert!(declaration.params[0].is_optional);
        assert_eq!(declaration.return_type.as_ref().unwrap().name, "Bool");

        function_with_body.flags |= 0x200;
        let bodyless = function(&function_with_body).unwrap();
        assert!(bodyless.body.is_none());
        function_with_body.code.push(Op::Nop as u8);
        assert!(function(&function_with_body).unwrap().body.is_some());
    }

    #[test]
    fn added_blob_declarations_keep_their_original_annotation_targets() {
        let mut blob = ScriptBlob::default();
        blob.added_methods.push(ScriptFunction {
            name: "AddedMethod".to_owned(),
            owner: "CActor".to_owned(),
            flags: 0,
            returns: Vec::new(),
            params: Vec::new(),
            locals: Vec::new(),
            runtime_size: 0,
            code: Vec::new(),
            kind: FunctionKind::AddMethod,
            class: None,
        });
        let mut added_field = property("AddedField", "Int32", 0);
        added_field.owner = "CActor".to_owned();
        blob.added_fields.push(added_field);

        let source = read_blob(&blob).unwrap();
        let Item::FunctionItem(method) = &source.items[0] else {
            panic!("expected added method")
        };
        let annotation = method.annotation.as_ref().unwrap();
        assert_eq!(annotation.kind, AnnotationKind::AddMethod);
        assert_eq!(annotation.class.as_deref(), Some("CActor"));
        let Item::FieldItem(field) = &source.items[1] else {
            panic!("expected added field")
        };
        let annotation = field.annotation.as_ref().unwrap();
        assert_eq!(annotation.kind, AnnotationKind::AddField);
        assert_eq!(annotation.class.as_deref(), Some("CActor"));
    }

    #[test]
    fn linked_symbols_deduplicate_and_preserve_first_seen_order() {
        let mut blob = ScriptBlob::default();
        blob.classes.push(ScriptClass {
            name: "CActor".to_owned(),
            base: "CObject".to_owned(),
            state_of: String::new(),
            is_state: false,
            flags: 0,
            properties: Vec::new(),
            functions: Vec::new(),
            defaults: Vec::new(),
        });
        blob.types.push(("array:2,0,Int32".to_owned(), 0));
        let linked = linked_symbols_blob(&blob).unwrap();
        assert_eq!(linked[0], "owner:CActor");
        assert_eq!(linked[1], "owner:CObject");
        assert!(linked.contains(&"type:array".to_owned()));
        assert!(linked.contains(&"type:Int32".to_owned()));
        assert_eq!(
            linked
                .iter()
                .filter(|value| *value == "owner:CObject")
                .count(),
            1
        );
    }

    #[test]
    fn invalid_optional_owner_type_is_omitted_without_dropping_function_reference() {
        let mut blob = ScriptBlob::default();
        blob.function_refs.push(("Run".to_owned(), -1));
        blob.imported_properties.push(("field".to_owned(), 99, 0));
        let linked = linked_symbols_blob(&blob).unwrap();
        assert!(linked.contains(&"function:Run".to_owned()));
        assert!(!linked.iter().any(|value| value.starts_with("field:")));
    }

    #[test]
    fn virtual_call_name_is_resolved_from_the_blob_name_table() {
        let mut blob = ScriptBlob::default();
        blob.names.push("Move".to_owned());
        blob.globals.push(ScriptFunction {
            name: "Run".to_owned(),
            owner: String::new(),
            flags: 0,
            returns: Vec::new(),
            params: Vec::new(),
            locals: Vec::new(),
            runtime_size: 0,
            code: vec![Op::VirtualFunc as u8, 0, 0, 0, 0, 0],
            kind: FunctionKind::Global,
            class: None,
        });
        let linked = linked_symbols_blob(&blob).unwrap();
        assert!(linked.contains(&"method:Move".to_owned()));
    }

    #[test]
    fn virtual_call_name_indices_are_validated() {
        let mut blob = ScriptBlob::default();
        blob.globals.push(ScriptFunction {
            name: "Run".to_owned(),
            owner: String::new(),
            flags: 0,
            returns: Vec::new(),
            params: Vec::new(),
            locals: Vec::new(),
            runtime_size: 0,
            // VirtualFunc: hhn operands, with an out-of-range name-table index.
            code: vec![Op::VirtualFunc as u8, 0, 0, 0, 0, 7],
            kind: FunctionKind::Global,
            class: None,
        });
        let error = linked_symbols_blob(&blob).unwrap_err();
        assert_eq!(
            error.to_string(),
            "A compiled call has an invalid name reference."
        );
    }
}
