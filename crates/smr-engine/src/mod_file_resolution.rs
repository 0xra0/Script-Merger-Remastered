//! File-index category selection and source/vanilla path resolution.
//!
//! This is the path-resolution portion of `FileIndex/ModFile.cs`. It deliberately
//! accepts filesystem observations as callbacks so the engine remains testable
//! and does not couple the model to a UI or a particular filesystem scan.

use crate::mod_file_categories::{category, CategoryId};
use crate::mod_file_paths::{is_script, is_text_file, is_xml};
use std::fmt;
use std::path::PathBuf;

pub const BUNDLE_BASE: &str = "content";
pub const MOD_SCRIPT_BASE: [&str; 2] = ["content", "scripts"];
pub const VANILLA_SCRIPT_BASE: [&str; 3] = ["content", "content0", "scripts"];

/// The path-bearing fields used by `FileHash` during ModFile resolution.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModFileSource {
    pub name: String,
    pub bundle_name: Option<String>,
    pub source_directory: Option<String>,
    pub source_file_path: Option<String>,
}

/// The current game/mod roots used by the original `GamePaths` service.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModFilePathContext {
    pub game_directory: String,
    pub mods_directory: String,
    pub scripts_directory: String,
}

impl ModFilePathContext {
    pub fn new(
        game_directory: impl Into<String>,
        mods_directory: impl Into<String>,
        scripts_directory: impl Into<String>,
    ) -> Self {
        Self {
            game_directory: game_directory.into(),
            mods_directory: mods_directory.into(),
            scripts_directory: scripts_directory.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModFileResolutionError {
    UnsupportedVanillaCategory(CategoryId),
    UnsupportedModCategory(CategoryId),
    MissingBundleName {
        mod_name: String,
        relative_path: String,
    },
}

impl fmt::Display for ModFileResolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVanillaCategory(category_id) => write!(
                f,
                "Can't get vanilla file for category '{}'.",
                category(*category_id).display_name()
            ),
            Self::UnsupportedModCategory(category_id) => write!(
                f,
                "Mod-file resolution is not implemented for category '{}'.",
                category(*category_id).display_name()
            ),
            Self::MissingBundleName {
                mod_name,
                relative_path,
            } => write!(
                f,
                "No bundle was recorded for mod '{mod_name}' and resource '{relative_path}'."
            ),
        }
    }
}

impl std::error::Error for ModFileResolutionError {}

/// Resolve the effective category using the same precedence as `ModFile.Category`.
/// An explicit indexed override wins, even when it differs from the file extension.
pub fn category_for_path(
    relative_path: &str,
    bundle_name: Option<&str>,
    indexed_override: Option<CategoryId>,
) -> CategoryId {
    if let Some(category_id) = indexed_override {
        return category_id;
    }

    if bundle_name.is_none() {
        if is_script(relative_path) {
            CategoryId::Script
        } else if is_xml(relative_path) {
            CategoryId::Xml
        } else {
            CategoryId::FlatNotMergeable
        }
    } else if is_text_file(relative_path) {
        CategoryId::BundleText
    } else {
        CategoryId::BundleNotMergeable
    }
}

pub fn is_bundle_content(bundle_name: Option<&str>) -> bool {
    bundle_name.is_some()
}

pub fn contains_mod(sources: &[ModFileSource], mod_name: &str) -> bool {
    sources
        .iter()
        .any(|source| invariant_ignore_case_eq(&source.name, mod_name))
}

/// Return the source-specific bundle name, falling back to the file-level name.
/// The first matching source wins, matching `FirstOrDefault` in the C# model.
pub fn get_bundle_name(
    sources: &[ModFileSource],
    file_bundle_name: Option<&str>,
    mod_name: &str,
) -> Option<String> {
    let source_bundle_name = sources
        .iter()
        .find(|source| invariant_ignore_case_eq(&source.name, mod_name))
        .and_then(|source| source.bundle_name.as_deref());

    match source_bundle_name {
        Some(name) if !is_null_or_whitespace(name) => Some(name.to_owned()),
        _ => file_bundle_name.map(str::to_owned),
    }
}

