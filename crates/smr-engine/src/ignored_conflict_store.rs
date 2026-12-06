//! Ignored-conflict persistence with temporary fingerprints and permanent
//! rules.
//!
//! This is the Rust counterpart of `Conflicts/IgnoredConflictStore.cs`.
//! Temporary ignores expire when their source files change; permanent rules
//! match paths across future scans. Each game's rules live in their own file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::file_hash::FileHash;
use crate::game_paths::GamePaths;
use crate::mod_file::ModFile;

/// `IgnoredConflictStore.Snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IgnoredSnapshot {
    pub key: String,
    pub relative_path: String,
    pub mods: String,
    pub fingerprint: String,
    #[serde(default)]
    pub is_bundled: bool,
}

/// `IgnoredConflictStore.Document`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IgnoredDocument {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub conflicts: Vec<IgnoredSnapshot>,
    #[serde(default)]
    pub permanent_rules: Vec<String>,
}

fn default_version() -> u32 {
    1
}

impl Default for IgnoredDocument {
    fn default() -> Self {
        Self {
            version: 1,
            conflicts: Vec::new(),
            permanent_rules: Vec::new(),
        }
    }
}

/// Errors and load failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoredConflictError {
    /// C# `ArgumentException` for invalid rules.
    InvalidRule(String),
    /// C# `IOException`.
    Io(String),
    /// C# `InvalidDataException` for unsupported documents.
    InvalidData(String),
}

impl std::fmt::Display for IgnoredConflictError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRule(message) | Self::Io(message) | Self::InvalidData(message) => {
                write!(formatter, "{message}")
            }
        }
    }
}

impl std::error::Error for IgnoredConflictError {}

/// `IgnoredConflictStore`.
#[derive(Debug, Default)]
pub struct IgnoredConflictStore {
    path: PathBuf,
    document: IgnoredDocument,
    pub load_error: Option<String>,
}

impl IgnoredConflictStore {
    /// Load the store. If saved rules cannot be read, leave the file alone; a
    /// later save must not erase them.
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut store = Self {
            path: absolute_path(&path),
            ..Self::default()
        };

        if !path.is_file() {
            return store;
        }

        let read = (|| -> Result<IgnoredDocument, String> {
            let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
            let document: IgnoredDocument =
                serde_json::from_str(&text).map_err(|error| error.to_string())?;

            let valid = document.version == 1
                && document.conflicts.iter().all(|snapshot| {
                    !snapshot.key.is_empty()
                        && !snapshot.relative_path.trim().is_empty()
                        && !snapshot.fingerprint.is_empty()
                })
                && document
                    .permanent_rules
                    .iter()
                    .all(|rule| !rule.trim().is_empty());

            if !valid {
                return Err("The ignore file has an unsupported or incomplete format.".to_owned());
            }

            Ok(document)
        })();

        match read {
            Ok(document) => store.document = document,
            Err(message) => {
                store.load_error = Some(format!(
                    "Could not read ignored conflicts from {}: {message}",
                    store.path.to_string_lossy()
                ));
            }
        }

