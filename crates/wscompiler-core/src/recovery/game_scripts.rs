//! Locate the selected game's vanilla script tree, ported from `Recovery/GameScripts.cs`.

use super::enum_resolver::{EnumMap, EnumResolver};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static VANILLA_CACHE: OnceLock<Mutex<std::collections::HashMap<String, EnumMap>>> = OnceLock::new();

/// Find `content/content0/scripts` beside the blob, searching up at most six
/// directory levels, then consult the optional game installation fallback.
pub fn find_game_scripts_folder(
    near_path: impl AsRef<Path>,
    game_folder: Option<&Path>,
) -> Option<PathBuf> {
    let near_path = near_path.as_ref();
    let absolute = if near_path.is_absolute() {
        near_path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(near_path)
    };
    let mut directory = absolute.parent().map(|parent| parent.to_path_buf());
    for _ in 0..6 {
        let Some(current) = directory.as_ref() else {
            break;
        };
        let candidate = current.join("content").join("content0").join("scripts");
        if candidate.is_dir() {
            return Some(candidate);
        }
        directory = current.parent().map(|parent| parent.to_path_buf());
    }
    if let Some(game_folder) = game_folder.filter(|path| !path.to_string_lossy().trim().is_empty())
    {
        let fallback = game_folder.join("content").join("content0").join("scripts");
        if fallback.is_dir() {
            return Some(fallback);
        }
    }
    None
}

/// Load vanilla enum declarations recursively. A failed enumeration/read is
/// treated as an unavailable game context, matching the C# IOException path.
pub fn load_vanilla_enums(
    directory: impl AsRef<Path>,
) -> Result<EnumMap, super::enum_resolver::RecoveryEnumError> {
    let directory = directory.as_ref();
    let cache_key = directory.to_string_lossy().to_lowercase();
    let cache = VANILLA_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(value) = guard.get(&cache_key) {
            return Ok(value.clone());
        }
    }

    let result = match collect_sources(directory) {
        Ok(sources) => EnumResolver::read_enums_from_sources(sources.iter().map(String::as_str))?,
        Err(_) => EnumMap::new(),
    };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(cache_key, result.clone());
    }
    Ok(result)
}

fn collect_sources(root: &Path) -> Result<Vec<String>, std::io::Error> {
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case("ws"))
            {
                files.push(path);
            }
        }
    }
    // Stable ordering makes enum extension numbering independent of filesystem
    // enumeration order. The C# API does not promise an order for EnumerateFiles.
    files.sort_by(|left, right| {
        left.to_string_lossy()
            .to_lowercase()
            .cmp(&right.to_string_lossy().to_lowercase())
    });
    files
        .into_iter()
        .map(|path| fs::read_to_string(path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_scripts_folder_within_six_parent_levels() {
        let root = std::env::temp_dir().join(format!("smr-game-scripts-{}", std::process::id()));
        let scripts = root.join("content/content0/scripts");
        let near = root.join("mods/example/scripts/test.rsblob");
        fs::create_dir_all(near.parent().unwrap()).unwrap();
        fs::create_dir_all(&scripts).unwrap();
        assert_eq!(find_game_scripts_folder(&near, None), Some(scripts));
        let _ = fs::remove_dir_all(root);
    }
}
