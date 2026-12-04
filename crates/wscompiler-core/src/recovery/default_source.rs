//! Source-representable compiled defaults, ported from `Recovery/DefaultSource.cs`.
//!
//! A recovered default is emitted only when reparsing the generated expression
//! reproduces the original recursive blob-default node exactly. Defaults that
//! cannot meet this round-trip test must remain in compiled metadata.

use crate::ast::{ClassDecl, Item, SourceFile, TypeRef};
use crate::blob_references;
use crate::default_values::DefaultValues;
use crate::parser::Parser;
use crate::script_blob::{ScriptBlob, ScriptDefault, ScriptDefaultNode};
use crate::symbols::Symbols;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultSourceError(pub String);
impl fmt::Display for DefaultSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for DefaultSourceError {}

#[derive(Debug, Clone, Default)]
pub struct DefaultSource {
    fields: HashMap<(String, String), TypeRef>,
    parents: HashMap<String, String>,
}

impl DefaultSource {
    pub fn new(blob: &ScriptBlob, references: &[SourceFile]) -> Result<Self, DefaultSourceError> {
        let blob_source = blob_references::read_blob(blob)
            .map_err(|error| DefaultSourceError(error.to_string()))?;
        let mut fields = HashMap::new();
        let mut types: Vec<ClassDecl> = Vec::new();
        let mut type_indices = HashMap::<String, usize>::new();

        for item in blob_source
            .items
            .iter()
            .chain(references.iter().flat_map(|file| file.items.iter()))
        {
            match item {
                Item::ClassItem(declaration) => {
                    let owner = Symbols::class_key(declaration);
                    let index = if let Some(index) = type_indices.get(&owner) {
                        *index
                    } else {
                        let index = types.len();
                        types.push(ClassDecl {
                            name: declaration.name.clone(),
                            is_struct: declaration.is_struct,
                            state_machine_of: declaration.state_machine_of.clone(),
                            ..ClassDecl::default()
                        });
                        type_indices.insert(owner.clone(), index);
                        index
                    };
                    if types[index].parent.is_none() {
                        types[index].parent = declaration.parent.clone();
                    }
                    for field in &declaration.fields {
                        for name in &field.names {
                            fields
                                .entry((owner.clone(), name.clone()))
                                .or_insert_with(|| field.type_ref.clone());
                        }
                    }
                }
                Item::FieldItem(field) => {
                    if let Some(annotation) = field.annotation.as_ref() {
                        if annotation.kind == crate::ast::AnnotationKind::AddField {
                            if let Some(owner) = annotation.class.as_ref() {
                                for name in &field.names {
                                    fields
                                        .entry((owner.clone(), name.clone()))
                                        .or_insert_with(|| field.type_ref.clone());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // Resolve the same state-parent inheritance graph used by the compiler.
        let type_file = SourceFile::new(
            "default types",
            types.into_iter().map(Item::ClassItem).collect(),
        );
        let mut symbols = Symbols::default();
        symbols.add_type_names(std::slice::from_ref(&type_file));
        symbols.resolve_state_parents();
        let mut parents = HashMap::new();
        for (_, info) in symbols.classes.iter() {
            if let Some(parent) = &info.parent {
                parents.insert(info.name.clone(), parent.clone());
            }
        }
        Ok(Self { fields, parents })
    }

    fn field_type(&self, owner: &str, name: &str) -> Option<&TypeRef> {
        let mut current = owner.to_owned();
        let mut visited = HashSet::new();
        while visited.insert(current.clone()) {
            if let Some(value) = self.fields.get(&(current.clone(), name.to_owned())) {
                return Some(value);
            }
            let Some(parent) = self.parents.get(&current) else {
                break;
            };
            current = parent.clone();
        }
        None
    }

    /// Return source text only if parsing and converting it back yields the
    /// exact original default node. `None` means the binary default is required.
    pub fn try_write(&self, owner: &str, value: &ScriptDefault) -> Option<String> {
        let ty = if value.property == "autoState" {
            Some(TypeRef::new("name"))
        } else {
            self.field_type(owner, &value.property).cloned()
        };
        let expression = self
            .expression(ty.as_ref(), &value.value, &value.children, false)
            .ok()?;
        let source = format!("class DefaultProbe {{ default value = {expression}; }}");
        let parsed = Parser::parse_source(&source, false).ok()?;
        let declaration = match parsed.first()? {
            Item::ClassItem(declaration) => declaration,
            _ => return None,
        };
        let default = declaration.defaults.first()?;
        let node = DefaultValues::to_node(&default.value, None).ok()?;
        if node.value != value.value || node.children != value.children {
            return None;
        }
        Some(expression)
    }

    fn expression(
        &self,
        ty: Option<&TypeRef>,
        value: &str,
        children: &[ScriptDefaultNode],
        nested: bool,
    ) -> Result<String, DefaultSourceError> {
        if ty.is_some_and(|ty| ty.name == "array" && ty.args.len() == 1)
            && value.is_empty()
            && children.iter().all(|child| child.key.is_empty())
        {
            let element = &ty.unwrap().args[0];
            let mut values = Vec::with_capacity(children.len());
            for child in children {
                values.push(self.expression(Some(element), &child.value, &child.children, true)?);
            }
            return Ok(format!("{{ {} }}", values.join(", ")));
        }

        if !children.is_empty() {
            let Some(ty) = ty else {
                return Err(DefaultSourceError(
                    "The compound default's type is unavailable.".into(),
                ));
            };
            if children.iter().any(|child| child.key.is_empty()) {
                return Err(DefaultSourceError(
                    "The compound default's type is unavailable.".into(),
                ));
            }
            let mut values = Vec::with_capacity(children.len());
            for child in children {
                let child_type = self.field_type(&ty.name, &child.key);
                let expression =
                    self.expression(child_type, &child.value, &child.children, true)?;
                values.push(format!("{} = {}", child.key, expression));
            }
            return Ok(format!("({})", values.join(", ")));
        }

        if ty.is_none()
            && !matches!(value, "true" | "false" | "NULL")
            && value.parse::<f64>().is_err()
        {
            return Err(DefaultSourceError(
                "The default's field type is unavailable.".into(),
            ));
        }
        if nested || ty.is_some_and(|ty| ty.name == "String" || ty.name == "string") {
            return Ok(quote(value, '"'));
        }
        if ty.is_some_and(|ty| ty.name == "CName" || ty.name == "name") {
            return Ok(quote(value, '\''));
        }
        Ok(value.to_owned())
    }
}

fn quote(value: &str, delimiter: char) -> String {
    format!(
        "{delimiter}{}{delimiter}",
        value.replace(delimiter, &format!("\\{delimiter}"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_blob::{ScriptClass, ScriptProperty};

    fn property(name: &str, type_name: &str) -> ScriptProperty {
        ScriptProperty {
            name: name.into(),
            flags: 0,
            type_name: type_name.into(),
            owner: "C".into(),
            hint: String::new(),
            binding: String::new(),
        }
    }

    #[test]
    fn writes_string_default_only_when_node_round_trips() {
        let blob = ScriptBlob {
            classes: vec![ScriptClass {
                name: "C".into(),
                base: String::new(),
                state_of: String::new(),
                is_state: false,
                flags: 0,
                properties: vec![property("title", "String")],
                functions: vec![],
                defaults: vec![],
            }],
            ..ScriptBlob::default()
        };
        let source = DefaultSource::new(&blob, &[]).unwrap();
        let value = ScriptDefault {
            property: "title".into(),
            value: "hello".into(),
            children: vec![],
        };
        assert_eq!(source.try_write("C", &value).as_deref(), Some("\"hello\""));
    }

    #[test]
    fn unknown_field_type_keeps_only_unambiguous_scalar_defaults() {
        let source = DefaultSource::default();
        assert_eq!(source.expression(None, "true", &[], false).unwrap(), "true");
        assert!(source.expression(None, "not-a-number", &[], false).is_err());
    }
}
