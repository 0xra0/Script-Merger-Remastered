//! Selection of loose WitcherScript and compiled-blob inputs for a mod scan.
//!
//! This is the engine counterpart of `ModFileIndex.ScriptSources.cs`. It keeps
//! the original input spelling/order in its result while using absolute,
//! lexically normalized, case-insensitive paths only for the suppression test.

use serde::Serialize;
use std::collections::HashSet;
use std::io;

/// The active loose-script and compiled-blob inputs selected from one mod's
/// recursively discovered files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct LooseScriptInputs {
    pub scripts: Vec<String>,
    pub blobs: Vec<String>,
}

/// Select `.ws` files and `.rsblob` files, excluding loose scripts in a
/// `content` tree that has an immediate `content/precompiled.rsblob` file.
///
/// File names and directory comparisons are case-insensitive. The returned
/// paths retain their original spelling and input order. Paths are resolved
/// lexically like `Path.GetFullPath`; the filesystem is not queried and
/// symlinks are not resolved.
pub fn select_loose_script_inputs(all_files: &[String]) -> io::Result<LooseScriptInputs> {
    let has_relevant_relative_path = all_files.iter().any(|path| {
        (is_script_path(path) || is_rs_blob_path(path)) && needs_current_directory(path)
    });
    let current_directory = if has_relevant_relative_path {
        std::env::current_dir()?.to_string_lossy().into_owned()
    } else {
        String::new()
    };
    Ok(select_loose_script_inputs_with_base(
        all_files,
        &current_directory,
    ))
}

/// Match the C# `ModFileIndex.IsContentPrecompiledBlob` predicate.
///
/// A path qualifies only when its file name is `precompiled.rsblob` and its
/// immediate parent directory is named `content` (both case-insensitively).
pub fn is_content_precompiled_blob(path: &str) -> io::Result<bool> {
    let current_directory = if needs_current_directory(path) {
        std::env::current_dir()?.to_string_lossy().into_owned()
    } else {
        String::new()
    };
    Ok(content_precompiled_directory(path, &current_directory).is_some())
}

fn select_loose_script_inputs_with_base(
    all_files: &[String],
    current_directory: &str,
) -> LooseScriptInputs {
    let mut scripts = Vec::new();
    let mut blobs = Vec::new();

    for path in all_files {
        if is_script_path(path) {
            scripts.push(path.clone());
        } else if is_rs_blob_path(path) {
            blobs.push(path.clone());
        }
    }

    let precompiled_content_directories: HashSet<String> = blobs
        .iter()
        .filter_map(|path| content_precompiled_directory(path, current_directory))
        .map(|path| path.to_lowercase())
        .collect();

    let scripts = scripts
        .into_iter()
        .filter(|path| {
            script_content_directory(path, current_directory).is_none_or(|directory| {
                !precompiled_content_directories.contains(&directory.to_lowercase())
            })
        })
        .collect();

    LooseScriptInputs { scripts, blobs }
}

fn is_script_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".ws")
}

fn is_rs_blob_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".rsblob")
}

fn content_precompiled_directory(path: &str, current_directory: &str) -> Option<String> {
    let full_path = normalized_full_path(path, current_directory);
    if !path_file_name(&full_path).eq_ignore_ascii_case("precompiled.rsblob") {
        return None;
    }

    let parent = path_parent(&full_path)?;
    path_file_name(&parent)
        .eq_ignore_ascii_case("content")
        .then_some(parent)
}

fn script_content_directory(path: &str, current_directory: &str) -> Option<String> {
    let full_path = normalized_full_path(path, current_directory);
    let mut directory = path_parent(&full_path);
    let mut nearest_content = None;

    while let Some(current) = directory {
        let parent = path_parent(&current);

        if path_file_name(&current).eq_ignore_ascii_case("scripts")
            && parent
                .as_deref()
                .is_some_and(|value| path_file_name(value).eq_ignore_ascii_case("content"))
        {
            return parent;
        }

        if path_file_name(&current).eq_ignore_ascii_case("content") && nearest_content.is_none() {
            nearest_content = Some(current.clone());
        }

        directory = parent;
    }

    nearest_content
}

