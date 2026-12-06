//! Field/default-level script members ported from
//! `WitcherScriptMerger.Engine/FileIndex/ScopedScriptMember.cs`.
//!
//! The projection keeps compiled and loose-source field declarations comparable
//! without turning independent member edits into whole-class conflicts.

use crate::script_symbols::{script_symbol_key, ScriptSymbolKeyError, ScriptSymbolKind};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use wscompiler_core::ast::{AnnotationKind, ClassDecl, Expr};
use wscompiler_core::recovery::write_expression;
use wscompiler_core::script_blob::ScriptDefaultNode;
use wscompiler_core::{default_values::DefaultValues, script_type_names};

/// Errors raised while projecting or fingerprinting a scoped script member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopedScriptMemberError {
    InvalidTypeMetadata,
    DefaultConversion(String),
    SourceExpression(String),
    Serialization(String),
    SymbolKey(ScriptSymbolKeyError),
}

impl fmt::Display for ScopedScriptMemberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTypeMetadata => f.write_str("Invalid compiled field type metadata."),
            Self::DefaultConversion(message) => f.write_str(message),
            Self::SourceExpression(message) => f.write_str(message),
            Self::Serialization(message) => f.write_str(message),
            Self::SymbolKey(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl Error for ScopedScriptMemberError {}

impl From<ScriptSymbolKeyError> for ScopedScriptMemberError {
    fn from(value: ScriptSymbolKeyError) -> Self {
        Self::SymbolKey(value)
    }
}

/// One independently comparable class field or field default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ScopedScriptMember {
    pub owner: String,
    pub name: String,
    #[serde(rename = "Type")]
    pub type_name: String,
    pub flags: u32,
    pub binding: String,
    pub value: String,
    pub is_default: bool,
    pub is_annotation: bool,
}

impl ScopedScriptMember {
    /// Canonical conflict key, matching `ScriptSymbolKey.Create`.
    pub fn key(&self) -> Result<String, ScopedScriptMemberError> {
        Ok(script_symbol_key(&[
            if self.is_default {
                "Defaults"
            } else {
                "Fields"
            },
            &self.owner,
            &self.name,
        ])?)
    }

    /// Semantic category for this member.
    pub const fn kind(&self) -> ScriptSymbolKind {
        if self.is_default {
            ScriptSymbolKind::FIELD_DEFAULT
        } else if self.is_annotation {
            ScriptSymbolKind::ADDED_FIELD
        } else {
            ScriptSymbolKind::FIELD_DEFINITION
        }
    }

    /// Create the normalized comparison fingerprint.
    ///
    /// A default has no declared type of its own, so callers may supply the
    /// resolved field type inherited from another source or vanilla metadata.
    pub fn fingerprint(
        &self,
        inherited_type: Option<&str>,
    ) -> Result<String, ScopedScriptMemberError> {
        let raw_type = if self.type_name.is_empty() {
            inherited_type.unwrap_or("")
        } else {
            &self.type_name
        };
        let normalized_type = normalize_type(raw_type)?;

        if !self.is_default {
            let normalized_flags = (self.flags & 0x1FC00F).to_string();
            return serialize_dotnet_json(&[
                normalized_type.as_str(),
                normalized_flags.as_str(),
                self.binding.as_str(),
            ]);
        }

        let normalized_value = normalize_value(&normalized_type, &self.value)?;
        serialize_dotnet_json(&[normalized_type.as_str(), normalized_value.as_str()])
    }

