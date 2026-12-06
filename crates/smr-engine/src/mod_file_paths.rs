//! File classification and mod-name extraction from `ModFile`.
//!
//! This is the path-helper portion of `FileIndex/ModFile.cs`. Both Windows and
//! Unix separators are accepted so the port can run cross-platform while
//! preserving the C# results for Windows game paths.

use std::fmt;

pub const MERGED_BUNDLE_CONTENT: &str = "Merged Bundle Content";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModFilePathError {
    PathTooShort,
    MissingModNameSeparator,
}

impl fmt::Display for ModFilePathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PathTooShort => f.write_str("The mod file path is shorter than the Mods directory prefix."),
            Self::MissingModNameSeparator => {
                f.write_str("The mod file path does not contain a separator after the mod name.")
            }
        }
    }
}

impl std::error::Error for ModFilePathError {}

pub fn is_script(path: &str) -> bool {
    ends_with_ignore_ascii_case(path, ".ws")
}

pub fn is_xml(path: &str) -> bool {
    ends_with_ignore_ascii_case(path, ".xml")
}

pub fn is_bundle(path: &str) -> bool {
    ends_with_ignore_ascii_case(path, ".bundle")
}

pub fn is_rs_blob(path: &str) -> bool {
    ends_with_ignore_ascii_case(path, ".rsblob")
}

pub fn is_precompiled_script_symbol(relative_path: &str) -> bool {
    ["Enums", "Fields", "Defaults", "Types", "Functions"]
        .iter()
        .any(|directory| has_directory_prefix(relative_path, directory))
}

pub fn is_text_file(path: &str) -> bool {
    [".ws", ".xml", ".txt", ".csv"]
        .iter()
        .any(|extension| ends_with_ignore_ascii_case(path, extension))
}

/// Extract the first directory below the configured Mods folder.
///
/// Paths outside the Mods directory belong to the merged bundle content. A
/// path inside the directory must contain another separator after the mod
/// name, matching the C# substring/index lookup contract.
pub fn get_mod_name_from_path(
    mod_file_path: &str,
    mods_directory: &str,
) -> Result<String, ModFilePathError> {
    if !starts_with_ignore_case(mod_file_path, mods_directory) {
        return Ok(MERGED_BUNDLE_CONTENT.to_owned());
    }

    let prefix_units = mods_directory.encode_utf16().count() + 1;
    let start = byte_index_after_utf16_units(mod_file_path, prefix_units)
        .ok_or(ModFilePathError::PathTooShort)?;
    let remainder = mod_file_path
        .get(start..)
        .ok_or(ModFilePathError::PathTooShort)?;
    let end = remainder
        .find(|character| character == '\\' || character == '/')
        .ok_or(ModFilePathError::MissingModNameSeparator)?;

    Ok(remainder[..end].to_owned())
}