fn is_absolute_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.starts_with('/')
        || has_drive_prefix(&normalized) && normalized.as_bytes().get(2) == Some(&b'/')
}

fn needs_current_directory(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    if has_drive_prefix(&normalized) && normalized.as_bytes().get(2) == Some(&b'/') {
        return false;
    }
    if normalized.starts_with("//") {
        return false;
    }
    if cfg!(windows) && normalized.starts_with('/') {
        return true;
    }
    !is_absolute_path(&normalized)
}

fn has_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Resolve relative paths and collapse `.` / `..` without touching the disk.
/// Both slash styles are accepted so the same engine rules work with paths
/// originating from Windows game installations and native Unix scans.
fn normalized_full_path(path: &str, current_directory: &str) -> String {
    let path = path.replace('\\', "/");
    let base = current_directory.replace('\\', "/");

    let combined = if has_drive_prefix(&path) && path.as_bytes().get(2) != Some(&b'/') {
        // Windows drive-relative form (for example C:mods\a.ws).
        let drive = &path[..2];
        let tail = path[2..].trim_start_matches('/');
        if has_drive_prefix(&base) && base[..2].eq_ignore_ascii_case(drive) {
            format!("{}/{}", base.trim_end_matches('/'), tail)
        } else {
            format!("{drive}/{tail}")
        }
    } else if path.starts_with('/')
        && !path.starts_with("//")
        && has_drive_prefix(&base)
        && base.as_bytes().get(2) == Some(&b'/')
    {
        // Windows root-relative form uses the current drive.
        format!("{}{}", &base[..3], path.trim_start_matches('/'))
    } else if is_absolute_path(&path) {
        path
    } else if base.is_empty() {
        path
    } else {
        format!("{}/{}", base.trim_end_matches('/'), path)
    };

    normalize_absolute_lexically(&combined)
}

fn normalize_absolute_lexically(path: &str) -> String {
    let path = path.replace('\\', "/");
    let (prefix, remainder, protected_components) = if path.starts_with("//") {
        ("//", path.trim_start_matches('/'), 2usize)
    } else if has_drive_prefix(&path) && path.as_bytes().get(2) == Some(&b'/') {
        (&path[..3], &path[3..], 0usize)
    } else if path.starts_with('/') {
        ("/", path.trim_start_matches('/'), 0usize)
    } else {
        ("", path.as_str(), 0usize)
    };

    let mut components: Vec<&str> = Vec::new();
    for component in remainder.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.len() > protected_components {
                    components.pop();
                } else if prefix.is_empty() {
                    components.push("..");
                }
            }
            value => components.push(value),
        }
    }

    if prefix == "/" {
        if components.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", components.join("/"))
        }
    } else if prefix == "//" {
        if components.is_empty() {
            "//".to_owned()
        } else {
            format!("//{}", components.join("/"))
        }
    } else if prefix.ends_with(":/") {
        if components.is_empty() {
            prefix.to_owned()
        } else {
            format!("{}{}", prefix, components.join("/"))
        }
    } else if components.is_empty() {
        prefix.to_owned()
    } else {
        format!("{}{}", prefix, components.join("/"))
    }
}

fn path_file_name(path: &str) -> &str {
    if path == "/" || is_drive_root(path) || is_unc_share_root(path) {
        return "";
    }
    path.rsplit('/').next().unwrap_or(path)
}

fn path_parent(path: &str) -> Option<String> {
    if path == "/" || is_drive_root(path) || is_unc_share_root(path) {
        return None;
    }
    let separator = path.rfind('/')?;
    if separator == 0 {
        Some("/".to_owned())
    } else if separator == 2 && has_drive_prefix(path) {
        Some(path[..3].to_owned())
    } else {
        Some(path[..separator].to_owned())
    }
}

fn is_drive_root(path: &str) -> bool {
    path.len() == 3 && has_drive_prefix(path) && path.as_bytes().get(2) == Some(&b'/')
}