    /// Project all non-import fields and defaults from a compiler class AST.
    ///
    /// `scope`, when supplied, replaces the normal class/state-machine owner
    /// exactly as it does in the C# reader.
    pub fn from_class(
        declaration: &ClassDecl,
        scope: Option<&str>,
    ) -> Result<Vec<Self>, ScopedScriptMemberError> {
        let owner = match scope {
            Some(value) => value.to_owned(),
            None => match declaration.state_machine_of.as_deref() {
                Some(machine) if !machine.is_empty() => {
                    format!("{machine}State{}", declaration.name)
                }
                _ => declaration.name.clone(),
            },
        };

        let mut members = Vec::new();
        for field in declaration
            .fields
            .iter()
            .filter(|field| !field.specifiers.is_import)
        {
            let specifiers = &field.specifiers;
            let mut flags = match specifiers.visibility {
                wscompiler_core::ast::Visibility::Private => 0x10000,
                wscompiler_core::ast::Visibility::Protected => 0x20000,
                wscompiler_core::ast::Visibility::Default
                | wscompiler_core::ast::Visibility::Public => 0x40000,
            };
            if specifiers.is_editable {
                flags |= 1;
            }
            if specifiers.is_const {
                flags |= 2;
            }
            if specifiers.is_inlined {
                flags |= 4;
            }
            if specifiers.is_saved {
                flags |= 0x8000;
            }
            if field.is_binding {
                flags |= 0x8000A;
                if specifiers.is_optional {
                    flags |= 0x100000;
                }
            }

            let type_name = type_ref_name(&field.type_ref)?;
            for name in &field.names {
                members.push(Self {
                    owner: owner.clone(),
                    name: name.clone(),
                    type_name: type_name.clone(),
                    flags,
                    binding: field.binding.clone().unwrap_or_default(),
                    value: String::new(),
                    is_default: false,
                    is_annotation: field
                        .annotation
                        .as_ref()
                        .is_some_and(|annotation| annotation.kind == AnnotationKind::AddField),
                });
            }
        }

        for value in &declaration.binary_defaults {
            members.extend(Self::default_members(
                &owner,
                &value.property,
                &value.value,
                &value.children,
            )?);
        }

        // LINQ GroupBy preserves the first occurrence order while selecting the
        // last value for each ordinal field name. Keep that observable order.
        let mut grouped: Vec<&wscompiler_core::ast::DefaultAssignment> = Vec::new();
        let mut positions = HashMap::<&str, usize>::new();
        for value in &declaration.defaults {
            if let Some(position) = positions.get(value.field.as_str()).copied() {
                grouped[position] = value;
            } else {
                positions.insert(value.field.as_str(), grouped.len());
                grouped.push(value);
            }
        }

        for value in grouped {
            let node = default_node(&value.value)?;
            members.extend(Self::default_members(
                &owner,
                &value.field,
                &node.value,
                &node.children,
            )?);
        }

        Ok(members)
    }

    /// Flatten keyed nested defaults into individual members. Unkeyed or mixed
    /// children remain one compound JSON value, matching the C# projection.
    pub fn default_members(
        owner: &str,
        property: &str,
        value: &str,
        children: &[ScriptDefaultNode],
    ) -> Result<Vec<Self>, ScopedScriptMemberError> {
        if !children.is_empty() && children.iter().all(|child| !child.key.is_empty()) {
            let mut members = Vec::new();
            for child in children {
                members.extend(Self::default_members(
                    owner,
                    &format!("{property}.{}", child.key),
                    &child.value,
                    &child.children,
                )?);
            }
            return Ok(members);
        }

        let value = if children.is_empty() {
            value.to_owned()
        } else {
            serialize_json(&children)?
        };
        Ok(vec![Self {
            owner: owner.to_owned(),
            name: property.to_owned(),
            type_name: String::new(),
            flags: 0,
            binding: String::new(),
            value,
            is_default: true,
            is_annotation: false,
        }])
    }
}

/// Apply the C# `ScriptTypeNames.Format(...).Replace(" ", "")` contract.
pub fn normalize_type(type_name: &str) -> Result<String, ScopedScriptMemberError> {
    let formatted = script_type_names::format_type(type_name)
        .map_err(|_| ScopedScriptMemberError::InvalidTypeMetadata)?;
    Ok(formatted.replace(' ', ""))
}

fn type_ref_name(value: &wscompiler_core::ast::TypeRef) -> Result<String, ScopedScriptMemberError> {
    if value.args.is_empty() {
        normalize_type(&value.name)
    } else {
        let arguments = value
            .args
            .iter()
            .map(type_ref_name)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(format!("{}<{}>", value.name, arguments.join(", ")))
    }
}

fn default_node(value: &Expr) -> Result<ScriptDefaultNode, ScopedScriptMemberError> {
    let write_error = RefCell::new(None::<String>);
    let unsupported = |expression: &Expr| match write_expression(expression) {
        Ok(text) => format!("source-expression:{text}"),
        Err(error) => {
            *write_error.borrow_mut() = Some(error.to_string());
            "source-expression:".to_owned()
        }
    };
    let node = DefaultValues::to_node(value, Some(&unsupported))
        .map_err(|error| ScopedScriptMemberError::DefaultConversion(error.to_string()))?;
    drop(unsupported);
    if let Some(error) = write_error.into_inner() {
        return Err(ScopedScriptMemberError::SourceExpression(error));
    }
    Ok(node)
}