/// Resolve `ModFile.GetModFile` without touching the filesystem.
pub fn resolve_mod_file_path(
    category_id: CategoryId,
    relative_path: &str,
    file_bundle_name: Option<&str>,
    mod_name: &str,
    sources: &[ModFileSource],
    context: &ModFilePathContext,
) -> Result<String, ModFileResolutionError> {
    let source = sources
        .iter()
        .find(|source| invariant_ignore_case_eq(&source.name, mod_name));

    if let Some(path) = source
        .and_then(|value| value.source_file_path.as_deref())
        .filter(|value| !is_null_or_whitespace(value))
    {
        return Ok(path.to_owned());
    }

    let source_directory = source
        .and_then(|value| value.source_directory.as_deref())
        .filter(|value| !is_null_or_whitespace(value))
        .map(str::to_owned)
        .unwrap_or_else(|| join_path(&context.mods_directory, &[mod_name]));

    match category_id {
        CategoryId::FlatNotMergeable => Ok(join_path(&source_directory, &[relative_path])),
        CategoryId::Script => Ok(join_path(
            &source_directory,
            &[MOD_SCRIPT_BASE[0], MOD_SCRIPT_BASE[1], relative_path],
        )),
        CategoryId::Xml => Ok(join_path(&source_directory, &[relative_path])),
        other if category(other).is_bundled() => {
            let bundle_name = get_bundle_name(sources, file_bundle_name, mod_name)
                .filter(|value| !is_null_or_whitespace(value));
            let Some(bundle_name) = bundle_name else {
                return Err(ModFileResolutionError::MissingBundleName {
                    mod_name: mod_name.to_owned(),
                    relative_path: relative_path.to_owned(),
                });
            };
            Ok(join_path(&source_directory, &[BUNDLE_BASE, &bundle_name]))
        }
        other => Err(ModFileResolutionError::UnsupportedModCategory(other)),
    }
}

/// Resolve `ModFile.GetVanillaFile` using filesystem observations supplied by the caller.
/// `find_dlc_loose_file` receives the game root and `content/scripts/<relative path>`.
pub fn resolve_vanilla_file_path<FExists, FDlc>(
    category_id: CategoryId,
    relative_path: &str,
    vanilla_script_file: Option<&str>,
    context: &ModFilePathContext,
    file_exists: FExists,
    find_dlc_loose_file: FDlc,
) -> Result<String, ModFileResolutionError>
where
    FExists: Fn(&str) -> bool,
    FDlc: Fn(&str, &str) -> Option<String>,
{
    match category_id {
        CategoryId::PrecompiledScript => Ok(vanilla_script_file.unwrap_or_default().to_owned()),
        CategoryId::Xml => Ok(join_path(&context.game_directory, &[relative_path])),
        CategoryId::Script => {
            let vanilla_path = join_path(&context.scripts_directory, &[relative_path]);
            if file_exists(&vanilla_path) {
                return Ok(vanilla_path);
            }

            let dlc_relative_path = join_path("content", &["scripts", relative_path]);
            Ok(
                find_dlc_loose_file(&context.game_directory, &dlc_relative_path)
                    .unwrap_or(vanilla_path),
            )
        }
        other => Err(ModFileResolutionError::UnsupportedVanillaCategory(other)),
    }
}

fn is_null_or_whitespace(value: &str) -> bool {
    value.trim().is_empty()
}

