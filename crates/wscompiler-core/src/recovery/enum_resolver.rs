//! Enum-number recovery ported from `Recovery/EnumResolver.cs`.
//!
//! Enum extension values depend on the selected game's declarations. The
//! resolver therefore keeps local blob values separate from vanilla values and
//! treats automatically numbered members as context-sensitive during recovery.

use crate::ast::{EnumDecl, Item};
use crate::parser::Parser;
use crate::script_blob::{ScriptBlob, ScriptEnum};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;

pub type EnumMap = HashMap<String, HashMap<i64, String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryEnumError(pub String);

impl fmt::Display for RecoveryEnumError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for RecoveryEnumError {}

#[derive(Debug, Clone)]
pub struct EnumResolver {
    local: EnumMap,
    automatic: HashSet<String>,
    vanilla: EnumMap,
    /// Recovery must reject unresolved automatic numbering when the original
    /// game's enum context is unavailable.
    pub require_automatic_bindings: bool,
}

impl EnumResolver {
    pub fn new(blob: &ScriptBlob, vanilla: EnumMap) -> Result<Self, RecoveryEnumError> {
        let mut local = HashMap::new();
        let mut automatic = HashSet::new();
        for declaration in &blob.enums {
            local.insert(
                declaration.name.clone(),
                number_blob_enum(declaration, vanilla.get(&declaration.name))?,
            );
            if declaration
                .members
                .iter()
                .any(|(_, value)| *value == i32::MAX)
            {
                automatic.insert(declaration.name.clone());
            }
        }
        Ok(Self {
            local,
            automatic,
            vanilla,
            require_automatic_bindings: false,
        })
    }

    pub fn empty(blob: &ScriptBlob) -> Result<Self, RecoveryEnumError> {
        Self::new(blob, EnumMap::new())
    }

    pub fn read_enums_from_sources<'a>(
        sources: impl IntoIterator<Item = &'a str>,
    ) -> Result<EnumMap, RecoveryEnumError> {
        let mut declarations = Vec::new();
        for source in sources {
            let items = Parser::parse_source(source, true)
                .map_err(|error| RecoveryEnumError(error.to_string()))?;
            declarations.extend(items.into_iter().filter_map(|item| match item {
                Item::EnumItem(declaration) => Some(declaration),
                _ => None,
            }));
        }
        Ok(Self::read_enums(&declarations)?)
    }

    /// Later declarations extend earlier ones. Unnumbered members receive the
    /// first remaining non-negative values, matching the C# resolver.
    pub fn read_enums(declarations: &[EnumDecl]) -> Result<EnumMap, RecoveryEnumError> {
        let mut result = EnumMap::new();
        for declaration in declarations {
            let extension = result.contains_key(&declaration.name);
            let map = result.entry(declaration.name.clone()).or_default();
            let mut names: HashSet<String> = map.values().cloned().collect();
            let mut next = 0_i64;
            for (name, number) in &declaration.members {
                if !names.insert(name.clone()) {
                    continue;
                }
                let value = if let Some(explicit) = number {
                    *explicit
                } else if extension {
                    let mut candidate = 0_i64;
                    while map.contains_key(&candidate) {
                        candidate = candidate
                            .checked_add(1)
                            .ok_or_else(|| RecoveryEnumError("Enum value overflow.".into()))?;
                    }
                    candidate
                } else {
                    next
                };
                map.entry(value).or_insert_with(|| name.clone());
                next = next.max(
                    value
                        .checked_add(1)
                        .ok_or_else(|| RecoveryEnumError("Enum value overflow.".into()))?,
                );
            }
        }
        Ok(result)
    }

    pub fn is_extension(&self, declaration: &ScriptEnum) -> bool {
        self.vanilla.get(&declaration.name).is_some_and(|vanilla| {
            !vanilla.is_empty()
                && !vanilla
                    .values()
                    .all(|name| declaration.members.iter().any(|(member, _)| member == name))
        })
    }

    pub fn has_game_scripts(&self) -> bool {
        !self.vanilla.is_empty()
    }
    pub fn has_automatic_members(&self, enum_type: &str) -> bool {
        self.automatic.contains(enum_type)
    }

    pub fn find(&self, enum_type: &str, value: i64) -> Result<Option<&str>, RecoveryEnumError> {
        if let Some(name) = self.local.get(enum_type).and_then(|map| map.get(&value)) {
            return Ok(Some(name.as_str()));
        }
        if let Some(name) = self.vanilla.get(enum_type).and_then(|map| map.get(&value)) {
            return Ok(Some(name.as_str()));
        }
        if self.require_automatic_bindings && self.automatic.contains(enum_type) {
            return Err(RecoveryEnumError(format!(
                "The original automatic enum numbering context is unavailable: {enum_type} = {value}."
            )));
        }
        Ok(None)
    }

    /// Compact enum bytes are signed. Sign extension is applied only when the
    /// selected enum's complete numeric domain fits in an i8.
    pub fn decode_constant(&self, enum_type: &str, value: i64, storage_bits: i32) -> i64 {
        if storage_bits != 8 || !(128..=255).contains(&value) {
            return value;
        }
        let values = self
            .local
            .get(enum_type)
            .or_else(|| self.vanilla.get(enum_type));
        let signed = (value as u8 as i8) as i64;
        match values {
            Some(map)
                if map.contains_key(&signed)
                    && map.keys().all(|number| (-128..=127).contains(number)) =>
            {
                signed
            }
            _ => value,
        }
    }

    pub fn with_automatic_bindings_required(mut self, required: bool) -> Self {
        self.require_automatic_bindings = required;
        self
    }
}