        store
    }

    /// `GetStorePath`: one file per game, keyed by the normalized Mods path.
    pub fn store_path(mods_directory: &str) -> PathBuf {
        let scope = crate::blob_merge_transaction::full_path_text_public(mods_directory)
            .to_ascii_uppercase();
        let digest = Sha256::digest(scope.as_bytes());
        let id = hex_upper(&digest);

        std::env::current_exe()
            .ok()
            .and_then(|executable| executable.parent().map(|parent| parent.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Data")
            .join("IgnoredConflicts")
            .join(format!("{id}.json"))
    }

    /// `KeyFor`.
    pub fn key_for(conflict: &ModFile) -> String {
        format!(
            "{}{}",
            if conflict.is_bundle_content() {
                "bundle:"
            } else {
                "loose:"
            },
            conflict
                .relative_path
                .replace('/', "\\")
                .to_ascii_uppercase()
        )
    }

    pub fn conflicts(&self) -> &[IgnoredSnapshot] {
        &self.document.conflicts
    }

    pub fn permanent_rules(&self) -> &[String] {
        &self.document.permanent_rules
    }

    /// `IsPermanent`.
    pub fn is_permanent(&self, conflict: &ModFile) -> bool {
        self.document
            .permanent_rules
            .iter()
            .any(|rule| matches_rule(&conflict.relative_path, rule).is_ok())
    }

    /// `IgnoreUntilChanged`: hash each file once for the batch; a repeated
    /// conflict replaces its earlier saved ignore.
    pub fn ignore_until_changed(
        &mut self,
        conflicts: &[&ModFile],
        game: &GamePaths,
    ) -> Result<(), IgnoredConflictError> {
        let mut hashes: HashMap<String, String> = HashMap::new();
        let mut snapshots: Vec<IgnoredSnapshot> = Vec::new();

        for conflict in conflicts {
            snapshots.push(IgnoredSnapshot {
                key: Self::key_for(conflict),
                relative_path: conflict.relative_path.clone(),
                mods: conflict
                    .mods
                    .iter()
                    .map(|source| source.name.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
                fingerprint: fingerprint(conflict, game, &mut hashes)?,
                is_bundled: conflict.is_bundle_content(),
            });
        }

        let mut next = self.document.clone();
        for snapshot in &snapshots {
            next.conflicts
                .retain(|old| !old.key.eq_ignore_ascii_case(&snapshot.key));
            next.conflicts.push(snapshot.clone());
        }

        self.commit(next)
    }

    /// `Evaluate`: unreadable or changed sources make temporary ignores
    /// expire; during a partial refresh, ignores outside the refresh stay.
    pub fn evaluate(
        &mut self,
        conflicts: &[&ModFile],
        check_scripts: bool,
        check_xml: bool,
        check_bundles: bool,
        game: &GamePaths,
    ) -> Result<HashSet<String>, IgnoredConflictError> {
        let mut files: HashMap<String, &ModFile> = HashMap::new();
        for conflict in conflicts {
            files.insert(Self::key_for(conflict), conflict);
        }

        let mut result: HashSet<String> = files
            .values()
            .filter(|conflict| self.is_permanent(conflict))
            .map(|conflict| Self::key_for(conflict))
            .collect();

        let mut hashes: HashMap<String, String> = HashMap::new();
        let mut next = self.document.clone();

        for snapshot in &self.document.conflicts {
            let in_refresh = files.contains_key(&snapshot.key);
            let category_checks = if snapshot.is_bundled {
                check_bundles
            } else if is_script(&snapshot.relative_path)
                || is_rs_blob(&snapshot.relative_path)
                || is_precompiled_script_symbol(&snapshot.relative_path)
            {
                check_scripts
            } else {
                check_xml
            };

            if !in_refresh && !category_checks {
                continue;
            }

            let mut unchanged = false;
            if let Some(conflict) = files.get(&snapshot.key) {
                unchanged = (|| {
                    fingerprint(conflict, game, &mut hashes)
                        .map(|value| value == snapshot.fingerprint)
                        .unwrap_or(false)
                })();
            }

            if unchanged {
                result.insert(snapshot.key.clone());
            } else {
                next.conflicts.retain(|saved| saved != snapshot);
            }
        }

        if next.conflicts.len() != self.document.conflicts.len() {
            self.commit(next)?;
        }

        Ok(result)
    }

    /// `Restore`.
    pub fn restore(&mut self, keys: &[String]) -> Result<(), IgnoredConflictError> {
        let selected: HashSet<String> = keys.iter().map(|key| key.to_ascii_lowercase()).collect();
        let mut next = self.document.clone();
        next.conflicts
            .retain(|snapshot| !selected.contains(&snapshot.key.to_ascii_lowercase()));
        self.commit(next)
    }

    /// `AddPermanentRules`.
    pub fn add_permanent_rules(&mut self, rules: &[String]) -> Result<(), IgnoredConflictError> {
        let mut next = self.document.clone();
        for rule in rules {
            let normalized = normalize_rule(rule)?;
            if !next
                .permanent_rules
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&normalized))
            {
                next.permanent_rules.push(normalized);
            }
        }
        self.commit(next)
    }

    /// `RemovePermanentRules`.
    pub fn remove_permanent_rules(&mut self, rules: &[String]) -> Result<(), IgnoredConflictError> {
        let selected: HashSet<String> =
            rules.iter().map(|rule| rule.to_ascii_lowercase()).collect();
        let mut next = self.document.clone();
        next.permanent_rules
            .retain(|rule| !selected.contains(&rule.to_ascii_lowercase()));
        self.commit(next)
    }

    /// `Commit`: update the in-memory rules only after the file is saved, so
    /// both copies agree.
    fn commit(&mut self, next: IgnoredDocument) -> Result<(), IgnoredConflictError> {
        if let Some(load_error) = &self.load_error {
            return Err(IgnoredConflictError::Io(format!(
                "{load_error}\nThe existing file was left untouched."
            )));
        }

        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
        }

        let temporary = format!(
            "{}.{}.tmp",
            self.path.to_string_lossy(),
            crate::blob_merge_store::slug()
        );
        let json = serde_json::to_string_pretty(&next)
            .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;

        let result = (|| {
            std::fs::write(&temporary, json.as_bytes())
                .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
            std::fs::rename(&temporary, &self.path)
                .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
            Ok(())
        })();

        let _ = std::fs::remove_file(&temporary);
        result?;

        self.document = next;
        Ok(())
    }
}

