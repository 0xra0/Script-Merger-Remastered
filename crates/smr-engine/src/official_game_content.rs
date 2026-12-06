//! Official game content detection.
//!
//! This is the Rust counterpart of `GameContent/OfficialGameContent.cs`,
//! including the `NaturalPathComparer` used to order numbered content folders
//! such as `content2` before `content10`.

use std::cmp::Ordering;
use std::path::Path;

/// `DlcDirectoryPattern`: `^(?:DLC\d*|ep\d|bob)$` ignoring case.
pub fn is_official_dlc_directory_name(directory_name: &str) -> bool {
    if directory_name.trim().is_empty() {
        return false;
    }

    let lower = directory_name.to_ascii_lowercase();

    if lower == "bob" {
        return true;
    }

    if let Some(rest) = lower.strip_prefix("dlc") {
        return rest.bytes().all(|byte| byte.is_ascii_digit());
    }

    if let Some(rest) = lower.strip_prefix("ep") {
        return rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit();
    }

    false
}

/// `ContentDirectoryPattern`: `^(?:content|patch)\d+$` ignoring case.
pub fn is_official_content_directory_name(directory_name: &str) -> bool {
    if directory_name.trim().is_empty() {
        return false;
    }

    let lower = directory_name.to_ascii_lowercase();
    let digits = lower
        .strip_prefix("content")
        .or_else(|| lower.strip_prefix("patch"));

    digits.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

fn collect_official_child_directories(parent: &Path, official: fn(&str) -> bool) -> Vec<String> {
    let mut directories = Vec::new();

    let Ok(entries) = std::fs::read_dir(parent) else {
        return directories;
    };

    for entry in entries.flatten() {
        let path = entry.path();

        if !path.is_dir() {
            continue;
        }

        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };

        if official(name) {
            directories.push(path.to_string_lossy().into_owned());
        }
    }

    directories
}

/// `DiscoverBundleGroups`: bundle directories of the official game content.
///
/// Content folders come before patch folders and each group lists its bundle
/// files in case-insensitive path order. Groups without bundles are dropped.
pub fn discover_bundle_groups(game_directory: &str) -> Vec<Vec<String>> {
    let mut directories: Vec<String> = Vec::new();
    let content = Path::new(game_directory).join("content");

    if content.is_dir() {
        for directory in collect_official_child_directories(&content, is_official_content_directory_name)
        {
            let bundles = Path::new(&directory).join("bundles");

            if bundles.is_dir() {
                directories.push(bundles.to_string_lossy().into_owned());
            }
        }
    }

    let dlc = Path::new(game_directory).join("DLC");

    if dlc.is_dir() {
        for directory in collect_official_child_directories(&dlc, is_official_dlc_directory_name) {
            let bundles = Path::new(&directory).join("content").join("bundles");

            if bundles.is_dir() {
                directories.push(bundles.to_string_lossy().into_owned());
            }
        }
    }

    // `Distinct(OrdinalIgnoreCase)` keeps the first occurrence of each path.
    let mut seen: Vec<String> = Vec::new();
    let mut distinct: Vec<String> = Vec::new();

    for directory in directories {
        let key = directory.to_ascii_lowercase();

        if seen.contains(&key) {
            continue;
        }

        seen.push(key);
        distinct.push(directory);
    }

    let game_root = game_directory.to_owned();
    distinct.sort_by(|left, right| {
        let left_is_patch = left.to_ascii_lowercase().contains("patch");
        let right_is_patch = right.to_ascii_lowercase().contains("patch");

        left_is_patch
            .cmp(&right_is_patch)
            .then_with(|| {
                compare_natural_paths(
                    &relative_path_text(&game_root, left),
                    &relative_path_text(&game_root, right),
                )
            })
    });

    let mut groups = Vec::new();

    for directory in distinct {
        let mut paths: Vec<String> = Vec::new();

        if let Ok(entries) = std::fs::read_dir(&directory) {
            for entry in entries.flatten() {
                let path = entry.path();

                if path.is_file()
                    && path
                        .extension()
                        .is_some_and(|value| value.eq_ignore_ascii_case("bundle"))
                {
                    paths.push(full_path_text(&path));
                }
            }
        }

        paths.sort_by(|left, right| compare_ordinal_ignore_case(left, right));

        if !paths.is_empty() {
            groups.push(paths);
        }
    }

    groups
}

