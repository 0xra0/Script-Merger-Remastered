//! The indexed file record that aggregates contributing mods.
//!
//! This is the Rust counterpart of `FileIndex/ModFile.cs`. A conflict can
//! represent a whole file or one script symbol; all providers are kept here
//! and conflict decisions use the current load order, so priority edits do
//! not require another scan. The semantic decision core is delegated to the
//! ported `mod_file_conflict_analysis` module, and XML override policy to the
//! ported `xml_override_policy` engine.

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::enum_conflict_analysis::EnumConflictSource;
use crate::file_hash::FileHash;
use crate::game_paths::{mod_script_base, GamePaths, BUNDLE_BASE};
use crate::mod_file_categories::{self, CategoryId, ModFileCategory};
use crate::mod_file_conflict_analysis::{
    analyze_mod_file_conflicts, ModFileConflictInput, ModFileConflictSource,
};
use crate::mod_file_paths::{self, is_script, is_text_file, is_xml};
use crate::precompiled_conflict_analysis::PrecompiledConflictAnalysis;
use crate::scoped_script_member::ScopedScriptMemberError;
use crate::xml_definition_order_diagnostics::{
    XmlDefinitionOrderInput, XmlDefinitionOrderLoadSetting, XmlDefinitionOrderOutcome,
    XmlDefinitionOrderSource, XmlDefinitionOrderTooltipInfo,
};
use crate::xml_override_policy::{resolve_xml_override_policy, resolve_xml_variant_competitions};
use crate::xml_override_tooltips::{describe_xml_override_conflict, XmlOverrideTooltipInfo};

/// A captured view of the current load order.
///
/// The C# classes reach the live `CustomLoadOrder` through a
/// `Func<CustomLoadOrder>` so later priority edits change conflict results.
/// The Rust data model stores the latest snapshot instead; callers refresh it
/// by assigning a new value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadOrderSnapshot {
    pub is_valid: bool,
    pub mods: Vec<BlobModLoadSetting>,
}

/// Errors produced by path-resolution helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModFileError {
    /// C# throws `NotImplementedException` for unmergeable categories.
    UnsupportedCategory,
    /// C# throws `InvalidOperationException` when no bundle was recorded.
    MissingBundle {
        mod_name: String,
        resource_path: String,
    },
    /// C# would throw a `NullReferenceException` without a game directory.
    GameDirectoryUnavailable,
    /// C# would throw a `NullReferenceException` without a mods directory.
    ModsDirectoryUnavailable,
}

impl std::fmt::Display for ModFileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedCategory => write!(formatter, "unsupported category"),
            Self::MissingBundle {
                mod_name,
                resource_path,
            } => write!(
                formatter,
                "No bundle was recorded for mod '{mod_name}' and resource '{resource_path}'."
            ),
            Self::GameDirectoryUnavailable => write!(formatter, "no game directory"),
            Self::ModsDirectoryUnavailable => write!(formatter, "no mods directory"),
        }
    }
}

impl std::error::Error for ModFileError {}

/// One indexed file or script symbol with every contributing mod.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModFile {
    pub vanilla_script_file: Option<String>,
    pub relative_path: String,
    pub mods: Vec<FileHash>,
    pub bundle_name: Option<String>,
    indexed_category_override: Option<CategoryId>,
    pub load_order: Option<LoadOrderSnapshot>,
}

impl ModFile {
    /// `new ModFile(relPath, bundlePath)`.
    pub fn new(relative_path: impl Into<String>, bundle_path: Option<&str>) -> Self {
        Self {
            relative_path: relative_path.into(),
            bundle_name: bundle_path.map(path_file_name),
            ..Self::default()
        }
    }

    /// The resolved category, honoring the scanner's indexed override.
    pub fn category(&self) -> CategoryId {
        if let Some(override_category) = self.indexed_category_override {
            return override_category;
        }

        if self.bundle_name.is_none() {
            if !is_script(&self.relative_path) {
                if !is_xml(&self.relative_path) {
                    return CategoryId::FlatNotMergeable;
                }

                return CategoryId::Xml;
            }

            return CategoryId::Script;
        }

        if !is_text_file(&self.relative_path) {
            return CategoryId::BundleNotMergeable;
        }

        CategoryId::BundleText
    }