fn number_blob_enum(
    declaration: &ScriptEnum,
    vanilla: Option<&HashMap<i64, String>>,
) -> Result<HashMap<i64, String>, RecoveryEnumError> {
    let mut map = vanilla.cloned().unwrap_or_default();
    let mut existing: HashSet<String> = map.values().cloned().collect();
    let mut next = 0_i64;
    for (name, raw_value) in &declaration.members {
        if existing.contains(name) {
            continue;
        }
        let number = if *raw_value != i32::MAX {
            i64::from(*raw_value)
        } else if vanilla.is_none() {
            next
        } else {
            while map.contains_key(&next) {
                next = next
                    .checked_add(1)
                    .ok_or_else(|| RecoveryEnumError("Enum value overflow.".into()))?;
            }
            next
        };
        map.entry(number).or_insert_with(|| name.clone());
        existing.insert(name.clone());
        next = next.max(
            number
                .checked_add(1)
                .ok_or_else(|| RecoveryEnumError("Enum value overflow.".into()))?,
        );
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extends_vanilla_enum_using_first_free_number() {
        let vanilla = HashMap::from([(0, "A".to_owned()), (2, "C".to_owned())]);
        let declaration = ScriptEnum {
            name: "E".into(),
            members: vec![("A".into(), 0), ("B".into(), i32::MAX), ("C".into(), 2)],
        };
        let map = number_blob_enum(&declaration, Some(&vanilla)).unwrap();
        assert_eq!(map.get(&1).map(String::as_str), Some("B"));
        assert_eq!(map.get(&2).map(String::as_str), Some("C"));
    }

    #[test]
    fn later_source_declarations_extend_first_free_values() {
        let declarations = vec![
            EnumDecl {
                name: "E".into(),
                members: vec![("A".into(), Some(0)), ("B".into(), None)],
                lines: vec![],
            },
            EnumDecl {
                name: "E".into(),
                members: vec![("B".into(), None), ("C".into(), None)],
                lines: vec![],
            },
        ];
        let map = EnumResolver::read_enums(&declarations).unwrap();
        assert_eq!(map["E"].get(&0).map(String::as_str), Some("A"));
        assert_eq!(map["E"].get(&1).map(String::as_str), Some("B"));
        assert_eq!(map["E"].get(&2).map(String::as_str), Some("C"));
    }

    #[test]
    fn signed_compact_enum_is_decoded_only_for_signed_domain() {
        let resolver = EnumResolver {
            local: HashMap::from([(
                "E".into(),
                HashMap::from([(-1, "MinusOne".into()), (1, "One".into())]),
            )]),
            automatic: HashSet::new(),
            vanilla: HashMap::new(),
            require_automatic_bindings: false,
        };
        assert_eq!(resolver.decode_constant("E", 255, 8), -1);
        assert_eq!(resolver.decode_constant("E", 255, 32), 255);
    }
}