/// `FindDlcLooseFile`: searches official DLC folders for a loose file.
///
/// The folders are tried in descending natural order so the highest numbered
/// DLC wins, matching the C# implementation.
pub fn find_dlc_loose_file(game_directory: &str, relative_path: &str) -> Option<String> {
    let dlc = Path::new(game_directory).join("DLC");

    if !dlc.is_dir() {
        return None;
    }

    let mut roots = collect_official_child_directories(&dlc, is_official_dlc_directory_name);
    roots.sort_by(|left, right| compare_natural_paths(right, left));

    roots
        .into_iter()
        .map(|root| Path::new(&root).join(relative_path))
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

fn relative_path_text(root: &str, path: &str) -> String {
    Path::new(path)
        .strip_prefix(root)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

fn full_path_text(path: &Path) -> String {
    std::fs::canonicalize(path)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn compare_ordinal_ignore_case(left: &str, right: &str) -> Ordering {
    let mut left = left.chars().flat_map(char::to_uppercase).peekable();
    let mut right = right.chars().flat_map(char::to_uppercase).peekable();

    loop {
        match (left.next(), right.next()) {
            (Some(left), Some(right)) => {
                if left != right {
                    return left.cmp(&right);
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

/// Compare paths the way `NaturalPathComparer` does.
///
/// Digit runs compare by numeric value without overflow, separators normalize
/// to backslashes, and the whole comparison is case-insensitive with an
/// ordinal tie-break.
pub fn compare_natural_paths(left: &str, right: &str) -> Ordering {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut left_index = 0usize;
    let mut right_index = 0usize;

    while left_index < left.len() && right_index < right.len() {
        let left_character = normalize_separator(left[left_index]);
        let right_character = normalize_separator(right[right_index]);

        if left_character.is_ascii_digit() && right_character.is_ascii_digit() {
            let (left_next, right_next, numeric) =
                compare_number_runs(&left, left_index, &right, right_index);
            left_index = left_next;
            right_index = right_next;

            if numeric != Ordering::Equal {
                return numeric;
            }

            continue;
        }

        let character_comparison = left_character
            .to_ascii_uppercase()
            .cmp(&right_character.to_ascii_uppercase());

        if character_comparison != Ordering::Equal {
            return character_comparison;
        }

        left_index += 1;
        right_index += 1;
    }

    let length_comparison = (left.len() - left_index).cmp(&(right.len() - right_index));

    if length_comparison != Ordering::Equal {
        return length_comparison;
    }

    let left_text: String = left.into_iter().collect();
    let right_text: String = right.into_iter().collect();
    let case_insensitive = compare_ordinal_ignore_case(&left_text, &right_text);

    if case_insensitive != Ordering::Equal {
        return case_insensitive;
    }

    left_text.cmp(&right_text)
}

fn compare_number_runs(
    left: &[char],
    mut left_index: usize,
    right: &[char],
    mut right_index: usize,
) -> (usize, usize, Ordering) {
    let left_run_start = left_index;
    let right_run_start = right_index;

    while left_index < left.len() && left[left_index] == '0' {
        left_index += 1;
    }

    while right_index < right.len() && right[right_index] == '0' {
        right_index += 1;
    }

    let left_significant_start = left_index;
    let right_significant_start = right_index;

    while left_index < left.len() && left[left_index].is_ascii_digit() {
        left_index += 1;
    }

    while right_index < right.len() && right[right_index].is_ascii_digit() {
        right_index += 1;
    }

    let left_significant_length = left_index - left_significant_start;
    let right_significant_length = right_index - right_significant_start;
    let significant_length_comparison = left_significant_length.cmp(&right_significant_length);

    if significant_length_comparison != Ordering::Equal {
        return (left_index, right_index, significant_length_comparison);
    }

    for offset in 0..left_significant_length {
        let digit_comparison = left[left_significant_start + offset]
            .cmp(&right[right_significant_start + offset]);

        if digit_comparison != Ordering::Equal {
            return (left_index, right_index, digit_comparison);
        }
    }

    // Equal numeric values sort the shorter spelling first (2 before 02).
    let spelling_comparison = (left_index - left_run_start).cmp(&(right_index - right_run_start));

    (left_index, right_index, spelling_comparison)
}

fn normalize_separator(value: char) -> char {
    if value == '/' {
        '\\'
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_dlc_names_match_the_original_pattern() {
        assert!(is_official_dlc_directory_name("DLC"));
        assert!(is_official_dlc_directory_name("dlc1"));
        assert!(is_official_dlc_directory_name("DLC12"));
        assert!(is_official_dlc_directory_name("EP1"));
        assert!(is_official_dlc_directory_name("ep4"));
        assert!(is_official_dlc_directory_name("bob"));
        assert!(is_official_dlc_directory_name("dlc"));
        assert!(!is_official_dlc_directory_name("bobof"));
        assert!(!is_official_dlc_directory_name("ep12"));
        assert!(!is_official_dlc_directory_name("mod0000"));
        assert!(!is_official_dlc_directory_name(""));
        assert!(!is_official_dlc_directory_name(" "));
    }

    #[test]
    fn official_content_names_match_the_original_pattern() {
        assert!(is_official_content_directory_name("content0"));
        assert!(is_official_content_directory_name("PATCH12"));
        assert!(!is_official_content_directory_name("content"));
        assert!(!is_official_content_directory_name("content"));
        assert!(!is_official_content_directory_name("contenta"));
        assert!(!is_official_content_directory_name("ep1"));
        assert!(!is_official_content_directory_name(""));
    }

    #[test]
    fn natural_paths_compare_numbers_numerically() {
        assert_eq!(
            compare_natural_paths(r"C:\content2", r"C:\content10"),
            Ordering::Less
        );
        assert_eq!(
            compare_natural_paths(r"C:\content10", r"C:\content2"),
            Ordering::Greater
        );
        // Equal numeric values sort the shorter spelling first (2 before 02).
        assert_eq!(compare_natural_paths("a2", "a02"), Ordering::Less);
        assert_eq!(compare_natural_paths("a02", "a2"), Ordering::Greater);
        // Separators normalize during the walk, but the ordinal tie-break
        // compares the raw strings, so '/' sorts before '\\'.
        assert_eq!(compare_natural_paths("a/1", r"a\1"), Ordering::Less);
        // Equal apart from case: the ordinal tie-break puts uppercase first.
        assert_eq!(compare_natural_paths("ABC", "abc"), Ordering::Less);
        assert_eq!(compare_natural_paths("abc", "abd"), Ordering::Less);
        assert_eq!(compare_natural_paths("a", "ab"), Ordering::Less);
    }

    #[test]
    fn bundle_groups_list_official_content_before_patch_folders() {
        let base = std::env::temp_dir().join(format!("smr-official-{}", std::process::id()));
        let game = base.join("game");
        let _ = std::fs::remove_dir_all(&base);

        for folder in [
            "content/content0/bundles",
            "content/patch1/bundles",
            "content/modcustom/bundles",
            "DLC/ep1/content/bundles",
            "DLC/dlc2/content/bundles",
        ] {
            std::fs::create_dir_all(game.join(folder)).unwrap();
        }

        std::fs::write(game.join("content/content0/bundles/a.bundle"), b"x").unwrap();
        std::fs::write(game.join("content/patch1/bundles/p.bundle"), b"x").unwrap();
        std::fs::write(game.join("DLC/ep1/content/bundles/e.bundle"), b"x").unwrap();

        let groups = discover_bundle_groups(game.to_str().unwrap());
        let first_of: Vec<String> = groups
            .iter()
            .map(|group| {
                    group[0]
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap()
                        .to_owned()
                })
            .collect();

        assert_eq!(first_of, vec!["a.bundle", "e.bundle", "p.bundle"]);
        assert_eq!(groups.len(), 3);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn dlc_loose_files_search_highest_numbered_dlc_first() {
        let base = std::env::temp_dir().join(format!("smr-dlc-look-{}", std::process::id()));
        let game = base.join("game");
        let _ = std::fs::remove_dir_all(&base);

        for folder in ["DLC/ep1", "DLC/ep2", "DLC/dlc9", "DLC/custom"] {
            std::fs::create_dir_all(game.join(folder)).unwrap();
        }

        std::fs::write(game.join("DLC/ep1/ws.ws"), b"one").unwrap();
        std::fs::write(game.join("DLC/ep2/ws.ws"), b"two").unwrap();

        let found = find_dlc_loose_file(game.to_str().unwrap(), "ws.ws").unwrap();
        assert!(found.replace('\\', "/").ends_with("DLC/ep2/ws.ws"));
        assert_eq!(
            find_dlc_loose_file(game.to_str().unwrap(), r"missing\file.ws"),
            None
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