    /// The category definition for display strings.
    pub fn category_definition(&self) -> &'static ModFileCategory {
        mod_file_categories::category(self.category())
    }

    pub fn indexed_category_override(&self) -> Option<CategoryId> {
        self.indexed_category_override
    }

    pub fn set_indexed_category_override(&mut self, category: Option<CategoryId>) {
        self.indexed_category_override = category;
    }

    /// `ModFile.IsBundleContent`.
    pub fn is_bundle_content(&self) -> bool {
        self.bundle_name.is_some()
    }

    /// Whether a load-order object exists and its last read succeeded. In C#
    /// `order?.IsValid != false` treats a missing order as usable.
    pub fn is_order_effective(&self) -> bool {
        self.load_order.as_ref().is_none_or(|order| order.is_valid)
    }

    /// The captured load-order settings, or an empty list without an order.
    pub fn load_settings(&self) -> Vec<BlobModLoadSetting> {
        self.load_order
            .as_ref()
            .map(|order| order.mods.clone())
            .unwrap_or_default()
    }

    /// `ModFile.ParticipatingSources` as indices into `mods`.
    ///
    /// Sources are kept so re-enabled mods can return without a rescan; when
    /// settings cannot be read the sources are retained.
    pub fn participating_sources(&self) -> Vec<usize> {
        if self.load_order.as_ref().map(|order| order.is_valid) != Some(true) {
            return (0..self.mods.len()).collect();
        }

        let settings = self.load_settings();
        self.mods
            .iter()
            .enumerate()
            .filter(|(_, source)| {
                let setting = settings
                    .iter()
                    .find(|setting| setting.mod_name.eq_ignore_ascii_case(&source.name));
                !source.is_disabled_by(setting)
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The policy engine input built from this file's XML override metadata.
    pub fn xml_definition_input(&self) -> XmlDefinitionOrderInput {
        XmlDefinitionOrderInput {
            relative_path: self.relative_path.clone(),
            category: self.category(),
            mods: self
                .mods
                .iter()
                .map(|source| XmlDefinitionOrderSource {
                    name: source.name.clone(),
                    runtime_order_name: source.runtime_order_name.clone(),
                    source_directory: source.source_directory.clone(),
                    origin: source.origin.clone(),
                    mod_io_id: source.mod_io_id,
                    xml_override_info: source
                        .xml_override_info
                        .as_ref()
                        .map(definition_order_info)
                        .unwrap_or_else(definition_order_info_default),
                })
                .collect(),
        }
    }

    /// `ModFile.HasNoActiveVariantPair`.
    ///
    /// Disabled mods and replaced item lists can leave no appearance
    /// conflicts to show.
    pub fn has_no_active_variant_pair(&self) -> bool {
        let has_competitions = self
            .mods
            .first()
            .and_then(|source| source.xml_override_info.as_ref())
            .and_then(|info| info.variant_competitions.as_ref())
            .is_some_and(|competitions| !competitions.is_empty());

        if !has_competitions {
            return false;
        }

        let input = self.xml_definition_input();
        let settings = definition_order_settings(&self.load_settings());
        resolve_xml_variant_competitions(Some(&input), &settings)
            .is_some_and(|resolutions| resolutions.is_empty())
    }

    fn conflict_input(&self) -> Result<ModFileConflictInput, ScopedScriptMemberError> {
        let category = self.category();
        let mut xml_override_policy_suppresses_conflict = false;
        let mut xml_has_no_active_variant_pair = false;

        if category == CategoryId::XmlDefinitionOverride {
            let input = self.xml_definition_input();
            let settings = definition_order_settings(&self.load_settings());
            let resolution = resolve_xml_override_policy(Some(&input), &settings);
            xml_override_policy_suppresses_conflict = matches!(
                resolution.outcome,
                XmlDefinitionOrderOutcome::ExtensionBeforeDefault
                    | XmlDefinitionOrderOutcome::DisabledDefaultDefinition
            );
            xml_has_no_active_variant_pair = self.has_no_active_variant_pair();
        }

        let input = ModFileConflictInput {
            relative_path: self.relative_path.clone(),
            category,
            mods: self
                .mods
                .iter()
                .map(|source| ModFileConflictSource {
                    name: source.name.clone(),
                    hash: source.hash.clone(),
                    is_external: source.is_external(),
                    loose_script_kinds: source.loose_script_kinds,
                    precompiled_script_kinds: source.precompiled_script_kinds,
                    is_loose_script_vanilla_equivalent: source.is_loose_script_vanilla_equivalent,
                    scoped_member: source.scoped_member.clone(),
                    scoped_member_type: source.scoped_member_type.clone(),
                    enum_additions: source.enum_additions.clone(),
                })
                .collect(),
            load_order: self.load_order.as_ref().map(|order| order.mods.clone()),
            load_order_valid: self.load_order.as_ref().map(|order| order.is_valid),
            xml_override_policy_suppresses_conflict,
            xml_has_no_active_variant_pair,
        };

        Ok(input)
    }

    /// Evaluate the analysis once for the conflict accessors.
    pub fn conflict_analysis(
        &self,
    ) -> Result<crate::mod_file_conflict_analysis::ModFileConflictAnalysis, ScopedScriptMemberError>
    {
        analyze_mod_file_conflicts(&self.conflict_input()?)
    }

    /// `ModFile.HasConflict`.
    pub fn has_conflict(&self) -> Result<bool, ScopedScriptMemberError> {
        Ok(self.conflict_analysis()?.has_conflict)
    }

    /// `ModFile.IsScopedMember`.
    pub fn is_scoped_member(&self) -> bool {
        self.relative_path.starts_with("Fields\\") || self.relative_path.starts_with("Defaults\\")
    }

    /// `ModFile.GetPrecompiledAnalysis`.
    ///
    /// An explicitly supplied settings slice overrides the current order. The
    /// C# constructor treats a missing order as known (`IsValid != false`),
    /// matching the `order_known` flag below.
    pub fn get_precompiled_analysis(
        &self,
        settings: Option<&[BlobModLoadSetting]>,
    ) -> PrecompiledConflictAnalysis {
        let order_known = settings.is_some() || self.is_order_effective();
        let effective = match settings {
            Some(values) => values.to_vec(),
            None => self.load_settings(),
        };

        analyze_precompiled_from_mods(&self.mods, &effective, order_known)
    }

    /// `ModFile.HasPrecompiledPriorityConflict`.
    pub fn has_precompiled_priority_conflict(&self) -> Result<bool, ScopedScriptMemberError> {
        Ok(self.conflict_analysis()?.has_precompiled_priority_conflict)
    }

    /// `ModFile.HasBlobLooseConflict`.
    pub fn has_blob_loose_conflict(&self) -> Result<bool, ScopedScriptMemberError> {
        Ok(self.conflict_analysis()?.has_blob_loose_conflict)
    }

    /// `ModFile.HasBlockedLooseWrapperConflict`.
    pub fn has_blocked_loose_wrapper_conflict(&self) -> Result<bool, ScopedScriptMemberError> {
        Ok(self.conflict_analysis()?.has_blocked_loose_wrapper_conflict)
    }

    /// `ModFile.ScopedMemberConflict`.
    pub fn scoped_member_conflict(&self) -> Result<bool, ScopedScriptMemberError> {
        Ok(self.conflict_analysis()?.scoped_member_conflict)
    }

    /// `ModFile.GetConflictDisplaySources` as indices into `mods`.
    pub fn get_conflict_display_sources(&self) -> Result<Vec<usize>, ScopedScriptMemberError> {
        Ok(self.conflict_analysis()?.display_sources)
    }

    /// `ModFile.ContainsMod`.
    pub fn contains_mod(&self, mod_name: &str) -> bool {
        self.mods
            .iter()
            .any(|mod_file| mod_file.name.eq_ignore_ascii_case(mod_name))
    }

    /// `ModFile.GetBundleName`.
    pub fn get_bundle_name(&self, mod_name: &str) -> Option<String> {
        let source_bundle_name = self
            .mods
            .iter()
            .find(|mod_file| mod_file.name.eq_ignore_ascii_case(mod_name))
            .and_then(|mod_file| mod_file.bundle_name.as_ref());

        match source_bundle_name {
            Some(bundle) if !bundle.trim().is_empty() => Some(bundle.clone()),
            _ => self.bundle_name.clone(),
        }
    }

    /// `ModFile.GetVanillaFile`.
    pub fn get_vanilla_file(&self, game: &GamePaths) -> Result<String, ModFileError> {
        match self.category() {
            CategoryId::PrecompiledScript => {
                Ok(self.vanilla_script_file.clone().unwrap_or_default())
            }
            CategoryId::Script => {
                let scripts = game
                    .scripts_directory()
                    .ok_or(ModFileError::GameDirectoryUnavailable)?;
                let vanilla = windows_join(&[&scripts, &self.relative_path]);

                if std::path::Path::new(&vanilla).exists() {
                    return Ok(vanilla);
                }

                let dlc_relative = windows_join(&[r"content\scripts", &self.relative_path]);
                Ok(game
                    .game_directory()
                    .and_then(|directory| {
                        crate::official_game_content::find_dlc_loose_file(directory, &dlc_relative)
                    })
                    .unwrap_or(vanilla))
            }
            CategoryId::Xml => {
                let game_directory = game
                    .game_directory()
                    .ok_or(ModFileError::GameDirectoryUnavailable)?;
                Ok(windows_join(&[game_directory, &self.relative_path]))
            }
            _ => Err(ModFileError::UnsupportedCategory),
        }
    }

    /// `ModFile.GetSemanticConflictDescription`.
    ///
    /// The strings are the English catalog fallbacks; the live application
    /// routes them through its translation catalog.
    pub fn get_semantic_conflict_description(&self) -> Result<String, ScopedScriptMemberError> {
        match self.category() {
            CategoryId::PrecompiledScript => {
                if self.relative_path.starts_with("Enums\\") {
                    return Ok("These mods use the same number for different options. One mod can mistake another mod's option for its own. Changing priority cannot fix this. See Diagnostics for the affected mods.".to_owned());
                }

                if self.is_scoped_member() {
                    return Ok("These mods give the same script field different definitions or starting values. See Diagnostics for merge options.".to_owned());
                }

                let analysis = self.get_precompiled_analysis(None);

                if analysis.has_wrapper_conflict() {
                    return Ok(analysis.describe());
                }

                let has_priority_conflict = self.has_precompiled_priority_conflict()?;
                let has_blob_loose_conflict = self.has_blob_loose_conflict()?;

                if has_priority_conflict && has_blob_loose_conflict {
                    return Ok("Multiple compiled scripts (.rsblob) and a loose script (.ws) provide this definition.\nLoad order selects a compiled version, which overrides the loose-script changes. See Diagnostics for guidance.".to_owned());
                }

                if has_priority_conflict {
                    return Ok("Multiple compiled scripts (.rsblob) provide this definition.\nLoad order selects one version. See Diagnostics for guidance.".to_owned());
                }

                if has_blob_loose_conflict {
                    return Ok(if self.relative_path.starts_with("Functions\\") {
                        "The compiled script overrides these loose-script changes.\nChanging priority or merging loose scripts alone will not restore them. See Diagnostics for merge options.".to_owned()
                    } else {
                        "The compiled definition overrides the loose definition.\nChanging priority or merging loose scripts alone will not restore it. See Diagnostics for merge options.".to_owned()
                    });
                }

                Ok(String::new())
            }
            CategoryId::XmlDefinitionOverride => {
                let tooltip = crate::xml_override_tooltips::XmlOverrideTooltipFile {
                    relative_path: self.relative_path.clone(),
                    category: self.category(),
                    sources: self
                        .mods
                        .iter()
                        .map(|source| crate::xml_override_tooltips::XmlOverrideTooltipSource {
                            name: source.name.clone(),
                            runtime_order_name: source.runtime_order_name.clone(),
                            source_directory: source.source_directory.clone(),
                            origin: source.origin.clone(),
                            mod_io_id: source.mod_io_id,
                            xml_override_info: source.xml_override_info.clone(),
                        })
                        .collect(),
                    current_load_order_valid: self
                        .load_order
                        .as_ref()
                        .map(|order| order.is_valid),
                    current_load_order_settings: definition_order_settings(&self.load_settings()),
                };

                Ok(describe_xml_override_conflict(&tooltip))
            }
            CategoryId::Script => Ok("These mods provide different versions of the same script file.\nMerge the versions to combine their changes.".to_owned()),
            CategoryId::Xml => Ok("These mods provide different versions of the same XML file.\nMerge the versions to combine their changes.".to_owned()),
            CategoryId::BundleText => Ok("These mods provide different versions of the same bundled text file.\nMerge the versions to combine their changes.".to_owned()),
            CategoryId::DlcBundleResource => Ok("These DLCs supply the same resource.\nDLC load order selects the active version; the resource cannot be merged.".to_owned()),
            CategoryId::BundleNotMergeable => Ok("These mods supply the same non-text resource.\nLoad order selects the active version; the resource cannot be merged.".to_owned()),
            CategoryId::FlatNotMergeable => Ok("These mods supply the same loose file.\nScript Merger does not support merging this file type.".to_owned()),
        }
    }

    /// `ModFile.GetModFile`.
    pub fn get_mod_file(&self, mod_name: &str, game: &GamePaths) -> Result<String, ModFileError> {
        let source = self
            .mods
            .iter()
            .find(|mod_file| mod_file.name.eq_ignore_ascii_case(mod_name));

        if let Some(source) = source {
            if let Some(path) = source.source_file_path.as_ref() {
                if !path.trim().is_empty() {
                    return Ok(path.clone());
                }
            }
        }

        let mods_directory = game
            .mods_directory()
            .ok_or(ModFileError::ModsDirectoryUnavailable)?;
        let source_directory = source
            .and_then(|source| source.source_directory.as_ref())
            .filter(|directory| !directory.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| windows_join(&[&mods_directory, mod_name]));

        match self.category() {
            CategoryId::FlatNotMergeable => {
                Ok(windows_join(&[&source_directory, &self.relative_path]))
            }
            CategoryId::Script => Ok(windows_join(&[
                &source_directory,
                &mod_script_base(),
                &self.relative_path,
            ])),
            CategoryId::Xml => Ok(windows_join(&[&source_directory, &self.relative_path])),
            category if mod_file_categories::category(category).is_bundled() => {
                let bundle_name = self.get_bundle_name(mod_name).unwrap_or_default();

                if bundle_name.trim().is_empty() {
                    return Err(ModFileError::MissingBundle {
                        mod_name: mod_name.to_owned(),
                        resource_path: self.relative_path.clone(),
                    });
                }

                Ok(windows_join(&[
                    &source_directory,
                    BUNDLE_BASE,
                    &bundle_name,
                ]))
            }
            _ => Err(ModFileError::UnsupportedCategory),
        }
    }
}

impl std::fmt::Display for ModFile {
    /// `ModFile.ToString`.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.mods.len() == 1 {
            write!(formatter, "(1 mod) {}", self.relative_path)
        } else {
            write!(
                formatter,
                "({} mods) {}",
                self.mods.len(),
                self.relative_path
            )
        }
    }
}