fn ends_with_ignore_ascii_case(value: &str, suffix: &str) -> bool {
    value
        .get(value.len().saturating_sub(suffix.len())..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn has_directory_prefix(path: &str, directory: &str) -> bool {
    let Some(separator_index) = path.find(|character| character == '\\' || character == '/') else {
        return false;
    };
    path[..separator_index].eq_ignore_ascii_case(directory)
}

fn starts_with_ignore_case(value: &str, prefix: &str) -> bool {
    let prefix_chars = prefix.chars().count();
    value.chars().take(prefix_chars).collect::<String>().to_lowercase()
        == prefix.to_lowercase()
}

fn byte_index_after_utf16_units(value: &str, target_units: usize) -> Option<usize> {
    let mut units = 0;
    for (byte_index, character) in value.char_indices() {
        if units == target_units {
            return Some(byte_index);
        }
        units += character.len_utf16();
        if units > target_units {
            return None;
        }
    }
    (units == target_units).then_some(value.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_extensions_are_case_insensitive() {
        assert!(is_script("Scripts/PLAYER.WS"));
        assert!(is_xml("content.XML"));
        assert!(is_bundle("bundles/BASE.BUNDLE"));
        assert!(is_rs_blob("content/PRECOMPILED.RSBLOB"));
    }

    #[test]
    fn file_extensions_must_be_the_final_suffix() {
        assert!(!is_script("player.ws.bak"));
        assert!(!is_xml("items.xml.txt"));
        assert!(!is_bundle("base.bundle.old"));
        assert!(!is_rs_blob("precompiled.rsblob.tmp"));
    }

    #[test]
    fn precompiled_symbol_directories_are_case_insensitive() {
        for path in [
            r"Enums\EArmor",
            r"Fields\CActor\m_health",
            r"Defaults\CActor",
            r"Types\CActor",
            r"Functions\CActor::Update",
        ] {
            assert!(is_precompiled_script_symbol(path), "{path}");
        }
    }

    #[test]
    fn precompiled_symbol_directories_accept_unix_separators() {
        assert!(is_precompiled_script_symbol("enums/EArmor"));
        assert!(is_precompiled_script_symbol("fields/CActor/m_health"));
    }

    #[test]
    fn unrelated_or_partial_directory_names_are_not_symbols() {
        assert!(!is_precompiled_script_symbol(r"EnumFiles\EArmor"));
        assert!(!is_precompiled_script_symbol(r"Other\Enums\EArmor"));
        assert!(!is_precompiled_script_symbol("Enums"));
    }

    #[test]
    fn text_file_extensions_match_the_csharp_list() {
        for path in ["a.ws", "a.xml", "a.txt", "a.csv", "A.CSV"] {
            assert!(is_text_file(path), "{path}");
        }
        for path in ["a.json", "a.bundle", "a.rsblob", "a.png"] {
            assert!(!is_text_file(path), "{path}");
        }
    }

    #[test]
    fn mod_name_is_the_first_directory_below_mods() {
        assert_eq!(
            get_mod_name_from_path(
                r"C:\Games\Mods\modA\content\scripts\player.ws",
                r"C:\Games\Mods",
            )
            .unwrap(),
            "modA"
        );
    }

    #[test]
    fn mods_directory_prefix_is_case_insensitive_and_name_case_is_preserved() {
        assert_eq!(
            get_mod_name_from_path(
                r"c:\games\mods\MoD-B\content\scripts\player.ws",
                r"C:\Games\Mods",
            )
            .unwrap(),
            "MoD-B"
        );
    }

    #[test]
    fn paths_outside_mods_are_merged_bundle_content() {
        assert_eq!(
            get_mod_name_from_path(r"D:\Other\modA\file.ws", r"C:\Games\Mods").unwrap(),
            MERGED_BUNDLE_CONTENT
        );
    }

    #[test]
    fn unix_paths_are_supported() {
        assert_eq!(
            get_mod_name_from_path(
                "/game/mods/modA/content/scripts/player.ws",
                "/game/mods",
            )
            .unwrap(),
            "modA"
        );
    }

    #[test]
    fn unicode_mods_directory_prefix_uses_case_insensitive_matching() {
        assert_eq!(
            get_mod_name_from_path(
                r"C:\Users\élodie\Mods\modA\file.ws",
                r"C:\Users\Élodie\Mods",
            )
            .unwrap(),
            "modA"
        );
    }

    #[test]
    fn malformed_paths_inside_mods_return_specific_errors() {
        assert_eq!(
            get_mod_name_from_path(r"C:\Games\Mods", r"C:\Games\Mods"),
            Err(ModFilePathError::PathTooShort)
        );
        assert_eq!(
            get_mod_name_from_path(r"C:\Games\Mods\", r"C:\Games\Mods"),
            Err(ModFilePathError::MissingModNameSeparator)
        );
    }

    #[test]
    fn prefix_matching_preserves_the_csharp_startswith_contract() {
        assert_eq!(
            get_mod_name_from_path(
                r"C:\Games\ModsBackup\modA\file.ws",
                r"C:\Games\Mods",
            )
            .unwrap(),
            "ackup"
        );
    }
}
