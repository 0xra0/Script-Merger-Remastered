//! Stable script-symbol keys and semantic symbol flags.
//!
//! This module ports `FileIndex/ScriptSymbolKey.cs` and
//! `FileIndex/ScriptSymbolKind.cs`. It centralizes the escaping and flag
//! semantics shared by blob dependency analysis and merge planning.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::{BitOr, BitOrAssign};

/// Error returned when a symbol key contains an unnamed component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptSymbolKeyError;

impl fmt::Display for ScriptSymbolKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("A script definition contains an unnamed component.")
    }
}

impl std::error::Error for ScriptSymbolKeyError {}

/// Build the canonical escaped key for a function. An empty/whitespace scope
/// is represented by the `Global` scope, matching the C# reference.
pub fn script_symbol_function_key(scope: &str, name: &str) -> Result<String, ScriptSymbolKeyError> {
    let scope = if scope.trim().is_empty() {
        "Global"
    } else {
        scope
    };
    script_symbol_key(&["Functions", scope, name])
}

/// Build a canonical backslash-separated key from named components.
///
/// Percent is escaped first so the percent signs introduced by escaping path
/// separators are not escaped again. The replacements match the C# ordinal
/// string replacements exactly.
pub fn script_symbol_key(components: &[&str]) -> Result<String, ScriptSymbolKeyError> {
    if components.iter().any(|value| value.trim().is_empty()) {
        return Err(ScriptSymbolKeyError);
    }

    Ok(components
        .iter()
        .map(|value| escape_symbol_component(value))
        .collect::<Vec<_>>()
        .join("\\"))
}

fn escape_symbol_component(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\\', "%5C")
        .replace('/', "%2F")
}

/// Bit flags identifying definitions and implementations in script sources.
/// The numeric values are kept identical to C# `ScriptSymbolKind`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ScriptSymbolKind(u16);

impl ScriptSymbolKind {
    pub const NONE: Self = Self(0);
    pub const ENUM_DEFINITION: Self = Self(1 << 0);
    pub const STRUCT_DEFINITION: Self = Self(1 << 1);
    pub const CLASS_FUNCTION: Self = Self(1 << 2);
    pub const GLOBAL_FUNCTION: Self = Self(1 << 3);
    pub const GLOBAL_REPLACEMENT: Self = Self(1 << 4);
    pub const CLASS_REPLACEMENT: Self = Self(1 << 5);
    pub const ADDED_FUNCTION: Self = Self(1 << 6);
    pub const WRAPPED_FUNCTION: Self = Self(1 << 7);
    pub const EXTERNAL_FUNCTION: Self = Self(1 << 8);
    pub const FIELD_DEFINITION: Self = Self(1 << 9);
    pub const FIELD_DEFAULT: Self = Self(1 << 10);
    pub const ADDED_FIELD: Self = Self(1 << 11);

    pub(crate) const FUNCTION_PROVIDERS: Self = Self(
        Self::CLASS_FUNCTION.0
            | Self::GLOBAL_FUNCTION.0
            | Self::ADDED_FUNCTION.0
            | Self::EXTERNAL_FUNCTION.0,
    );
    pub(crate) const TYPE_DEFINITIONS: Self =
        Self(Self::ENUM_DEFINITION.0 | Self::STRUCT_DEFINITION.0);
    const PRIORITY_DEFINITIONS: Self = Self(
        Self::STRUCT_DEFINITION.0
            | Self::CLASS_FUNCTION.0
            | Self::GLOBAL_FUNCTION.0
            | Self::GLOBAL_REPLACEMENT.0
            | Self::CLASS_REPLACEMENT.0
            | Self::FIELD_DEFINITION.0
            | Self::FIELD_DEFAULT.0
            | Self::ADDED_FIELD.0,
    );
    const FUNCTION_IMPLEMENTATIONS: Self = Self(
        Self::CLASS_FUNCTION.0
            | Self::GLOBAL_FUNCTION.0
            | Self::CLASS_REPLACEMENT.0
            | Self::GLOBAL_REPLACEMENT.0,
    );

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn contains_any(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }

    /// Whether these kinds contain a definition that takes implementation
    /// priority during ordinary source conflict analysis.
    pub const fn has_priority_definition(self) -> bool {
        self.contains_any(Self::PRIORITY_DEFINITIONS)
    }

    /// Whether these kinds provide an implementation selected by replacement
    /// precedence. Added and wrapped functions have separate conflict rules.
    pub const fn has_function_implementation(self) -> bool {
        self.contains_any(Self::FUNCTION_IMPLEMENTATIONS)
    }
}

impl BitOr for ScriptSymbolKind {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for ScriptSymbolKind {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_key_uses_global_scope_for_empty_scope() {
        assert_eq!(
            script_symbol_function_key("", "Run").unwrap(),
            "Functions\\Global\\Run"
        );
        assert_eq!(
            script_symbol_function_key(" \t", "Run").unwrap(),
            "Functions\\Global\\Run"
        );
    }