fn analyze_precompiled_from_mods(
    mods: &[FileHash],
    settings: &[BlobModLoadSetting],
    order_known: bool,
) -> PrecompiledConflictAnalysis {
    let sources: Vec<crate::precompiled_conflict_analysis::PrecompiledConflictSource> = mods
        .iter()
        .map(
            |source| crate::precompiled_conflict_analysis::PrecompiledConflictSource {
                name: source.name.clone(),
                is_external: source.is_external(),
                loose_script_kinds: source.loose_script_kinds,
                precompiled_script_kinds: source.precompiled_script_kinds,
                is_loose_script_vanilla_equivalent: source.is_loose_script_vanilla_equivalent,
            },
        )
        .collect();

    crate::precompiled_conflict_analysis::analyze_precompiled_conflicts(
        &sources,
        settings,
        order_known,
    )
}

/// The C# `CreateInputs` default for sources without tooltip metadata.
fn definition_order_info_default() -> XmlDefinitionOrderTooltipInfo {
    XmlDefinitionOrderTooltipInfo {
        key: crate::xml_equipment_variant_analysis::XmlOverrideDefinitionKey {
            context: String::new(),
            container: String::new(),
            definition_type: String::new(),
            identity: String::new(),
        },
        parameter: String::new(),
        value: String::new(),
        is_whole_definition_conflict: false,
        policies: Vec::new(),
        has_vanilla_definition: None,
        definition_source_count: 0,
        declaration_count: 0,
        variant_definition_type: None,
        variant_competitions: None,
    }
}