fn is_unc_share_root(path: &str) -> bool {
    if !path.starts_with("//") {
        return false;
    }
    path[2..].split('/').filter(|part| !part.is_empty()).count() == 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn select(values: &[&str], base: &str) -> LooseScriptInputs {
        select_loose_script_inputs_with_base(&paths(values), base)
    }

    #[test]
    fn selects_scripts_and_blobs_case_insensitively_and_preserves_order() {
        let result = select(
            &[
                "/mods/modA/a.WS",
                "/mods/modA/x.RSBLOB",
                "/mods/modA/readme.txt",
                "/mods/modB/b.ws",
            ],
            "/",
        );
        assert_eq!(
            result.scripts,
            paths(&["/mods/modA/a.WS", "/mods/modB/b.ws"])
        );
        assert_eq!(result.blobs, paths(&["/mods/modA/x.RSBLOB"]));
    }

    #[test]
    fn content_precompiled_blob_suppresses_scripts_in_same_content_tree() {
        let result = select(
            &[
                "/mods/modA/content/scripts/a.ws",
                "/mods/modA/content/scripts/nested/b.ws",
                "/mods/modA/content/other/c.ws",
                "/mods/modA/content/precompiled.rsblob",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
        assert_eq!(
            result.blobs,
            paths(&["/mods/modA/content/precompiled.rsblob"])
        );
    }

    #[test]
    fn content_blob_does_not_suppress_another_mod() {
        let result = select(
            &[
                "/mods/modA/content/precompiled.rsblob",
                "/mods/modA/content/scripts/a.ws",
                "/mods/modB/content/scripts/b.ws",
            ],
            "/",
        );
        assert_eq!(result.scripts, paths(&["/mods/modB/content/scripts/b.ws"]));
    }

    #[test]
    fn only_immediate_content_parent_is_a_precompiled_content_blob() {
        let result = select(
            &[
                "/mods/modA/content/scripts/a.ws",
                "/mods/modA/content/nested/precompiled.rsblob",
            ],
            "/",
        );
        assert_eq!(result.scripts, paths(&["/mods/modA/content/scripts/a.ws"]));
        assert_eq!(
            result.blobs,
            paths(&["/mods/modA/content/nested/precompiled.rsblob"])
        );
    }

    #[test]
    fn precompiled_filename_and_content_directory_are_case_insensitive() {
        let result = select(
            &[
                "/mods/modA/CONTENT/SCRIPTS/a.WS",
                "/mods/modA/content/PRECOMPILED.RSBLOB",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
        assert_eq!(result.blobs.len(), 1);
    }

    #[test]
    fn non_ascii_directory_case_is_folded_for_path_comparison() {
        let result = select(
            &[
                "/mods/ModÉ/content/scripts/a.ws",
                "/mods/modé/content/precompiled.rsblob",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn differing_mod_directory_case_still_matches_precompiled_content() {
        let result = select(
            &[
                "/mods/ModA/content/scripts/a.ws",
                "/mods/moda/content/precompiled.rsblob",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn arbitrary_blob_name_does_not_suppress_loose_scripts() {
        let result = select(
            &[
                "/mods/modA/content/scripts/a.ws",
                "/mods/modA/content/compiled.rsblob",
            ],
            "/",
        );
        assert_eq!(result.scripts, paths(&["/mods/modA/content/scripts/a.ws"]));
    }

    #[test]
    fn content_scripts_pair_uses_the_content_parent() {
        let result = select(
            &[
                "/mods/modA/content/scripts/deep/a.ws",
                "/mods/modA/content/precompiled.rsblob",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn nearest_content_directory_is_used_when_scripts_pair_is_absent() {
        let result = select(
            &[
                "/mods/modA/content/custom/a.ws",
                "/mods/modA/content/precompiled.rsblob",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn nearest_nested_content_directory_wins() {
        let result = select(
            &[
                "/mods/modA/content/inner/content/custom/a.ws",
                "/mods/modA/content/precompiled.rsblob",
            ],
            "/",
        );
        assert_eq!(
            result.scripts,
            paths(&["/mods/modA/content/inner/content/custom/a.ws"])
        );
    }

    #[test]
    fn nested_scripts_pair_wins_over_outer_content_directory() {
        let result = select(
            &[
                "/mods/modA/content/inner/content/scripts/a.ws",
                "/mods/modA/content/precompiled.rsblob",
            ],
            "/",
        );
        assert_eq!(
            result.scripts,
            paths(&["/mods/modA/content/inner/content/scripts/a.ws"])
        );
    }

    #[test]
    fn scripts_without_any_content_ancestor_remain_active() {
        let result = select(
            &[
                "/mods/modA/scripts/a.ws",
                "/mods/modA/content/precompiled.rsblob",
            ],
            "/",
        );
        assert_eq!(result.scripts, paths(&["/mods/modA/scripts/a.ws"]));
    }

    #[test]
    fn relative_paths_are_resolved_against_the_supplied_base() {
        let result = select(
            &[
                "modA/content/scripts/a.ws",
                "modA/content/precompiled.rsblob",
                "modB/content/scripts/b.ws",
            ],
            "/scan/root",
        );
        assert_eq!(result.scripts, paths(&["modB/content/scripts/b.ws"]));
    }

    #[test]
    fn dot_and_parent_segments_are_collapsed_for_comparison() {
        let result = select(
            &[
                "/scan/root/modA/content/scripts/../scripts/a.ws",
                "/scan/root/modA/content/./precompiled.rsblob",
            ],
            "/",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn windows_separators_and_drive_paths_are_supported() {
        let result = select(
            &[
                r"C:\Mods\modA\content\scripts\a.ws",
                r"C:\Mods\modA\content\precompiled.rsblob",
            ],
            r"C:\",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn windows_root_relative_paths_keep_the_current_drive() {
        let result = select(
            &[
                r"\Mods\modA\content\scripts\a.ws",
                r"\Mods\modA\content\precompiled.rsblob",
            ],
            r"C:\Games\Witcher3",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn unc_paths_preserve_share_roots_and_match_content_directories() {
        let result = select(
            &[
                r"\\server\share\modA\content\scripts\a.ws",
                r"\\server\share\modA\content\precompiled.rsblob",
            ],
            r"C:\Games",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn windows_drive_relative_paths_use_the_matching_base_drive() {
        let result = select(
            &[
                r"C:Mods\modA\content\scripts\a.ws",
                r"C:Mods\modA\content\precompiled.rsblob",
            ],
            r"C:\Games",
        );
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn empty_or_unrelated_inputs_do_not_require_path_resolution() {
        let empty = select(&[], "");
        assert_eq!(empty, LooseScriptInputs::default());
        let unrelated = select(&["readme.txt", "metadata.store"], "");
        assert_eq!(unrelated, LooseScriptInputs::default());
    }

    #[test]
    fn public_precompiled_predicate_matches_the_exact_parent_rule() {
        assert!(content_precompiled_directory("/x/CONTENT/Precompiled.RsBlob", "/").is_some());
        assert!(
            content_precompiled_directory("/x/content/nested/precompiled.rsblob", "/").is_none()
        );
        assert!(content_precompiled_directory("/x/content/other.rsblob", "/").is_none());
    }

    #[test]
    fn public_selector_accepts_absolute_paths() {
        let input = paths(&[
            "/mods/modA/content/scripts/a.ws",
            "/mods/modA/content/precompiled.rsblob",
        ]);
        let result = select_loose_script_inputs(&input).unwrap();
        assert!(result.scripts.is_empty());
    }

    #[test]
    fn public_precompiled_predicate_accepts_absolute_paths() {
        assert!(is_content_precompiled_blob("/mods/modA/content/precompiled.rsblob").unwrap());
        assert!(
            !is_content_precompiled_blob("/mods/modA/content/nested/precompiled.rsblob").unwrap()
        );
    }

    #[test]
    fn full_path_normalization_clamps_parent_segments_at_root() {
        assert_eq!(
            normalized_full_path("../a/../b.ws", "/root/mod"),
            "/root/b.ws"
        );
    }

    #[test]
    fn original_path_strings_are_not_rewritten_in_the_result() {
        let input = r"/mods/modA/CONTENT/SCRIPTS/../SCRIPTS/a.WS";
        let result = select(&[input], "/");
        assert_eq!(result.scripts, paths(&[input]));
    }
}