fn is_script(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".ws")
}

fn is_rs_blob(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".rsblob")
}

fn is_precompiled_script_symbol(relative_path: &str) -> bool {
    [
        "Enums\\",
        "Fields\\",
        "Defaults\\",
        "Types\\",
        "Functions\\",
    ]
    .iter()
    .any(|prefix| {
        relative_path
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    })
}

/// `NormalizeRule`: reject escapes, traversal and separators other than `\`.
pub fn normalize_rule(rule: &str) -> Result<String, IgnoredConflictError> {
    let message =
        "Enter a filename or relative path, optionally using * and ?. Example: strings.list";
    let value = rule.trim().replace('/', "\\");

    let invalid = value.is_empty()
        || value.len() > 1024
        || value.starts_with('\\')
        || value
            .chars()
            .any(|character| matches!(character, ':' | '\0' | '\r' | '\n' | '"' | '<' | '>' | '|'))
        || value
            .split('\\')
            .any(|segment| segment == ".." || segment == "." || segment.is_empty());

    if invalid {
        return Err(IgnoredConflictError::InvalidRule(message.to_owned()));
    }

    Ok(value)
}

/// `MatchesRule`: a rule without a path separator matches the file name only.
pub fn matches_rule(relative_path: &str, rule: &str) -> Result<bool, IgnoredConflictError> {
    let normalized = relative_path.replace('/', "\\");
    let pattern = normalize_rule(rule)?;

    let normalized = if !pattern.contains('\\') {
        normalized
            .rsplit('\\')
            .next()
            .unwrap_or(&normalized)
            .to_owned()
    } else {
        normalized
    };

    Ok(matches_wildcard(&normalized, &pattern))
}