/// Project a scan-time tooltip info into the definition-order projection.
fn definition_order_info(info: &XmlOverrideTooltipInfo) -> XmlDefinitionOrderTooltipInfo {
    XmlDefinitionOrderTooltipInfo {
        key: info.key.clone(),
        parameter: info.parameter.clone(),
        value: info.value.clone(),
        is_whole_definition_conflict: info.is_whole_definition_conflict,
        policies: info.policies.clone(),
        has_vanilla_definition: info.has_vanilla_definition,
        definition_source_count: info.definition_source_count,
        declaration_count: info.declaration_count,
        variant_definition_type: info.variant_definition_type.clone(),
        variant_competitions: info.variant_competitions.clone(),
    }
}

fn definition_order_settings(
    settings: &[BlobModLoadSetting],
) -> Vec<XmlDefinitionOrderLoadSetting> {
    settings
        .iter()
        .map(|setting| XmlDefinitionOrderLoadSetting {
            mod_name: setting.mod_name.clone(),
            is_enabled: setting.is_enabled,
            priority: setting.priority,
            is_external: setting.is_external,
            state_known: setting.state_known,
        })
        .collect()
}

/// Convert a definition-order projection back into the runtime tooltip info
/// shape. Kept for symmetry with `definition_order_info`; the projections
/// differ only in the equipment-variant field.
#[allow(dead_code)]
fn to_runtime_tooltip_info(info: &XmlDefinitionOrderTooltipInfo) -> XmlOverrideTooltipInfo {
    XmlOverrideTooltipInfo {
        key: info.key.clone(),
        parameter: info.parameter.clone(),
        value: info.value.clone(),
        is_whole_definition_conflict: info.is_whole_definition_conflict,
        policies: info.policies.clone(),
        equipment_variants: None,
        declaration_count: info.declaration_count,
        has_vanilla_definition: info.has_vanilla_definition,
        definition_source_count: info.definition_source_count,
        variant_competitions: info.variant_competitions.clone(),
        variant_definition_type: info.variant_definition_type.clone(),
    }
}