fn normalize_value(type_name: &str, value: &str) -> Result<String, ScopedScriptMemberError> {
    if type_name == "float" {
        let without_suffix =
            value.trim_end_matches(|character| character == 'f' || character == 'F');
        if let Ok(number) = without_suffix.trim().parse::<f32>() {
            return Ok(format!("{:08X}", number.to_bits()));
        }
    }

    if matches!(type_name, "int" | "byte") {
        if let Ok(number) = value.trim().parse::<i64>() {
            return Ok(number.to_string());
        }
    }

    if type_name == "bool" {
        if value.trim().eq_ignore_ascii_case("true") {
            return Ok("true".to_owned());
        }
        if value.trim().eq_ignore_ascii_case("false") {
            return Ok("false".to_owned());
        }
    }

    if let Some(element_type) = array_element_type(type_name) {
        if value.is_empty() {
            return Ok("[]".to_owned());
        }
        if let Ok(mut nodes) = serde_json::from_str::<Vec<ScriptDefaultNode>>(value) {
            normalize_nodes(&mut nodes, element_type)?;
            return serialize_json(&nodes);
        }
    }

    Ok(value.to_owned())
}

fn array_element_type(type_name: &str) -> Option<&str> {
    type_name
        .strip_prefix("array<")
        .and_then(|inner| inner.strip_suffix('>'))
}

fn normalize_nodes(
    nodes: &mut [ScriptDefaultNode],
    element_type: &str,
) -> Result<(), ScopedScriptMemberError> {
    if let Some(nested_element_type) = array_element_type(element_type) {
        for node in nodes {
            normalize_nodes(&mut node.children, nested_element_type)?;
        }
    } else {
        for node in nodes {
            node.value = normalize_value(element_type, &node.value)?;
        }
    }
    Ok(())
}

/// Serialize JSON with System.Text.Json's default BasicLatin escaping so the
/// embedded compound-default values match the original C# JSON strings.
/// Serialize plain JSON (real quotes), matching the inner C# JsonSerializer
/// calls; the C# escaping happens only in the outermost Fingerprint serializer.
/// A `serde_json` formatter that escapes strings exactly like the C#
/// `System.Text.Json` default encoder, so the serialized bytes match the
/// reference byte-for-byte (the double quote itself becomes `\u0022`).
#[derive(Default)]
struct SystemTextJsonFormatter;

impl serde_json::ser::Formatter for SystemTextJsonFormatter {
    // serde only routes the minimal JSON escapes through `write_char_escape`;
    // everything else arrives as a plain fragment, so the HTML-sensitive and
    // non-ASCII escaping happens there.
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> std::io::Result<()>
    where
        W: ?Sized + std::io::Write,
    {
        for character in fragment.chars() {
            match character {
                '\'' => writer.write_all(b"\\u0027")?,
                '&' => writer.write_all(b"\\u0026")?,
                '+' => writer.write_all(b"\\u002B")?,
                '<' => writer.write_all(b"\\u003C")?,
                '>' => writer.write_all(b"\\u003E")?,
                '`' => writer.write_all(b"\\u0060")?,
                character if (character as u32) >= 0x7F => {
                    let mut units = [0u16; 2];
                    for unit in character.encode_utf16(&mut units) {
                        write!(writer, "\\u{unit:04X}")?;
                    }
                }
                character => write!(writer, "{character}")?,
            }
        }
        Ok(())
    }

    fn write_char_escape<W>(
        &mut self,
        writer: &mut W,
        char_escape: serde_json::ser::CharEscape,
    ) -> std::io::Result<()>
    where
        W: ?Sized + std::io::Write,
    {
        use serde_json::ser::CharEscape::*;
        match char_escape {
            Quote => writer.write_all(b"\\u0022"),
            ReverseSolidus => writer.write_all(b"\\\\"),
            Backspace => writer.write_all(b"\\b"),
            FormFeed => writer.write_all(b"\\f"),
            LineFeed => writer.write_all(b"\\n"),
            CarriageReturn => writer.write_all(b"\\r"),
            Tab => writer.write_all(b"\\t"),
            AsciiControl(byte) => write!(writer, "\\u00{:02X}", byte),
            Solidus => writer.write_all(b"/"),
        }
    }
}