    #[test]
    fn function_key_escapes_percent_and_both_path_separators() {
        assert_eq!(
            script_symbol_function_key("Actor%Main\\State", "Do/Work%Now").unwrap(),
            "Functions\\Actor%25Main%5CState\\Do%2FWork%25Now"
        );
    }

    #[test]
    fn generic_key_escapes_components_without_changing_level_separators() {
        assert_eq!(
            script_symbol_key(&["Fields", "Actor/State", "Health\\Current"]).unwrap(),
            "Fields\\Actor%2FState\\Health%5CCurrent"
        );
    }

    #[test]
    fn key_rejects_empty_and_whitespace_components() {
        assert_eq!(
            script_symbol_key(&["Fields", "", "Health"]),
            Err(ScriptSymbolKeyError)
        );
        assert_eq!(
            script_symbol_key(&["Fields", " \t\n", "Health"]),
            Err(ScriptSymbolKeyError)
        );
        assert_eq!(
            script_symbol_function_key("Actor", "  "),
            Err(ScriptSymbolKeyError)
        );
    }

    #[test]
    fn all_symbol_flag_values_match_the_reference() {
        let flags = [
            ScriptSymbolKind::ENUM_DEFINITION,
            ScriptSymbolKind::STRUCT_DEFINITION,
            ScriptSymbolKind::CLASS_FUNCTION,
            ScriptSymbolKind::GLOBAL_FUNCTION,
            ScriptSymbolKind::GLOBAL_REPLACEMENT,
            ScriptSymbolKind::CLASS_REPLACEMENT,
            ScriptSymbolKind::ADDED_FUNCTION,
            ScriptSymbolKind::WRAPPED_FUNCTION,
            ScriptSymbolKind::EXTERNAL_FUNCTION,
            ScriptSymbolKind::FIELD_DEFINITION,
            ScriptSymbolKind::FIELD_DEFAULT,
            ScriptSymbolKind::ADDED_FIELD,
        ];
        for (index, flag) in flags.into_iter().enumerate() {
            assert_eq!(flag.bits(), 1_u16 << index);
        }
    }

    #[test]
    fn priority_definitions_match_the_reference_mask() {
        for kind in [
            ScriptSymbolKind::STRUCT_DEFINITION,
            ScriptSymbolKind::CLASS_FUNCTION,
            ScriptSymbolKind::GLOBAL_FUNCTION,
            ScriptSymbolKind::GLOBAL_REPLACEMENT,
            ScriptSymbolKind::CLASS_REPLACEMENT,
            ScriptSymbolKind::FIELD_DEFINITION,
            ScriptSymbolKind::FIELD_DEFAULT,
            ScriptSymbolKind::ADDED_FIELD,
        ] {
            assert!(kind.has_priority_definition());
        }
        for kind in [
            ScriptSymbolKind::NONE,
            ScriptSymbolKind::ENUM_DEFINITION,
            ScriptSymbolKind::ADDED_FUNCTION,
            ScriptSymbolKind::WRAPPED_FUNCTION,
            ScriptSymbolKind::EXTERNAL_FUNCTION,
        ] {
            assert!(!kind.has_priority_definition());
        }
    }

    #[test]
    fn function_implementation_mask_excludes_added_wrapped_and_external_functions() {
        for kind in [
            ScriptSymbolKind::CLASS_FUNCTION,
            ScriptSymbolKind::GLOBAL_FUNCTION,
            ScriptSymbolKind::CLASS_REPLACEMENT,
            ScriptSymbolKind::GLOBAL_REPLACEMENT,
        ] {
            assert!(kind.has_function_implementation());
        }
        for kind in [
            ScriptSymbolKind::ADDED_FUNCTION,
            ScriptSymbolKind::WRAPPED_FUNCTION,
            ScriptSymbolKind::EXTERNAL_FUNCTION,
            ScriptSymbolKind::FIELD_DEFINITION,
        ] {
            assert!(!kind.has_function_implementation());
        }
    }

    #[test]
    fn bitwise_composition_and_unknown_bits_are_preserved() {
        let combined = ScriptSymbolKind::CLASS_FUNCTION | ScriptSymbolKind::ADDED_FUNCTION;
        assert!(combined.contains_any(ScriptSymbolKind::CLASS_FUNCTION));
        assert!(combined.contains_any(ScriptSymbolKind::ADDED_FUNCTION));
        assert_eq!(ScriptSymbolKind::from_bits(0x8000).bits(), 0x8000);
        let mut assigned = ScriptSymbolKind::NONE;
        assigned |= ScriptSymbolKind::ENUM_DEFINITION;
        assert_eq!(assigned, ScriptSymbolKind::ENUM_DEFINITION);
    }
}
