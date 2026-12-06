//! The indexed mod source record.
//!
//! This is the Rust counterpart of `Inventory/FileHash.cs`. The serialized
//! attributes match the `IncludedMod` inventory element; the remaining fields
//! are scan-time state that is never written.

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::enum_conflict_analysis::EnumAddition;
use crate::scoped_script_member::ScopedScriptMember;
use crate::script_symbols::ScriptSymbolKind;
use crate::xml_override_tooltips::XmlOverrideTooltipInfo;

/// One contributing mod recorded for an indexed file.
///
/// `Name` is the XmlText body of `IncludedMod`; every other persisted member
/// is an attribute.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileHash {
    pub hash: Option<String>,
    /// Older inventory records use `ModFile.BundleName` when this is absent.
    pub bundle_name: Option<String>,
    /// Mod.io sources can live outside the game's Mods folder.
    pub source_directory: Option<String>,
    pub source_file_path: Option<String>,
    pub origin: Option<String>,
    pub mod_io_id: i64,
    pub name: String,
    pub is_outdated: bool,
    pub runtime_order_name: Option<String>,
    pub conflict_detail: Option<String>,
    pub xml_override_info: Option<XmlOverrideTooltipInfo>,
    pub loose_script_kinds: ScriptSymbolKind,
    pub scoped_member: Option<ScopedScriptMember>,
    pub scoped_member_type: Option<String>,
    pub is_loose_script_vanilla_equivalent: bool,
    pub precompiled_script_kinds: ScriptSymbolKind,
    pub enum_additions: Option<Vec<EnumAddition>>,
}

impl FileHash {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// `FileHash.IsExternal`.
    pub fn is_external(&self) -> bool {
        self.source_directory
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    }

    /// `FileHash.IsDisabledBy`.
    ///
    /// A conventional mod's setting must not disable a Mod.io source with the
    /// same name.
    pub fn is_disabled_by(&self, setting: Option<&BlobModLoadSetting>) -> bool {
        match setting {
            Some(setting) if setting.state_known && setting.is_enabled == Some(false) => {
                !self.is_external() || setting.is_external
            }
            _ => false,
        }
    }

    /// `FileHash.HasLooseScriptDefinition`.
    pub const fn has_loose_script_definition(&self) -> bool {
        self.loose_script_kinds.bits() != 0
    }

    /// `FileHash.HasLoosePriorityConflictDefinition`.
    pub const fn has_loose_priority_conflict_definition(&self) -> bool {
        self.loose_script_kinds.has_priority_definition()
    }

    /// `FileHash.HasPrecompiledScriptDefinition`.
    pub const fn has_precompiled_script_definition(&self) -> bool {
        self.precompiled_script_kinds.bits() != 0
    }

    /// `FileHash.HasPrecompiledPriorityConflictDefinition`.
    pub const fn has_precompiled_priority_conflict_definition(&self) -> bool {
        self.precompiled_script_kinds.has_priority_definition()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(name: &str, is_enabled: Option<bool>, is_external: bool) -> BlobModLoadSetting {
        BlobModLoadSetting {
            mod_name: name.to_owned(),
            is_enabled,
            priority: None,
            is_external,
            state_known: true,
        }
    }

    #[test]
    fn external_sources_require_an_external_setting_to_disable() {
        let mut source = FileHash::new("modA");
        assert!(!source.is_external());

        source.source_directory = Some(r"D:\ModIo\modA".to_owned());
        assert!(source.is_external());

        let conventional = setting("modA", Some(false), false);
        let external = setting("modA", Some(false), true);

        // A Mod.io source is only disabled by an external setting.
        assert!(!source.is_disabled_by(Some(&conventional)));
        assert!(source.is_disabled_by(Some(&external)));
    }

    #[test]
    fn conventional_sources_are_disabled_by_disabled_settings() {
        let source = FileHash::new("modA");
        let disabled = setting("moda", Some(false), false);
        let enabled = setting("modA", Some(true), false);
        let unknown = setting("modA", None, false);

        assert!(source.is_disabled_by(Some(&disabled)));
        assert!(!source.is_disabled_by(Some(&enabled)));
        assert!(!source.is_disabled_by(Some(&unknown)));
        assert!(!source.is_disabled_by(None));
    }

    #[test]
    fn definition_flags_follow_the_symbol_kinds() {
        let mut source = FileHash::new("modA");
        assert!(!source.has_loose_script_definition());
        assert!(!source.has_precompiled_script_definition());
        assert!(!source.has_loose_priority_conflict_definition());
        assert!(!source.has_precompiled_priority_conflict_definition());

        source.loose_script_kinds = ScriptSymbolKind::GLOBAL_FUNCTION;
        source.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        assert!(source.has_loose_script_definition());
        assert!(source.has_precompiled_script_definition());
        assert!(source.has_loose_priority_conflict_definition());
        assert!(source.has_precompiled_priority_conflict_definition());
    }
}