/// `ConflictSearch.MatchesWildcard`: `*` and `?` with case-insensitive
/// comparison, implemented as the same backtracking scan.
pub fn matches_wildcard(text: &str, pattern: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let mut input = 0usize;
    let mut token = 0usize;
    let mut star: Option<usize> = None;
    let mut retry = 0usize;

    while input < text.len() {
        if token < pattern.len()
            && (pattern[token] == '?' || upper(pattern[token]) == upper(text[input]))
        {
            input += 1;
            token += 1;
        } else if token < pattern.len() && pattern[token] == '*' {
            star = Some(token);
            token += 1;
            retry = input;
        } else if let Some(star) = star {
            token = star + 1;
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

fn upper(character: char) -> char {
    character.to_uppercase().next().unwrap_or(character)
}

fn fingerprint(
    conflict: &ModFile,
    game: &GamePaths,
    hashes: &mut HashMap<String, String>,
) -> Result<String, IgnoredConflictError> {
    let mut sources: Vec<String> = Vec::new();

    let mut mods: Vec<&FileHash> = conflict.mods.iter().collect();
    mods.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
    });

    for source in mods {
        let path = conflict
            .get_mod_file(&source.name, game)
            .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
        let full = absolute_path(Path::new(&path));
        let key = full.to_string_lossy().to_ascii_lowercase();

        let hash = match hashes.get(&key) {
            Some(hash) => hash.clone(),
            None => {
                let before = std::fs::metadata(&full)
                    .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
                let bytes = std::fs::read(&full)
                    .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
                let hash = hex_upper(&Sha256::digest(&bytes));
                let after = std::fs::metadata(&full)
                    .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;

                if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
                    return Err(IgnoredConflictError::Io(format!(
                        "The source changed while being checked: {}",
                        full.to_string_lossy()
                    )));
                }

                hashes.insert(key, hash.clone());
                hash
            }
        };

        sources.push(source.name.to_ascii_uppercase());
        sources.push(full.to_string_lossy().to_ascii_uppercase());
        sources.push(hash);
    }

    let payload = serde_json::to_vec(&sources)
        .map_err(|error| IgnoredConflictError::Io(error.to_string()))?;
    Ok(hex_upper(&Sha256::digest(&payload)))
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|current| current.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-ignore-{tag}-{}-{id}", std::process::id()))
    }

    fn game_with(mods: &Path) -> GamePaths {
        GamePaths::for_mods_directory(&mods.to_string_lossy())
    }

    fn conflict(relative: &str, mod_name: &str) -> ModFile {
        let mut file = ModFile::new(relative, None);
        file.mods.push(FileHash {
            name: mod_name.to_owned(),
            ..FileHash::default()
        });
        file
    }

    #[test]
    fn wildcards_and_rules_match_paths() {
        assert!(matches_wildcard("strings.list", "strings.list"));
        assert!(matches_wildcard("strings.list", "strings.*"));
        assert!(matches_wildcard("strings.list", "???????.list"));
        assert!(matches_wildcard("a/b/c.ws", "a/*/c.ws"));
        // '?' matches any single character, including 'l'.
        assert!(matches_wildcard("strings.list", "strings.?ist"));
        assert!(!matches_wildcard("strings.list", "xtrings.list"));

        // A rule without a separator matches the file name only.
        assert!(matches_rule("mods/deep/strings.list", "strings.list").unwrap());
        // A rule with a separator matches the full relative path.
        assert!(matches_rule("mods/deep/strings.list", "mods/*/str*.list").unwrap());
        assert!(!matches_rule("mods/deep/strings.list", "deep/str*.list").unwrap());
        assert!(!matches_rule("mods/deep/strings.list", "nomatch/*").unwrap());

        // Traversal and foreign separators are rejected.
        assert!(normalize_rule("..\\evil").is_err());
        assert!(normalize_rule("a/b").is_ok_and(|value| value == "a\\b"));
        assert!(normalize_rule(" with space ").is_ok_and(|value| value == "with space"));
    }

    #[test]
    fn temporary_ignores_expire_when_sources_change() {
        let base = unique_root("expire");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/scripts")).unwrap();
        let source = mods.join("modA/content/scripts/a.ws");
        std::fs::write(&source, b"original").unwrap();

        let store_path = base.join("ignored.json");
        let game = game_with(&mods);

        let mut store = IgnoredConflictStore::load(&store_path);
        let conflict = conflict("a.ws", "modA");
        store.ignore_until_changed(&[&conflict], &game).unwrap();
        assert_eq!(store.conflicts().len(), 1);

        // Unchanged source: the ignore survives evaluation.
        let evaluated = store
            .evaluate(&[&conflict], true, true, true, &game)
            .unwrap();
        assert!(evaluated.contains(&IgnoredConflictStore::key_for(&conflict)));

        // A changed source expires the ignore.
        std::fs::write(&source, b"edited").unwrap();
        let evaluated = store
            .evaluate(&[&conflict], true, true, true, &game)
            .unwrap();
        assert!(!evaluated.contains(&IgnoredConflictStore::key_for(&conflict)));

        // The expired ignore was committed away.
        let reloaded = IgnoredConflictStore::load(&store_path);
        assert!(reloaded.conflicts().is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn permanent_rules_match_across_scans() {
        let base = unique_root("permanent");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/scripts")).unwrap();
        std::fs::write(mods.join("modA/content/scripts/a.ws"), b"one").unwrap();

        let store_path = base.join("ignored.json");
        let game = game_with(&mods);

        let mut store = IgnoredConflictStore::load(&store_path);
        store
            .add_permanent_rules(&["strings.list".to_owned()])
            .unwrap();
        store
            .add_permanent_rules(&["STRINGS.LIST".to_owned()])
            .unwrap();
        assert_eq!(store.permanent_rules().len(), 1, "case-insensitive dedup");

        let conflict = conflict("modA/strings.list", "modA");
        assert!(store.is_permanent(&conflict));

        // Permanent rules survive evaluation even when the file changed.
        std::fs::write(mods.join("modA/content/scripts/a.ws"), b"two").unwrap();
        let evaluated = store
            .evaluate(&[&conflict], true, true, true, &game)
            .unwrap();
        assert!(evaluated.contains(&IgnoredConflictStore::key_for(&conflict)));

        // Removing the rule reverts to fingerprint checking.
        store
            .remove_permanent_rules(&["strings.list".to_owned()])
            .unwrap();
        assert!(store.permanent_rules().is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn restore_removes_selected_ignores_and_a_load_error_guards_the_file() {
        let base = unique_root("restore");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let store_path = base.join("ignored.json");
        let game = game_with(&base.join("Mods"));

        std::fs::create_dir_all(base.join("Mods/modA/content/scripts")).unwrap();
        std::fs::create_dir_all(base.join("Mods/modB/content/scripts")).unwrap();
        std::fs::write(base.join("Mods/modA/content/scripts/a.ws"), b"a").unwrap();
        std::fs::write(base.join("Mods/modB/content/scripts/b.ws"), b"b").unwrap();

        let mut store = IgnoredConflictStore::load(&store_path);
        let first = conflict("a.ws", "modA");
        let second = conflict("b.ws", "modB");
        store
            .ignore_until_changed(&[&first, &second], &game)
            .unwrap();

        store
            .restore(&[IgnoredConflictStore::key_for(&first)])
            .unwrap();
        assert_eq!(store.conflicts().len(), 1);
        assert_eq!(
            store.conflicts()[0].key,
            IgnoredConflictStore::key_for(&second)
        );

        // A corrupt store reports a load error and refuses to overwrite.
        std::fs::write(&store_path, b"{broken").unwrap();
        let store = IgnoredConflictStore::load(&store_path);
        assert!(store.load_error.is_some());
        let mut store = store;
        let error = store.add_permanent_rules(&["x.ws".to_owned()]).unwrap_err();
        assert!(error
            .to_string()
            .contains("The existing file was left untouched."));
        assert!(store_path.is_file());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn store_paths_differ_per_game() {
        let first = IgnoredConflictStore::store_path("/games/one/Mods");
        let second = IgnoredConflictStore::store_path("/games/two/Mods");
        assert_ne!(first, second);
        assert!(first.to_string_lossy().contains("IgnoredConflicts"));
    }
}
