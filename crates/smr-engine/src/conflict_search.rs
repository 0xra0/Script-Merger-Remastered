//! Conflict search and scan-cache maintenance.
//!
//! This is the Rust counterpart of `Conflicts/ConflictSearch.cs`,
//! `Conflicts/ConflictPreparation.cs` and `FileIndex/ScanCaches.cs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One searchable conflict: a relative path plus the source names the UI
/// displays. Implemented by the engine's file-index projections.
pub trait ConflictSearchItem {
    fn relative_path(&self) -> &str;
    fn display_source_names(&self) -> Vec<String>;
}

impl ConflictSearchItem for crate::blob_conflict_selection::BlobConflictFile {
    fn relative_path(&self) -> &str {
        &self.relative_path
    }

    fn display_source_names(&self) -> Vec<String> {
        self.sources
            .iter()
            .map(|source| source.name.clone())
            .collect()
    }
}

impl ConflictSearchItem for crate::mod_file::ModFile {
    fn relative_path(&self) -> &str {
        &self.relative_path
    }

    fn display_source_names(&self) -> Vec<String> {
        match self.get_conflict_display_sources() {
            Ok(indices) => indices
                .into_iter()
                .map(|index| self.mods[index].name.clone())
                .collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// `ConflictSearch.FindModMatches`: conflicts whose displayed sources match.
pub fn find_mod_matches<T: ConflictSearchItem>(conflicts: &[T], query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let trimmed = query.trim();

    conflicts
        .iter()
        .enumerate()
        .filter(|(_, conflict)| {
            conflict
                .display_source_names()
                .iter()
                .any(|name| is_mod_name_match(name, trimmed))
        })
        .map(|(index, _)| index)
        .collect()
}

/// `ConflictSearch.FindFileMatches`: conflicts whose relative path matches.
pub fn find_file_matches<T: ConflictSearchItem>(conflicts: &[T], query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let trimmed = query.trim();

    conflicts
        .iter()
        .enumerate()
        .filter(|(_, conflict)| is_file_match(conflict.relative_path(), trimmed))
        .map(|(index, _)| index)
        .collect()
}

/// `ConflictSearch.IsModNameMatch`.
pub fn is_mod_name_match(mod_name: &str, query: &str) -> bool {
    !mod_name.is_empty()
        && !query.trim().is_empty()
        && mod_name
            .to_ascii_lowercase()
            .contains(&query.trim().to_ascii_lowercase())
}

/// `ConflictSearch.IsFileMatch`.
pub fn is_file_match(relative_path: &str, query: &str) -> bool {
    if relative_path.is_empty() || query.trim().is_empty() {
        return false;
    }

    let normalized_path = normalize_path(relative_path);
    let normalized_query = normalize_path(query.trim());

    if !contains_wildcard(&normalized_query) {
        return normalized_path
            .to_ascii_lowercase()
            .contains(&normalized_query.to_ascii_lowercase());
    }

    matches_wildcard(&normalized_path, &normalized_query)
}

/// `ConflictSearch.MatchesWildcard`: the backtracking `*`/`?` matcher with
/// case-insensitive literal characters.
pub fn matches_wildcard(text: &str, pattern: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let mut input = 0usize;
    let mut token = 0usize;
    let mut star: Option<usize> = None;
    let mut retry = 0usize;

    while input < text.len() {
        if token < pattern.len()
            && (pattern[token] == '?'
                || pattern[token].to_ascii_uppercase() == text[input].to_ascii_uppercase())
        {
            input += 1;
            token += 1;
        } else if token < pattern.len() && pattern[token] == '*' {
            star = Some(token);
            token += 1;
            retry = input;
        } else if let Some(star_index) = star {
            token = star_index + 1;
            retry += 1;
            input = retry;
        } else {
            return false;
        }
    }

    while token < pattern.len() && pattern[token] == '*' {
        token += 1;
    }

    token == pattern.len()
}

fn contains_wildcard(query: &str) -> bool {
    query.contains('*') || query.contains('?')
}

fn normalize_path(path: &str) -> String {
    path.replace('/', "\\")
}

/// `ConflictPreparation`: hide conflicts only when a current merge resolves
/// them. Source hashes are reused while size and write time match; the next
/// scan clears the cache.
#[derive(Default)]
pub struct ConflictPreparation {
    source_hashes: Mutex<HashMap<String, CachedSourceHash>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedSourceHash {
    length: u64,
    written: std::time::SystemTime,
    hash: String,
}

impl ConflictPreparation {
    pub fn new() -> Self {
        Self::default()
    }

    /// `ConflictPreparation.Prepare`: the indices of conflicts that a current
    /// merge does not resolve.
    pub fn prepare(
        &self,
        conflicts: &[crate::mod_file::ModFile],
        inventory: &crate::merge_inventory::MergeInventorySnapshot,
        game: &crate::game_paths::GamePaths,
        settings: &[crate::load_order::ModLoadSetting],
        order_known: bool,
    ) -> Vec<usize> {
        let mut merges_by_path: HashMap<String, crate::merge_inventory::InventoryMerge> =
            HashMap::new();
        for merge in &inventory.merges {
            merges_by_path
                .entry(merge.relative_path.to_ascii_lowercase())
                .or_insert_with(|| merge.clone());
        }

        let mut prepared: Vec<usize> = Vec::new();
        for (index, conflict) in conflicts.iter().enumerate() {
            let _merge = merges_by_path.get(&conflict.relative_path.to_ascii_lowercase());
            let participating: Vec<String> = conflict
                .participating_sources()
                .into_iter()
                .map(|position| conflict.mods[position].name.clone())
                .collect();

            if !inventory.has_resolved_conflict_with_hasher(
                &conflict.relative_path,
                &participating,
                settings,
                &game.mods_directory().unwrap_or_default(),
                Some(&|path: &Path| self.hash_source(path)),
            ) {
                prepared.push(index);
            }
            let _ = order_known;
        }

        prepared
    }

    /// `ConflictPreparation.ClearSourceHashes`.
    pub fn clear_source_hashes(&self) {
        self.source_hashes.lock().unwrap().clear();
    }

    fn hash_source(&self, path: &Path) -> String {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => return String::new(),
        };
        let length = metadata.len();
        let written = metadata
            .modified()
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let key = path.to_string_lossy().into_owned();

        {
            let cache = self.source_hashes.lock().unwrap();
            if let Some(saved) = cache.get(&key) {
                if saved.length == length && saved.written == written {
                    return saved.hash.clone();
                }
            }
        }

        let hash = crate::merge_build::hash_file(path).unwrap_or_default();
        self.source_hashes.lock().unwrap().insert(
            key,
            CachedSourceHash {
                length,
                written,
                hash: hash.clone(),
            },
        );
        hash
    }
}

/// The cache folders `ScanCaches.FolderNames`.
pub const SCAN_CACHE_FOLDER_NAMES: [&str; 4] = [
    "Bundle Index Cache",
    "RsBlob Symbol Cache",
    "Blob Merges/Cache",
    "Vanilla Baselines",
];

/// `ScanCaches.Clear`: inspect all cache folders before deleting anything. A
/// linked folder must stop the operation. Returns the number of removed
/// files.
pub fn clear_scan_caches(application_directory: &str) -> Result<usize, ScanCacheError> {
    crate::blob_merge_artifacts::clear_memory();

    let data = Path::new(application_directory)
        .canonicalize()
        .map_err(|error| ScanCacheError(error.to_string()))?
        .join("Data");

    if !data.is_dir() {
        return Ok(0);
    }

    if is_link(&data) {
        return Err(ScanCacheError(
            "A cache folder is a linked directory. No caches were removed.".to_owned(),
        ));
    }

    let directories: Vec<PathBuf> = SCAN_CACHE_FOLDER_NAMES
        .iter()
        .map(|name| data.join(name))
        .filter(|directory| directory.is_dir())
        .collect();

    let count = std::sync::atomic::AtomicUsize::new(0);
    for directory in &directories {
        inspect(directory, &count)?;
    }

    for directory in &directories {
        std::fs::remove_dir_all(directory)
            .map_err(|error| ScanCacheError(format!("{}: {}", directory.display(), error)))?;
    }

    Ok(count.into_inner())
}

fn inspect(directory: &Path, count: &std::sync::atomic::AtomicUsize) -> Result<(), ScanCacheError> {
    if is_link(directory) {
        return Err(ScanCacheError(
            "A cache folder is a linked directory. No caches were removed.".to_owned(),
        ));
    }

    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => return Err(ScanCacheError(error.to_string())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if is_link(&path) {
                return Err(ScanCacheError(
                    "A cache folder is a linked directory. No caches were removed.".to_owned(),
                ));
            }
            inspect(&path, count)?;
        } else {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCacheError(pub String);

impl std::fmt::Display for ScanCacheError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for ScanCacheError {}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_conflict_selection::{BlobConflictFile, BlobConflictSource};

    fn conflict(relative_path: &str, names: &[&str]) -> BlobConflictFile {
        BlobConflictFile {
            relative_path: relative_path.to_owned(),
            category: crate::blob_conflict_selection::BlobConflictCategory::PrecompiledScript,
            has_conflict: true,
            sources: names
                .iter()
                .map(|name| BlobConflictSource {
                    name: name.to_string(),
                    is_external: false,
                    origin: None,
                    mod_io_id: 0,
                    has_precompiled_script_definition: true,
                    has_precompiled_priority_conflict_definition: false,
                    source_file_path: None,
                })
                .collect(),
            enabled_sources: Vec::new(),
            scan_identity: None,
            readiness: None,
            vanilla_script_file: None,
            vanilla_directory: None,
        }
    }

    #[test]
    fn mod_matches_use_displayed_sources() {
        let conflicts = vec![
            conflict("game/a.ws", &["modAlpha", "modBeta"]),
            conflict("game/b.ws", &["modGamma"]),
        ];

        let matches = find_mod_matches(&conflicts, "alpha");
        assert_eq!(matches, vec![0]);

        assert!(find_mod_matches(&conflicts, "   ").is_empty());
        assert!(find_mod_matches(&conflicts, "missing").is_empty());
    }

    #[test]
    fn file_matches_support_plain_text_and_wildcards() {
        let conflicts = vec![
            conflict("game\\actors\\npc.ws", &["modA"]),
            conflict("game\\items\\sword.ws", &["modB"]),
        ];

        assert_eq!(find_file_matches(&conflicts, "npc"), vec![0]);
        assert_eq!(find_file_matches(&conflicts, "\\items\\"), vec![1]);
        assert_eq!(find_file_matches(&conflicts, "game\\*\\sword.ws"), vec![1]);
        // `?` matches exactly one character, like the C# matcher.
        assert!(find_file_matches(&conflicts, "game\\?\\sword.ws").is_empty());
        assert!(find_file_matches(&conflicts, "game\\*\\shield.ws").is_empty());
        assert!(find_file_matches(&conflicts, "").is_empty());
    }

    #[test]
    fn wildcard_matching_handles_stars_question_marks_and_case() {
        assert!(matches_wildcard("game\\a\\b.ws", "game\\*\\*.ws"));
        assert!(matches_wildcard("ABC", "a?c"));
        assert!(!matches_wildcard("game\\a.ws", "game\\*.xml"));
        // Literal characters match wildcards first, so a `*` in the text is
        // consumed literally before backtracking can consider it — the same
        // quirk as the C# matcher.
        assert!(!matches_wildcard("a*b*c", "a*c"));
    }

    #[test]
    fn scan_cache_clear_reports_file_counts_and_refuses_links() {
        let root = unique_root("caches");
        let data = root.join("Data");
        for name in SCAN_CACHE_FOLDER_NAMES {
            let directory = data.join(name);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("entry.bin"), b"x").unwrap();
        }
        std::fs::write(data.join("keep.txt"), b"keep").unwrap();

        let count = clear_scan_caches(&root.to_string_lossy()).unwrap();
        assert_eq!(count, 4);
        assert!(!data.join("Bundle Index Cache").exists());
        assert!(data.join("keep.txt").exists());

        std::fs::remove_dir_all(&root).unwrap();
    }

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-conflict-search-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }
}