/// Serialize with the C# System.Text.Json escaping (outermost serializer only).
fn serialize_dotnet_json<T: Serialize>(value: &T) -> Result<String, ScopedScriptMemberError> {
    let mut buffer = Vec::new();
    {
        let mut serializer =
            serde_json::Serializer::with_formatter(&mut buffer, SystemTextJsonFormatter);
        value
            .serialize(&mut serializer)
            .map_err(|error| ScopedScriptMemberError::Serialization(error.to_string()))?;
    }
    Ok(String::from_utf8(buffer)
        .map_err(|error| ScopedScriptMemberError::Serialization(error.to_string()))?)
}

/// Serialize plain JSON with real quotes, matching the inner C#
/// JsonSerializer.Serialize calls whose output is embedded verbatim.
fn serialize_json<T: Serialize>(value: &T) -> Result<String, ScopedScriptMemberError> {
    serde_json::to_string(value)
        .map_err(|error| ScopedScriptMemberError::Serialization(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wscompiler_core::ast::{
        Annotation, ClassDecl, DefaultAssignment, Expr, ExprKind, FieldDecl, FieldSpecifiers,
        TypeRef, Visibility,
    };
    use wscompiler_core::script_blob::ScriptDefault;

    fn expr(kind: ExprKind) -> Expr {
        Expr { kind, line: 1 }
    }

    fn field(name: &str, type_name: &str) -> FieldDecl {
        FieldDecl {
            names: vec![name.to_owned()],
            type_ref: TypeRef::new(type_name),
            specifiers: FieldSpecifiers::default(),
            annotation: None,
            initializer: None,
            line: 1,
            is_binding: false,
            binding: None,
        }
    }

    fn default_member(type_name: &str, value: &str) -> ScopedScriptMember {
        ScopedScriptMember {
            owner: "Actor".to_owned(),
            name: "Health".to_owned(),
            type_name: type_name.to_owned(),
            flags: 0,
            binding: String::new(),
            value: value.to_owned(),
            is_default: true,
            is_annotation: false,
        }
    }

    #[test]
    fn keys_and_kinds_match_field_default_and_added_field_contracts() {
        let mut member = field("Health", "int");
        member.annotation = Some(Annotation {
            kind: AnnotationKind::AddField,
            class: None,
            line: 9,
        });
        let class = ClassDecl {
            name: "Actor".to_owned(),
            fields: vec![member],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(members[0].key().unwrap(), "Fields\\Actor\\Health");
        assert_eq!(members[0].kind(), ScriptSymbolKind::ADDED_FIELD);
        assert_eq!(
            default_member("int", "1").kind(),
            ScriptSymbolKind::FIELD_DEFAULT
        );
    }

    #[test]
    fn state_machine_owner_and_explicit_scope_match_reference() {
        let class = ClassDecl {
            name: "Idle".to_owned(),
            state_machine_of: Some("Actor".to_owned()),
            fields: vec![field("Speed", "Float")],
            ..ClassDecl::default()
        };
        assert_eq!(
            ScopedScriptMember::from_class(&class, None).unwrap()[0].owner,
            "ActorStateIdle"
        );
        assert_eq!(
            ScopedScriptMember::from_class(&class, Some("Explicit")).unwrap()[0].owner,
            "Explicit"
        );
    }

    #[test]
    fn import_fields_are_excluded_and_multi_name_fields_expand() {
        let mut imported = field("Native", "int");
        imported.specifiers.is_import = true;
        let mut shared = field("Health", "int");
        shared.names.push("Armor".to_owned());
        let class = ClassDecl {
            name: "Actor".to_owned(),
            fields: vec![imported, shared],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(
            members
                .iter()
                .map(|member| member.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Health", "Armor"]
        );
    }

    #[test]
    fn visibility_and_field_specifier_flags_match_csharp_masks() {
        let mut private = field("A", "int");
        private.specifiers.visibility = Visibility::Private;
        private.specifiers.is_editable = true;
        private.specifiers.is_const = true;
        private.specifiers.is_inlined = true;
        private.specifiers.is_saved = true;
        let mut protected = field("B", "int");
        protected.specifiers.visibility = Visibility::Protected;
        let public = field("C", "int");
        let class = ClassDecl {
            name: "Actor".to_owned(),
            fields: vec![private, protected, public],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(members[0].flags, 0x10000 | 1 | 2 | 4 | 0x8000);
        assert_eq!(members[1].flags, 0x20000);
        assert_eq!(members[2].flags, 0x40000);
    }

    #[test]
    fn binding_flags_and_optional_binding_match_csharp() {
        let mut ordinary = field("A", "int");
        ordinary.is_binding = true;
        ordinary.binding = Some("single".to_owned());
        let mut optional = field("B", "int");
        optional.is_binding = true;
        optional.specifiers.is_optional = true;
        let class = ClassDecl {
            name: "Actor".to_owned(),
            fields: vec![ordinary, optional],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(members[0].flags, 0x40000 | 0x8000A);
        assert_eq!(members[0].binding, "single");
        assert_eq!(members[1].flags, 0x40000 | 0x8000A | 0x100000);
    }

    #[test]
    fn nested_keyed_defaults_are_flattened_to_independent_members() {
        let children = vec![ScriptDefaultNode {
            key: "Transform".to_owned(),
            value: String::new(),
            children: vec![ScriptDefaultNode {
                key: "Position".to_owned(),
                value: "1".to_owned(),
                children: vec![],
            }],
        }];
        let members =
            ScopedScriptMember::default_members("Actor", "Defaults", "", &children).unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].name, "Defaults.Transform.Position");
        assert_eq!(members[0].value, "1");
    }

    #[test]
    fn mixed_or_unkeyed_default_children_remain_compound_json() {
        let children = vec![
            ScriptDefaultNode {
                key: "A".to_owned(),
                value: "1".to_owned(),
                children: vec![],
            },
            ScriptDefaultNode {
                key: String::new(),
                value: "2".to_owned(),
                children: vec![],
            },
        ];
        let members = ScopedScriptMember::default_members("Actor", "Value", "", &children).unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(
            members[0].value,
            r#"[{"Key":"A","Value":"1","Children":[]},{"Key":"","Value":"2","Children":[]}]"#
        );
    }

    #[test]
    fn binary_defaults_precede_source_defaults_and_source_duplicates_use_last_value() {
        let class = ClassDecl {
            name: "Actor".to_owned(),
            binary_defaults: vec![ScriptDefault {
                property: "Binary".to_owned(),
                value: "9".to_owned(),
                children: vec![],
            }],
            defaults: vec![
                DefaultAssignment {
                    field: "Health".to_owned(),
                    value: expr(ExprKind::IntLit(1)),
                },
                DefaultAssignment {
                    field: "Armor".to_owned(),
                    value: expr(ExprKind::IntLit(2)),
                },
                DefaultAssignment {
                    field: "Health".to_owned(),
                    value: expr(ExprKind::IntLit(3)),
                },
            ],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(
            members
                .iter()
                .map(|member| member.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Binary", "Health", "Armor"]
        );
        assert_eq!(members[1].value, "3");
    }

    #[test]
    fn fingerprints_mask_nonsemantic_field_flags_and_keep_binding() {
        let member = ScopedScriptMember {
            owner: "Actor".to_owned(),
            name: "Health".to_owned(),
            type_name: "Int32".to_owned(),
            flags: 0x1FC00F | 0x80000000,
            binding: "single".to_owned(),
            value: String::new(),
            is_default: false,
            is_annotation: false,
        };
        assert_eq!(
            member.fingerprint(None).unwrap(),
            r#"["int","2080783","single"]"#
        );
    }

    #[test]
    fn default_fingerprints_normalize_integer_float_and_boolean_literals() {
        assert_eq!(
            default_member("int", "+001").fingerprint(None).unwrap(),
            default_member("int", "1").fingerprint(None).unwrap()
        );
        assert_eq!(
            default_member("float", "1.0f").fingerprint(None).unwrap(),
            default_member("float", "1.0").fingerprint(None).unwrap()
        );
        assert_eq!(
            default_member("bool", " TRUE ").fingerprint(None).unwrap(),
            default_member("bool", "true").fingerprint(None).unwrap()
        );
    }

    #[test]
    fn inherited_field_type_is_used_for_default_fingerprints() {
        let member = default_member("", "1.0f");
        assert_eq!(
            member.fingerprint(Some("Float")).unwrap(),
            r#"["float","3F800000"]"#
        );
    }

    #[test]
    fn typed_array_default_nodes_are_recursively_normalized() {
        let member = default_member(
            "array<int>",
            r#"[{"Key":"","Value":"001","Children":[]},{"Key":"","Value":"+2","Children":[]}]"#,
        );
        assert_eq!(
            member.fingerprint(None).unwrap(),
            // The C# encoder escapes every double quote, including the
            // structural ones, plus the HTML-sensitive angle brackets.
            r#"["array\u003Cint\u003E","[{\u0022Key\u0022:\u0022\u0022,\u0022Value\u0022:\u00221\u0022,\u0022Children\u0022:[]},{\u0022Key\u0022:\u0022\u0022,\u0022Value\u0022:\u00222\u0022,\u0022Children\u0022:[]}]"]"#
        );
    }

    #[test]
    fn nested_array_default_nodes_normalize_the_leaf_values() {
        let member = default_member(
            "array<array<int>>",
            r#"[{"Key":"","Value":"","Children":[{"Key":"","Value":"001","Children":[]}]}]"#,
        );
        let fingerprint = member.fingerprint(None).unwrap();
        assert!(fingerprint.contains(r#"\u0022Value\u0022:\u00221\u0022"#));
    }

    #[test]
    fn normalizes_compiler_type_names_and_rejects_malformed_map_metadata() {
        assert_eq!(normalize_type("handle:ptr:Float").unwrap(), "float");
        assert_eq!(normalize_type("array:2,0,Int32").unwrap(), "array<int>");
        assert_eq!(
            normalize_type("map:2,0,Int32,String").unwrap(),
            "map<int,string>"
        );
        assert_eq!(
            normalize_type("map:2,1,Int32,String"),
            Err(ScopedScriptMemberError::InvalidTypeMetadata)
        );
    }

    #[test]
    fn unsupported_scalar_defaults_use_the_canonical_source_expression_writer() {
        let class = ClassDecl {
            name: "Actor".to_owned(),
            defaults: vec![DefaultAssignment {
                field: "Target".to_owned(),
                value: expr(ExprKind::Member {
                    object: Box::new(expr(ExprKind::ThisExpr)),
                    name: "Target".to_owned(),
                }),
            }],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(members[0].value, "source-expression:this.Target");
    }

    #[test]
    fn negative_float_default_uses_round_trip_scalar_text() {
        let class = ClassDecl {
            name: "Actor".to_owned(),
            defaults: vec![DefaultAssignment {
                field: "Speed".to_owned(),
                value: expr(ExprKind::Unary {
                    op: "-".to_owned(),
                    operand: Box::new(expr(ExprKind::FloatLit {
                        value: 1.0,
                        text: "1.0f".to_owned(),
                    })),
                }),
            }],
            ..ClassDecl::default()
        };
        let members = ScopedScriptMember::from_class(&class, None).unwrap();
        assert_eq!(members[0].value, "-1");
    }

    #[test]
    fn compound_default_json_uses_system_text_json_basic_latin_escaping() {
        // C# DefaultMembers recurses when every child is keyed; the compound
        // JSON serialization only applies to unkeyed or mixed children.
        let children = vec![
            ScriptDefaultNode {
                key: "café".to_owned(),
                value: "<&>".to_owned(),
                children: vec![],
            },
            ScriptDefaultNode {
                key: String::new(),
                value: String::new(),
                children: vec![],
            },
        ];
        let member = ScopedScriptMember::default_members("Actor", "Value", "", &children)
            .unwrap()
            .remove(0);
        // The compound value itself is plain JSON (C# JsonSerializer.Serialize
        // of the children); the System.Text.Json escaping only happens when
        // the value is embedded into a fingerprint.
        assert_eq!(
            member.value,
            r#"[{"Key":"café","Value":"<&>","Children":[]},{"Key":"","Value":"","Children":[]}]"#
        );
        assert_eq!(
            member.fingerprint(Some("int")).unwrap(),
            r#"["int","[{\u0022Key\u0022:\u0022caf\u00E9\u0022,\u0022Value\u0022:\u0022\u003C\u0026\u003E\u0022,\u0022Children\u0022:[]},{\u0022Key\u0022:\u0022\u0022,\u0022Value\u0022:\u0022\u0022,\u0022Children\u0022:[]}]"]"#
        );
    }
}