fn invariant_ignore_case_eq(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn join_path(root: &str, parts: &[&str]) -> String {
    let mut path = PathBuf::from(root);
    for part in parts {
        path.push(part);
    }
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ModFilePathContext {
        ModFilePathContext::new("/game", "/game/Mods", "/game/content/content0/scripts")
    }

    fn source(name: &str) -> ModFileSource {
        ModFileSource {
            name: name.to_owned(),
            ..ModFileSource::default()
        }
    }

    #[test]
    fn category_selection_matches_bundle_and_extension_rules() {
        assert_eq!(
            category_for_path("player.ws", None, None),
            CategoryId::Script
        );
        assert_eq!(category_for_path("items.xml", None, None), CategoryId::Xml);
        assert_eq!(
            category_for_path("readme.json", None, None),
            CategoryId::FlatNotMergeable
        );
        assert_eq!(
            category_for_path("dialogue.csv", Some("base.bundle"), None),
            CategoryId::BundleText
        );
        assert_eq!(
            category_for_path("texture.dds", Some("base.bundle"), None),
            CategoryId::BundleNotMergeable
        );
    }

    #[test]
    fn indexed_category_override_has_highest_precedence() {
        assert_eq!(
            category_for_path("player.ws", None, Some(CategoryId::PrecompiledScript)),
            CategoryId::PrecompiledScript
        );
    }

    #[test]
    fn bundle_content_uses_nullness_not_whitespace() {
        assert!(!is_bundle_content(None));
        assert!(is_bundle_content(Some("")));
        assert!(is_bundle_content(Some("  ")));
    }

    #[test]
    fn contains_mod_uses_case_insensitive_first_class_matching() {
        let sources = vec![source("ModAlpha"), source("ModBeta")];
        assert!(contains_mod(&sources, "modalpha"));
        assert!(!contains_mod(&sources, "ModGamma"));
    }

    #[test]
    fn bundle_name_prefers_matching_source_bundle() {
        let mut value = source("ModAlpha");
        value.bundle_name = Some("source.bundle".to_owned());
        assert_eq!(
            get_bundle_name(&[value], Some("file.bundle"), "modalpha"),
            Some("source.bundle".to_owned())
        );
    }

    #[test]
    fn bundle_name_falls_back_for_missing_or_whitespace_source_value() {
        let mut value = source("ModAlpha");
        value.bundle_name = Some("  \t".to_owned());
        assert_eq!(
            get_bundle_name(&[value], Some("file.bundle"), "ModAlpha"),
            Some("file.bundle".to_owned())
        );
        assert_eq!(get_bundle_name(&[], None, "ModAlpha"), None);
    }

    #[test]
    fn first_matching_source_controls_bundle_fallback() {
        let mut first = source("ModAlpha");
        first.bundle_name = None;
        let mut second = source("modalpha");
        second.bundle_name = Some("second.bundle".to_owned());
        assert_eq!(
            get_bundle_name(&[first, second], Some("file.bundle"), "MODALPHA"),
            Some("file.bundle".to_owned())
        );
    }

    #[test]
    fn direct_source_file_path_wins_for_every_category() {
        let mut value = source("ModAlpha");
        value.source_file_path = Some("/external/already-resolved.bundle".to_owned());
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::PrecompiledScript,
                "Enums/EArmor",
                None,
                "modalpha",
                &[value],
                &context(),
            )
            .unwrap(),
            "/external/already-resolved.bundle"
        );
    }

    #[test]
    fn whitespace_source_file_path_is_ignored() {
        let mut value = source("ModAlpha");
        value.source_file_path = Some("  \n".to_owned());
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                "ModAlpha",
                &[value],
                &context(),
            )
            .unwrap(),
            "/game/Mods/ModAlpha/content/scripts/player.ws"
        );
    }

    #[test]
    fn script_path_uses_default_mod_directory_and_script_base() {
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::Script,
                "nested/player.ws",
                None,
                "ModAlpha",
                &[],
                &context()
            )
            .unwrap(),
            "/game/Mods/ModAlpha/content/scripts/nested/player.ws"
        );
    }

    #[test]
    fn script_path_uses_external_source_directory_when_present() {
        let mut value = source("ModAlpha");
        value.source_directory = Some("/modio/payload".to_owned());
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                "ModAlpha",
                &[value],
                &context()
            )
            .unwrap(),
            "/modio/payload/content/scripts/player.ws"
        );
    }

    #[test]
    fn whitespace_source_directory_uses_default_mod_directory() {
        let mut value = source("ModAlpha");
        value.source_directory = Some(" \t ".to_owned());
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::Xml,
                "definitions/items.xml",
                None,
                "ModAlpha",
                &[value],
                &context()
            )
            .unwrap(),
            "/game/Mods/ModAlpha/definitions/items.xml"
        );
    }

    #[test]
    fn xml_path_is_relative_to_mod_root() {
        let mut value = source("ModAlpha");
        value.source_directory = Some("/modio/payload".to_owned());
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::Xml,
                "content/definitions.xml",
                None,
                "ModAlpha",
                &[value],
                &context()
            )
            .unwrap(),
            "/modio/payload/content/definitions.xml"
        );
    }

    #[test]
    fn flat_non_mergeable_path_is_relative_to_mod_root() {
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::FlatNotMergeable,
                "readme.json",
                None,
                "ModAlpha",
                &[],
                &context()
            )
            .unwrap(),
            "/game/Mods/ModAlpha/readme.json"
        );
    }

    #[test]
    fn bundled_path_uses_source_specific_bundle_name() {
        let mut value = source("ModAlpha");
        value.bundle_name = Some("mod-specific.bundle".to_owned());
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::BundleText,
                "dialogue.csv",
                Some("file.bundle"),
                "ModAlpha",
                &[value],
                &context()
            )
            .unwrap(),
            "/game/Mods/ModAlpha/content/mod-specific.bundle"
        );
    }

    #[test]
    fn bundled_path_falls_back_to_file_level_bundle_name() {
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::BundleNotMergeable,
                "texture.dds",
                Some("shared.bundle"),
                "ModAlpha",
                &[],
                &context()
            )
            .unwrap(),
            "/game/Mods/ModAlpha/content/shared.bundle"
        );
    }

    #[test]
    fn bundled_path_without_bundle_name_returns_contextual_error() {
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::BundleText,
                "dialogue.csv",
                None,
                "ModAlpha",
                &[],
                &context()
            ),
            Err(ModFileResolutionError::MissingBundleName {
                mod_name: "ModAlpha".to_owned(),
                relative_path: "dialogue.csv".to_owned(),
            })
        );
    }

    #[test]
    fn precompiled_mod_path_is_not_implemented_without_direct_source_path() {
        assert_eq!(
            resolve_mod_file_path(
                CategoryId::PrecompiledScript,
                "Enums/EArmor",
                None,
                "ModAlpha",
                &[],
                &context()
            ),
            Err(ModFileResolutionError::UnsupportedModCategory(
                CategoryId::PrecompiledScript
            ))
        );
    }

    #[test]
    fn precompiled_vanilla_path_uses_optional_vanilla_script_file() {
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::PrecompiledScript,
                "Enums/EArmor",
                Some("/game/modzzSMR_MergedCompiled/content/precompiled.rsblob"),
                &context(),
                |_| false,
                |_, _| None,
            )
            .unwrap(),
            "/game/modzzSMR_MergedCompiled/content/precompiled.rsblob"
        );
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::PrecompiledScript,
                "Enums/EArmor",
                None,
                &context(),
                |_| false,
                |_, _| None
            )
            .unwrap(),
            ""
        );
    }

    #[test]
    fn xml_vanilla_path_is_relative_to_game_root() {
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::Xml,
                "definitions/items.xml",
                None,
                &context(),
                |_| false,
                |_, _| None
            )
            .unwrap(),
            "/game/definitions/items.xml"
        );
    }

    #[test]
    fn script_vanilla_path_prefers_existing_base_game_file() {
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                &context(),
                |path| path == "/game/content/content0/scripts/player.ws",
                |_, _| Some("/game/DLC/DLC1/content/scripts/player.ws".to_owned())
            )
            .unwrap(),
            "/game/content/content0/scripts/player.ws"
        );
    }

    #[test]
    fn script_vanilla_path_uses_dlc_file_when_base_game_file_is_missing() {
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                &context(),
                |_| false,
                |game, relative| {
                    assert_eq!(game, "/game");
                    assert_eq!(relative, "content/scripts/player.ws");
                    Some("/game/DLC/DLC1/content/scripts/player.ws".to_owned())
                }
            )
            .unwrap(),
            "/game/DLC/DLC1/content/scripts/player.ws"
        );
    }

    #[test]
    fn missing_vanilla_and_dlc_files_return_expected_base_path() {
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                &context(),
                |_| false,
                |_, _| None
            )
            .unwrap(),
            "/game/content/content0/scripts/player.ws"
        );
    }

    #[test]
    fn unsupported_vanilla_category_returns_typed_error() {
        assert_eq!(
            resolve_vanilla_file_path(
                CategoryId::BundleText,
                "dialogue.csv",
                None,
                &context(),
                |_| false,
                |_, _| None
            ),
            Err(ModFileResolutionError::UnsupportedVanillaCategory(
                CategoryId::BundleText
            ))
        );
    }
}