fn path_file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or(path)
        .to_owned()
}

/// Build a filesystem path the way C# `Path.Combine` does: segments joined
/// with the platform separator.
fn windows_join(parts: &[&str]) -> String {
    use std::path::PathBuf;
    let mut path = PathBuf::new();
    for part in parts {
        path.push(part);
    }
    path.to_string_lossy().into_owned()
}

/// `EnumConflictAnalysis.Sources` projection entry.
pub fn enum_conflict_source(source: &FileHash) -> EnumConflictSource {
    EnumConflictSource {
        name: source.name.clone(),
        has_precompiled_script_definition: source.has_precompiled_script_definition(),
        enum_additions: source.enum_additions.clone(),
    }
}

// Re-exported path helpers mirror the C# statics on `ModFile`.
pub use mod_file_paths::{
    get_mod_name_from_path, is_bundle as is_bundle_path, is_rs_blob as is_rs_blob_path,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_symbols::ScriptSymbolKind;
    use crate::xml_equipment_variant_analysis::XmlOverrideDefinitionKey;

    fn xml_info(policy: &str) -> XmlOverrideTooltipInfo {
        XmlOverrideTooltipInfo {
            key: XmlOverrideDefinitionKey {
                context: "Normal".to_owned(),
                container: "items".to_owned(),
                definition_type: "item".to_owned(),
                identity: "sword".to_owned(),
            },
            parameter: "@damage".to_owned(),
            value: String::new(),
            is_whole_definition_conflict: false,
            policies: vec![policy.to_owned()],
            equipment_variants: None,
            declaration_count: 1,
            has_vanilla_definition: Some(false),
            definition_source_count: 0,
            variant_competitions: None,
            variant_definition_type: None,
        }
    }

    #[test]
    fn categories_follow_the_bundle_and_extension_rules() {
        let mut file = ModFile::new(r"scripts\player.ws", None);
        assert_eq!(file.category(), CategoryId::Script);

        file.relative_path = r"items\sword.xml".to_owned();
        assert_eq!(file.category(), CategoryId::Xml);

        file.relative_path = "readme.txt".to_owned();
        assert_eq!(file.category(), CategoryId::FlatNotMergeable);

        file.relative_path = "text.csv".to_owned();
        assert_eq!(file.category(), CategoryId::FlatNotMergeable);

        file.relative_path = r"bundles\text.csv".to_owned();
        file.bundle_name = Some("base.bundle".to_owned());
        assert_eq!(file.category(), CategoryId::BundleText);

        file.relative_path = r"bundles\model.model".to_owned();
        assert_eq!(file.category(), CategoryId::BundleNotMergeable);

        file.set_indexed_category_override(Some(CategoryId::DlcBundleResource));
        assert_eq!(file.category(), CategoryId::DlcBundleResource);
    }

    #[test]
    fn ordinary_files_conflict_only_with_two_participating_sources() {
        let mut file = ModFile::new(r"scripts\player.ws", None);
        assert!(!file.has_conflict().unwrap());

        file.mods = vec![FileHash::new("modA"), FileHash::new("modB")];
        assert!(file.has_conflict().unwrap());

        // A disabled source stops the conflict when the order is valid.
        file.load_order = Some(LoadOrderSnapshot {
            is_valid: true,
            mods: vec![BlobModLoadSetting {
                mod_name: "modB".to_owned(),
                is_enabled: Some(false),
                ..BlobModLoadSetting::new("modB")
            }],
        });
        assert!(!file.has_conflict().unwrap());
        assert_eq!(file.participating_sources(), vec![0]);
    }

    #[test]
    fn xml_override_policy_can_suppress_the_conflict_flag() {
        // Extension before default in XML order is a warning-level outcome.
        let extension = FileHash {
            xml_override_info: Some(xml_info("extend")),
            runtime_order_name: Some("dlc_a".to_owned()),
            ..FileHash::new("Extension")
        };
        let default_definition = FileHash {
            xml_override_info: Some(xml_info("default")),
            runtime_order_name: Some("dlc_z".to_owned()),
            ..FileHash::new("Default")
        };
        let mut file = ModFile::new(r"Normal\items\item\sword", None);
        file.set_indexed_category_override(Some(CategoryId::XmlDefinitionOverride));
        file.mods = vec![extension, default_definition];

        assert!(!file.has_conflict().unwrap());

        // With the default source earlier in XML order the extend applies
        // after it and the conflict stands.
        let extension = FileHash {
            xml_override_info: Some(xml_info("extend")),
            runtime_order_name: Some("dlc_z".to_owned()),
            ..FileHash::new("Extension")
        };
        let default_definition = FileHash {
            xml_override_info: Some(xml_info("default")),
            runtime_order_name: Some("dlc_a".to_owned()),
            ..FileHash::new("Default")
        };
        file.mods = vec![extension, default_definition];
        assert!(file.has_conflict().unwrap());
    }

    #[test]
    fn bundle_names_resolve_from_the_requested_source() {
        let mut file = ModFile::new(r"bundles\text.csv", Some(r"modA\content\base.bundle"));
        file.mods = vec![
            FileHash {
                bundle_name: Some("override.bundle".to_owned()),
                ..FileHash::new("modA")
            },
            FileHash::new("modB"),
        ];

        assert_eq!(file.is_bundle_content(), true);
        assert_eq!(
            file.get_bundle_name("modA").as_deref(),
            Some("override.bundle")
        );
        assert_eq!(file.get_bundle_name("modB").as_deref(), Some("base.bundle"));
        // C# falls back to the file-level bundle for unknown mods.
        assert_eq!(
            file.get_bundle_name("missing").as_deref(),
            Some("base.bundle")
        );
    }

    #[test]
    fn mod_and_vanilla_paths_follow_the_category_layout() {
        let base = std::env::temp_dir().join(format!("smr-modfile-{}", std::process::id()));
        let game_dir = base.join("game");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(game_dir.join("content/content0/scripts")).unwrap();
        std::fs::write(game_dir.join("content/content0/scripts/player.ws"), b"").unwrap();
        std::fs::create_dir_all(game_dir.join("DLC/ep1")).unwrap();
        std::fs::write(game_dir.join("DLC/ep1/dlc.ws"), b"").unwrap();

        let game = GamePaths::for_folders(
            game_dir.to_str(),
            base.join("mods").to_str().unwrap(),
            game_dir.join("content/content0/scripts").to_str().unwrap(),
        );

        let script = ModFile::new("player.ws", None);
        assert_eq!(
            script.get_vanilla_file(&game).unwrap().replace('\\', "/"),
            game_dir
                .join("content/content0/scripts/player.ws")
                .to_string_lossy()
                .replace('\\', "/")
        );

        let missing = ModFile::new("missing.ws", None);
        assert_eq!(
            missing
                .get_vanilla_file(&game)
                .unwrap()
                .replace('\\', "/")
                .ends_with("DLC/ep1/missing.ws"),
            false
        );

        let xml = ModFile::new(r"items\sword.xml", None);
        assert_eq!(
            xml.get_vanilla_file(&game).unwrap().replace('\\', "/"),
            game_dir
                .join("items/sword.xml")
                .to_string_lossy()
                .replace('\\', "/")
        );

        let mut file = ModFile::new("player.ws", None);
        file.mods = vec![FileHash::new("modA")];
        assert!(file
            .get_mod_file("modA", &game)
            .unwrap()
            .replace('\\', "/")
            .ends_with("mods/modA/content/scripts/player.ws"));

        // An indexed bundle resource without a recorded bundle name fails.
        let mut indexed = ModFile::new(r"bundles\text.csv", None);
        indexed.set_indexed_category_override(Some(CategoryId::BundleText));
        assert!(matches!(
            indexed.get_mod_file("modB", &game),
            Err(ModFileError::MissingBundle { .. })
        ));

        // The file-level bundle name backs unknown mods.
        let bundle = ModFile::new(r"bundles\text.csv", Some(r"modA\content\base.bundle"));
        assert!(bundle
            .get_mod_file("modB", &game)
            .unwrap()
            .ends_with("base.bundle"));

        let flat = ModFile::new("readme.txt", None);
        assert!(matches!(
            flat.get_vanilla_file(&game),
            Err(ModFileError::UnsupportedCategory)
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn semantic_descriptions_match_the_conflict_shape() {
        let mut file = ModFile::new(r"Functions\Actor.ws", None);
        file.set_indexed_category_override(Some(CategoryId::PrecompiledScript));
        file.mods = vec![FileHash::new("modA"), FileHash::new("modB")];

        assert_eq!(file.get_semantic_conflict_description().unwrap(), "");

        for mod_file in &mut file.mods {
            mod_file.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        }
        assert_eq!(
            file.get_semantic_conflict_description().unwrap(),
            "Multiple compiled scripts (.rsblob) provide this definition.\nLoad order selects one version. See Diagnostics for guidance."
        );

        // Turn the second source into a loose-only provider.
        file.mods[1].precompiled_script_kinds = ScriptSymbolKind::NONE;
        file.mods[1].loose_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        // One compiled plus one loose source reports the override guidance.
        assert_eq!(
            file.get_semantic_conflict_description().unwrap(),
            "The compiled script overrides these loose-script changes.\nChanging priority or merging loose scripts alone will not restore them. See Diagnostics for merge options."
        );

        // A second compiled source turns it into the combined description.
        let mut third = FileHash::new("modC");
        third.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
        file.mods.push(third);
        assert_eq!(
            file.get_semantic_conflict_description().unwrap(),
            "Multiple compiled scripts (.rsblob) and a loose script (.ws) provide this definition.\nLoad order selects a compiled version, which overrides the loose-script changes. See Diagnostics for guidance."
        );

        file.relative_path = r"Enums\EArmor".to_owned();
        assert!(file
            .get_semantic_conflict_description()
            .unwrap()
            .starts_with("These mods use the same number"));

        let mut script = ModFile::new(r"scripts\player.ws", None);
        script.mods = vec![FileHash::new("modA"), FileHash::new("modB")];
        assert_eq!(
            script.get_semantic_conflict_description().unwrap(),
            "These mods provide different versions of the same script file.\nMerge the versions to combine their changes."
        );
    }

    #[test]
    fn display_and_membership_helpers_match_csharp_output() {
        let mut file = ModFile::new(r"scripts\player.ws", None);
        assert_eq!(file.to_string(), "(0 mods) scripts\\player.ws");

        file.mods = vec![FileHash::new("modA")];
        assert_eq!(file.to_string(), "(1 mod) scripts\\player.ws");
        assert!(file.contains_mod("MODA"));
        assert!(!file.contains_mod("modB"));
    }
}
