//! Persistent blob-merge readiness checks and conservative per-selection reuse.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeCheckCache.cs`.
//! The scanner supplies current source identities, inspected change facts,
//! inventory/settings fingerprints and output-presence observations. Cache
//! failures are misses; they never authorize a merge or a write.

use crate::merge_build::{hash_bytes, safe_path, verify_inputs, MergeInputFile};
use crate::merge_plan::MergeSourceFile;
use crate::merge_plan_cache::MergeDependencyScope;
use crate::merge_plan_persistence::{ChangedSourceFacts, CurrentPlanSource};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const CACHE_VERSION: u32 = 1;
const MAXIMUM_CACHE_BYTES: usize = 32 * 1024 * 1024;
const CACHE_SEMANTICS: &str = "ScriptMergerRemastered/rust/blob-merge-checks/v1";
static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(1);

/// A deferred UI message is persisted as data so it can be translated again
/// when the readiness result is displayed in another language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DeferredText {
    pub text: String,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub arguments: Option<Vec<DeferredText>>,
}

impl DeferredText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            context: None,
            arguments: None,
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.text.is_empty()
            && self
                .arguments
                .as_ref()
                .map_or(true, |values| values.iter().all(Self::is_valid))
    }
}

/// Result of checking whether a selected blob merge can be prepared.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobMergeReadiness {
    pub available: bool,
    #[serde(default)]
    pub failure: Option<DeferredText>,
    #[serde(default)]
    pub blocking_enum: Option<String>,
    #[serde(default)]
    pub merge_inputs: Option<Vec<String>>,
    #[serde(default)]
    pub blob_inputs: Option<Vec<String>>,
    #[serde(default)]
    pub source_files: Option<Vec<MergeSourceFile>>,
    #[serde(default)]
    pub output_paths: Option<Vec<String>>,
    #[serde(default)]
    pub needs_compilation: bool,
    #[serde(default)]
    pub symbol_outputs: Option<BTreeMap<String, Vec<String>>>,
}

impl BlobMergeReadiness {
    /// Mirrors C# `BlobMergeReadiness.Includes`.
    pub fn includes(&self, source: Option<&str>) -> bool {
        self.available
            && source.map_or(true, |name| {
                self.merge_inputs.as_ref().is_some_and(|inputs| {
                    inputs.iter().any(|input| input.eq_ignore_ascii_case(name))
                })
            })
    }

    fn is_valid(&self) -> bool {
        self.failure.as_ref().map_or(true, DeferredText::is_valid)
            && self
                .blocking_enum
                .as_ref()
                .map_or(true, |value| !value.is_empty())
            && self
                .merge_inputs
                .as_ref()
                .map_or(true, |values| values.iter().all(|value| !value.is_empty()))
            && self
                .blob_inputs
                .as_ref()
                .map_or(true, |values| values.iter().all(|value| !value.is_empty()))
            && self.source_files.as_ref().map_or(true, |values| {
                values
                    .iter()
                    .all(|value| !value.mod_name.is_empty() && !value.path.is_empty())
            })
            && self
                .output_paths
                .as_ref()
                .map_or(true, |values| values.iter().all(|value| !value.is_empty()))
            && self.symbol_outputs.as_ref().map_or(true, |values| {
                values.iter().all(|(key, paths)| {
                    !key.is_empty() && paths.iter().all(|path| !path.is_empty())
                })
            })
    }
}

/// A source snapshot used by the global check cache and by individual scopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedBlobMergeSource {
    pub identity: String,
    pub inputs: Vec<MergeInputFile>,
    pub paths: Vec<String>,
}

/// Selection-specific inputs that determine whether a cached readiness result
/// is still safe to reuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedBlobMergeScope {
    pub dependencies: MergeDependencyScope,
    pub settings_mods: Vec<String>,
    pub fingerprint: String,
    /// Paths are relative to the managed Mods directory in the Rust cache.
    pub outputs: BTreeMap<String, bool>,
    pub placement_context: Option<String>,
    pub sources: BTreeMap<String, SavedBlobMergeSource>,
    pub inventory: String,
}

/// Persisted readiness results for one Mods directory and inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedBlobMergeChecks {
    pub identity: String,
    pub fingerprint: String,
    pub inputs: Vec<MergeInputFile>,
    pub mods_directory: String,
    pub vanilla_directory: String,
    pub inventory_path: String,
    pub vanilla_paths: Vec<String>,
    pub sources: BTreeMap<String, SavedBlobMergeSource>,
    pub recovered: Vec<String>,
    pub recovery_failures: BTreeMap<String, DeferredText>,
    pub results: BTreeMap<String, BlobMergeReadiness>,
    pub scopes: BTreeMap<String, SavedBlobMergeScope>,
    /// Paths are relative to `mods_directory`; values are safety observations.
    pub output_checks: BTreeMap<String, bool>,
    pub managed_inventory: String,
}

impl SavedBlobMergeChecks {
    /// Reject incomplete JSON before any part of it is considered reusable.
    pub fn is_structurally_valid(&self) -> bool {
        !self.identity.is_empty()
            && !self.fingerprint.is_empty()
            && !self.mods_directory.is_empty()
            && !self.vanilla_directory.is_empty()
            && !self.inventory_path.is_empty()
            && !self.managed_inventory.is_empty()
            && self.inputs.iter().all(valid_input)
            && self.vanilla_paths.iter().all(|path| !path.is_empty())
            && unique_case_insensitive_keys(&self.sources)
            && self.sources.values().all(|source| valid_source(source))
            && self.recovered.iter().all(|name| !name.is_empty())
            && self.recovery_failures.values().all(DeferredText::is_valid)
            && !self.results.is_empty()
            && self.results.values().all(BlobMergeReadiness::is_valid)
            && unique_case_insensitive_keys(&self.scopes)
            && self.scopes.values().all(valid_scope)
            && self.output_checks.keys().all(|path| !path.is_empty())
    }

    /// Global checks shared by every selection. Individual selection scopes
    /// are filtered separately in `filter`.
    pub fn matches_global(&self, current: &BlobMergeCheckValidationContext<'_>) -> bool {
        if !self.is_structurally_valid()
            || self.identity != current.identity
            || !current.valid
            || current.inventory_update_interrupted
            || current
                .sources
                .iter()
                .any(|source| source.is_mod_io && !source.state_known)
            || !same_path(&self.mods_directory, &current.mods_directory)
            || !same_path(&self.vanilla_directory, &current.vanilla_directory)
            || !same_path(&self.inventory_path, &current.inventory_path)
            || self.managed_inventory != current.managed_inventory_fingerprint
            || !same_paths(&self.vanilla_paths, current.vanilla_paths)
            || verify_inputs(&self.inputs).is_err()
        {
            return false;
        }

        self.output_checks
            .keys()
            .all(|relative| safe_path(&current.mods_directory, relative).is_ok())
    }

    /// Keep only readiness results whose selection-specific facts remain valid.
    ///
    /// A changed source may be ignored only when the scanner successfully
    /// inspected it and its declarations, references and paths are disjoint
    /// from the saved dependency scope. `changed_facts == None` fails closed.
    pub fn filter(&self, current: &BlobMergeCheckValidationContext<'_>) -> Option<Self> {
        if !self.matches_global(current) {
            return None;
        }

        let current_sources = unique_current_sources(current.sources)?;
        let unchanged: HashMap<String, bool> = current
            .sources
            .iter()
            .map(|source| {
                let key = case_key(&source.name);
                let same = find_saved_source(&self.sources, &source.name).is_some_and(|before| {
                    before.identity == source.identity
                        && same_paths(&before.paths, &source.paths)
                        && verify_inputs(&before.inputs).is_ok()
                });
                (key, same)
            })
            .collect();

        let mut retained_scopes = BTreeMap::new();
        for (selection, scope) in &self.scopes {
            if lookup_case_insensitive(current.settings_fingerprints, selection)
                != Some(&scope.fingerprint)
            {
                continue;
            }

            if lookup_case_insensitive(current.inventory_fingerprints, selection)
                != Some(&scope.inventory)
            {
                continue;
            }

            if scope
                .placement_context
                .as_deref()
                .is_some_and(|saved| saved != current.placement_fingerprint)
            {
                continue;
            }

            let scope_sources_match = scope.sources.iter().all(|(name, before)| {
                let Some(now) = current_sources.get(&case_key(name)) else {
                    return false;
                };
                before.identity == now.identity
                    && before.paths.iter().all(|path| {
                        contains_case_insensitive(&now.paths, path)
                            || before.inputs.iter().any(|input| {
                                input.path.eq_ignore_ascii_case(path) && input.read_path.is_some()
                            })
                    })
                    && verify_inputs(&before.inputs).is_ok()
            });
            if !scope_sources_match {
                continue;
            }

            let outputs_match = scope.outputs.iter().all(|(relative, expected)| {
                safe_path(&current.mods_directory, relative).is_ok()
                    && lookup_case_insensitive(current.output_presence, relative)
                        .is_some_and(|actual| actual == expected)
            });
            if !outputs_match {
                continue;
            }

            let inventory_matches =
                lookup_case_insensitive(current.inventory_fingerprints, selection)
                    .is_some_and(|fingerprint| fingerprint == &scope.inventory);
            if !inventory_matches {
                continue;
            }

            let relevant_change = current.sources.iter().any(|source| {
                if unchanged
                    .get(&case_key(&source.name))
                    .copied()
                    .unwrap_or(false)
                {
                    return false;
                }
                match source.changed_facts.as_ref() {
                    None => true,
                    Some(facts) => facts_relevant(facts, &scope.dependencies),
                }
            });
            if !relevant_change {
                retained_scopes.insert(selection.clone(), scope.clone());
            }
        }

        let retained_results: BTreeMap<String, BlobMergeReadiness> = self
            .results
            .iter()
            .filter(|(key, _)| contains_case_insensitive_key(&retained_scopes, key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if retained_results.is_empty() {
            return None;
        }

        let retained_names: HashSet<String> = retained_results
            .keys()
            .flat_map(|key| key.split('\n').map(case_key))
            .collect();
        let recovery_failures = self
            .recovery_failures
            .iter()
            .filter(|(name, _)| retained_names.contains(&case_key(name)))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();

        let mut filtered = self.clone();
        filtered.results = retained_results;
        filtered.scopes = retained_scopes;
        filtered.recovery_failures = recovery_failures;
        Some(filtered)
    }
}

/// Live scan observations supplied by the future `LoadedBlobMerge` scanner.
/// Fingerprints are computed by the inventory/settings layer, not guessed by
/// the cache. Output keys are managed relative paths.
pub struct BlobMergeCheckValidationContext<'a> {
    pub identity: &'a str,
    pub valid: bool,
    pub mods_directory: PathBuf,
    pub vanilla_directory: PathBuf,
    pub inventory_path: PathBuf,
    pub inventory_update_interrupted: bool,
    pub managed_inventory_fingerprint: &'a str,
    pub vanilla_paths: &'a [String],
    pub settings_fingerprints: &'a BTreeMap<String, String>,
    pub inventory_fingerprints: &'a BTreeMap<String, String>,
    pub placement_fingerprint: &'a str,
    pub output_presence: &'a BTreeMap<String, bool>,
    pub sources: &'a [CurrentPlanSource],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlobMergeCheckCacheStats {
    pub hits: u64,
    pub writes: u64,
    pub misses: u64,
    pub corruptions: u64,
}

/// The engine fingerprint used by ownership metadata. C# hashes its embedded
/// build-time `MergeSemantics` resource; the Rust port uses its own stable
/// semantics tag because the fingerprint is internal bookkeeping, not a
/// cross-tool contract.
pub fn engine_fingerprint() -> String {
    hash_bytes(CACHE_SEMANTICS.as_bytes())
}

/// JSON-envelope cache mirroring C# `BlobMergeCheckCache` version 4.
/// The payload is a JSON string whose UTF-8 bytes are independently hashed.
pub struct BlobMergeCheckCache {
    directory: PathBuf,
    file_path: PathBuf,
    engine_fingerprint: String,
    stats: BlobMergeCheckCacheStats,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CacheEnvelope {
    version: u32,
    engine: String,
    payload: String,
    sha256: String,
}

impl BlobMergeCheckCache {
    pub fn new(
        directory: impl Into<PathBuf>,
        mods_directory: impl AsRef<Path>,
        inventory_path: impl AsRef<Path>,
        engine_fingerprint: &str,
    ) -> Self {
        let directory = directory.into();
        let mut identity = normalized_full_path(mods_directory.as_ref());
        identity.push('\n');
        identity.push_str(&normalized_full_path(inventory_path.as_ref()));
        let file_path = directory.join(format!("{}.json", hash_bytes(identity.as_bytes())));
        // Deliberately namespaced away from the C# version-4 cache: this
        // Rust record uses root-relative output paths and a different schema.
        let engine_fingerprint =
            hash_bytes(format!("{CACHE_SEMANTICS}\n{engine_fingerprint}").as_bytes());
        Self {
            directory,
            file_path,
            engine_fingerprint,
            stats: BlobMergeCheckCacheStats::default(),
        }
    }

    pub fn for_application_storage(
        application_storage: impl AsRef<Path>,
        mods_directory: impl AsRef<Path>,
        inventory_path: impl AsRef<Path>,
        engine_fingerprint: &str,
    ) -> Self {
        Self::new(
            application_storage.as_ref().join("Cache"),
            mods_directory,
            inventory_path,
            engine_fingerprint,
        )
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn stats(&self) -> BlobMergeCheckCacheStats {
        self.stats
    }

    pub fn read(
        &mut self,
        identity: &str,
        current: &BlobMergeCheckValidationContext<'_>,
    ) -> Option<SavedBlobMergeChecks> {
        let metadata = match fs::metadata(&self.file_path) {
            Ok(metadata) if metadata.len() <= MAXIMUM_CACHE_BYTES as u64 => metadata,
            Ok(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };
        let _ = metadata;
        let bytes = match fs::read(&self.file_path) {
            Ok(bytes) if bytes.len() <= MAXIMUM_CACHE_BYTES => bytes,
            Ok(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };

        let envelope: CacheEnvelope = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };
        if envelope.version != CACHE_VERSION
            || envelope.engine != self.engine_fingerprint
            || hash_bytes(envelope.payload.as_bytes()) != envelope.sha256
        {
            self.stats.corruptions = self.stats.corruptions.saturating_add(1);
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        }

        let saved: SavedBlobMergeChecks = match serde_json::from_str(&envelope.payload) {
            Ok(value) => value,
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };
        if saved.identity != identity || current.identity != identity {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        }
        match saved.filter(current) {
            Some(filtered) => {
                self.stats.hits = self.stats.hits.saturating_add(1);
                Some(filtered)
            }
            None => {
                self.stats.misses = self.stats.misses.saturating_add(1);
                None
            }
        }
    }

    /// Cache writes are optional. Invalid/stale snapshots and I/O errors are
    /// harmless and must not turn a successful scan into a failed operation.
    pub fn write(
        &mut self,
        saved: &SavedBlobMergeChecks,
        current: &BlobMergeCheckValidationContext<'_>,
        snapshot_verified: bool,
    ) -> bool {
        if saved.identity != current.identity
            || !saved.is_structurally_valid()
            || (!snapshot_verified && !saved.matches_global(current))
            || saved
                .inputs
                .iter()
                .chain(
                    saved
                        .sources
                        .values()
                        .flat_map(|source| source.inputs.iter()),
                )
                .chain(
                    saved
                        .scopes
                        .values()
                        .flat_map(|scope| scope.sources.values())
                        .flat_map(|source| source.inputs.iter()),
                )
                .any(|input| verify_inputs(std::slice::from_ref(input)).is_err())
        {
            return false;
        }

        let payload = match serde_json::to_string(saved) {
            Ok(payload) if payload.len() <= MAXIMUM_CACHE_BYTES => payload,
            _ => return false,
        };
        let envelope = CacheEnvelope {
            version: CACHE_VERSION,
            engine: self.engine_fingerprint.clone(),
            sha256: hash_bytes(payload.as_bytes()),
            payload,
        };
        let bytes = match serde_json::to_vec(&envelope) {
            Ok(bytes) if bytes.len() <= MAXIMUM_CACHE_BYTES => bytes,
            _ => return false,
        };

        let temporary = self.temporary_path();
        let result = (|| -> io::Result<()> {
            fs::create_dir_all(&self.directory)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);

            #[cfg(windows)]
            if self.file_path.exists() {
                fs::remove_file(&self.file_path)?;
            }
            fs::rename(&temporary, &self.file_path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
            return false;
        }
        self.stats.writes = self.stats.writes.saturating_add(1);
        true
    }

    pub fn remove(&mut self) -> bool {
        fs::remove_file(&self.file_path).is_ok()
    }

    fn temporary_path(&self) -> PathBuf {
        let sequence = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut name = self.file_path.as_os_str().to_os_string();
        name.push(format!(
            ".{}-{timestamp}-{sequence}.tmp",
            std::process::id()
        ));
        PathBuf::from(name)
    }
}

fn valid_input(input: &MergeInputFile) -> bool {
    !input.path.is_empty()
        && (input.sha256.is_empty() || is_sha256_hex(&input.sha256))
        && input
            .suppressed_path
            .as_ref()
            .map_or(true, |path| !path.is_empty())
        && input
            .read_path
            .as_ref()
            .map_or(true, |path| !path.is_empty())
}

fn valid_source(source: &SavedBlobMergeSource) -> bool {
    !source.identity.is_empty()
        && source.inputs.iter().all(valid_input)
        && source.paths.iter().all(|path| !path.is_empty())
}

fn valid_scope(scope: &SavedBlobMergeScope) -> bool {
    !scope.fingerprint.is_empty()
        && !scope.inventory.is_empty()
        && scope.settings_mods.iter().all(|name| !name.is_empty())
        && scope.outputs.keys().all(|path| !path.is_empty())
        && scope
            .sources
            .iter()
            .all(|(name, source)| !name.is_empty() && valid_source(source))
        && scope.dependencies.mods.iter().all(|name| !name.is_empty())
        && scope
            .dependencies
            .changed_names
            .iter()
            .all(|name| !name.is_empty())
        && scope
            .dependencies
            .overlap_names
            .iter()
            .all(|name| !name.is_empty())
        && scope
            .dependencies
            .used_names
            .iter()
            .all(|name| !name.is_empty())
        && scope.dependencies.paths.iter().all(|path| !path.is_empty())
        && scope
            .dependencies
            .files
            .iter()
            .all(|file| !file.mod_name.is_empty() && !file.path.is_empty())
}

fn unique_case_insensitive_keys<T>(values: &BTreeMap<String, T>) -> bool {
    let mut seen = HashSet::with_capacity(values.len());
    values.keys().all(|key| seen.insert(case_key(key)))
}

fn unique_current_sources<'a>(
    sources: &'a [CurrentPlanSource],
) -> Option<HashMap<String, &'a CurrentPlanSource>> {
    let mut result = HashMap::with_capacity(sources.len());
    for source in sources {
        if source.name.is_empty()
            || source.identity.is_empty()
            || source.paths.iter().any(|path| path.is_empty())
            || result.insert(case_key(&source.name), source).is_some()
        {
            return None;
        }
    }
    Some(result)
}

fn find_saved_source<'a>(
    sources: &'a BTreeMap<String, SavedBlobMergeSource>,
    name: &str,
) -> Option<&'a SavedBlobMergeSource> {
    sources
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
        .map(|(_, source)| source)
}

fn facts_relevant(facts: &ChangedSourceFacts, dependencies: &MergeDependencyScope) -> bool {
    intersects_ordinal(&facts.mentioned, &dependencies.changed_names)
        || intersects_ordinal(&facts.declared, &dependencies.used_names)
        || intersects_ordinal(&facts.declared, &dependencies.overlap_names)
        || intersects_case_insensitive(&facts.paths, &dependencies.paths)
}

fn intersects_ordinal(left: &[String], right: &[String]) -> bool {
    let values: HashSet<&str> = right.iter().map(String::as_str).collect();
    left.iter().any(|value| values.contains(value.as_str()))
}

fn intersects_case_insensitive(left: &[String], right: &[String]) -> bool {
    left.iter().any(|value| {
        right
            .iter()
            .any(|candidate| value.eq_ignore_ascii_case(candidate))
    })
}

fn same_paths(left: &[String], right: &[String]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn contains_case_insensitive(values: &[String], value: &str) -> bool {
    values
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(value))
}

fn same_path(left: &str, right: &Path) -> bool {
    normalized_full_path(Path::new(left)).eq_ignore_ascii_case(&normalized_full_path(right))
}

fn normalized_full_path(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut parts = Vec::<std::ffi::OsString>::new();
    for component in absolute.components() {
        use std::path::Component;
        match component {
            Component::Prefix(prefix) => parts.push(prefix.as_os_str().to_os_string()),
            Component::RootDir => parts.push(component.as_os_str().to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            Component::Normal(value) => parts.push(value.to_os_string()),
        }
    }
    let mut normalized = PathBuf::new();
    for part in parts {
        normalized.push(part);
    }
    normalized.to_string_lossy().replace('/', "\\")
}

fn case_key(value: &str) -> String {
    value.chars().flat_map(char::to_lowercase).collect()
}

fn lookup_case_insensitive<'a, T>(values: &'a BTreeMap<String, T>, key: &str) -> Option<&'a T> {
    values
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

fn contains_case_insensitive_key<T>(values: &BTreeMap<String, T>, key: &str) -> bool {
    values
        .keys()
        .any(|candidate| candidate.eq_ignore_ascii_case(key))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_plan_cache::MergeDependencyScope;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_directory(label: &str) -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "smr-blob-check-cache-{label}-{}-{id}",
            std::process::id()
        ))
    }

    fn sample_saved(root: &Path) -> SavedBlobMergeChecks {
        let selection = "modA\nmodB".to_owned();
        let mut results = BTreeMap::new();
        results.insert(
            selection.clone(),
            BlobMergeReadiness {
                available: true,
                merge_inputs: Some(vec!["modA".into(), "modB".into()]),
                ..Default::default()
            },
        );
        let mut scopes = BTreeMap::new();
        scopes.insert(
            selection,
            SavedBlobMergeScope {
                dependencies: MergeDependencyScope {
                    changed_names: vec!["Changed".into()],
                    overlap_names: vec!["Overlap".into()],
                    used_names: vec!["Used".into()],
                    paths: vec!["scripts/related.ws".into()],
                    ..Default::default()
                },
                settings_mods: vec!["modA".into(), "modB".into()],
                fingerprint: "A".repeat(64),
                outputs: BTreeMap::new(),
                placement_context: None,
                sources: BTreeMap::new(),
                inventory: "B".repeat(64),
            },
        );
        SavedBlobMergeChecks {
            identity: "scan-identity".into(),
            fingerprint: "scan-fingerprint".into(),
            inputs: Vec::new(),
            mods_directory: root.join("Mods").to_string_lossy().into_owned(),
            vanilla_directory: root.join("Vanilla").to_string_lossy().into_owned(),
            inventory_path: root
                .join("MergeInventory.xml")
                .to_string_lossy()
                .into_owned(),
            vanilla_paths: Vec::new(),
            sources: BTreeMap::new(),
            recovered: Vec::new(),
            recovery_failures: BTreeMap::new(),
            results,
            scopes,
            output_checks: BTreeMap::new(),
            managed_inventory: "C".repeat(64),
        }
    }

    fn context<'a>(
        saved: &'a SavedBlobMergeChecks,
        root: &'a Path,
        sources: &'a [CurrentPlanSource],
        settings: &'a BTreeMap<String, String>,
        inventories: &'a BTreeMap<String, String>,
        outputs: &'a BTreeMap<String, bool>,
    ) -> BlobMergeCheckValidationContext<'a> {
        BlobMergeCheckValidationContext {
            identity: &saved.identity,
            valid: true,
            mods_directory: root.join("Mods"),
            vanilla_directory: root.join("Vanilla"),
            inventory_path: root.join("MergeInventory.xml"),
            inventory_update_interrupted: false,
            managed_inventory_fingerprint: &saved.managed_inventory,
            vanilla_paths: &saved.vanilla_paths,
            settings_fingerprints: settings,
            inventory_fingerprints: inventories,
            placement_fingerprint: "placement",
            output_presence: outputs,
            sources,
        }
    }

    fn fingerprints() -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        (
            BTreeMap::from([("modA\nmodB".into(), "A".repeat(64))]),
            BTreeMap::from([("modA\nmodB".into(), "B".repeat(64))]),
        )
    }

    #[test]
    fn readiness_uses_pascal_case_json_and_includes_filter() {
        let value = BlobMergeReadiness {
            available: true,
            merge_inputs: Some(vec!["modA".into()]),
            ..Default::default()
        };
        let json = serde_json::to_string(&value).unwrap();
        assert!(json.contains("\"Available\""));
        assert!(json.contains("\"MergeInputs\""));
        assert!(value.includes(Some("MODA")));
        assert!(!value.includes(Some("modB")));
        assert!(value.includes(None));
    }

    #[test]
    fn cache_round_trips_and_filters_a_valid_selection() {
        let root = temporary_directory("roundtrip");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let saved = sample_saved(&root);
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &[], &settings, &inventories, &outputs);
        let mut cache = BlobMergeCheckCache::new(
            root.join("Cache"),
            root.join("Mods"),
            root.join("MergeInventory.xml"),
            "D".repeat(64).as_str(),
        );
        assert!(cache.write(&saved, &current, false));
        let restored = cache.read("scan-identity", &current).unwrap();
        assert_eq!(restored.results.len(), 1);
        assert_eq!(cache.stats().hits, 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn changed_unselected_source_with_irrelevant_facts_keeps_result() {
        let root = temporary_directory("irrelevant");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let mut saved = sample_saved(&root);
        saved.sources.insert(
            "modC".into(),
            SavedBlobMergeSource {
                identity: "old-identity".into(),
                inputs: Vec::new(),
                paths: vec!["old.ws".into()],
            },
        );
        let sources = vec![CurrentPlanSource {
            name: "modC".into(),
            identity: "new-identity".into(),
            paths: vec!["new.ws".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: Some(ChangedSourceFacts {
                declared: vec!["Unrelated".into()],
                mentioned: vec!["Unrelated".into()],
                paths: vec!["scripts/unrelated.ws".into()],
            }),
        }];
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &sources, &settings, &inventories, &outputs);
        assert!(saved.filter(&current).is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn changed_source_referencing_a_changed_name_invalidates_result() {
        let root = temporary_directory("relevant");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let mut saved = sample_saved(&root);
        saved.sources.insert(
            "modC".into(),
            SavedBlobMergeSource {
                identity: "old-identity".into(),
                inputs: Vec::new(),
                paths: vec!["old.ws".into()],
            },
        );
        let sources = vec![CurrentPlanSource {
            name: "modC".into(),
            identity: "new-identity".into(),
            paths: vec!["new.ws".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: Some(ChangedSourceFacts {
                declared: Vec::new(),
                mentioned: vec!["Changed".into()],
                paths: Vec::new(),
            }),
        }];
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &sources, &settings, &inventories, &outputs);
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unreadable_changed_source_fails_closed() {
        let root = temporary_directory("unreadable");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let mut saved = sample_saved(&root);
        saved.sources.insert(
            "modC".into(),
            SavedBlobMergeSource {
                identity: "old-identity".into(),
                inputs: Vec::new(),
                paths: vec!["old.ws".into()],
            },
        );
        let sources = vec![CurrentPlanSource {
            name: "modC".into(),
            identity: "new-identity".into(),
            paths: vec!["new.ws".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: None,
        }];
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &sources, &settings, &inventories, &outputs);
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_mod_io_state_invalidates_all_cached_results() {
        let root = temporary_directory("unknown-modio");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let saved = sample_saved(&root);
        let sources = vec![CurrentPlanSource {
            name: "mod.io".into(),
            identity: "identity".into(),
            paths: Vec::new(),
            is_mod_io: true,
            state_known: false,
            changed_facts: None,
        }];
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &sources, &settings, &inventories, &outputs);
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn settings_or_scoped_inventory_changes_invalidate_only_matching_scope() {
        let root = temporary_directory("scope-fingerprint");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let saved = sample_saved(&root);
        let settings = BTreeMap::from([("modA\nmodB".into(), "X".repeat(64))]);
        let inventories = BTreeMap::from([("modA\nmodB".into(), "B".repeat(64))]);
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &[], &settings, &inventories, &outputs);
        assert!(saved.filter(&current).is_none());

        let (settings, inventories) = fingerprints();
        let changed_inventory = BTreeMap::from([("modA\nmodB".into(), "Y".repeat(64))]);
        let current = context(&saved, &root, &[], &settings, &changed_inventory, &outputs);
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn output_presence_and_path_containment_are_checked() {
        let root = temporary_directory("outputs");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let mut saved = sample_saved(&root);
        let selection = "modA\nmodB";
        saved
            .scopes
            .get_mut(selection)
            .unwrap()
            .outputs
            .insert("modA/content/scripts/output.ws".into(), true);
        let (settings, inventories) = fingerprints();
        let absent = BTreeMap::from([("modA/content/scripts/output.ws".into(), false)]);
        let current = context(&saved, &root, &[], &settings, &inventories, &absent);
        assert!(saved.filter(&current).is_none());

        saved.output_checks.insert("../escape".into(), false);
        let present = BTreeMap::from([("modA/content/scripts/output.ws".into(), true)]);
        let current = context(&saved, &root, &[], &settings, &inventories, &present);
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn managed_inventory_and_interrupted_update_invalidate_cache() {
        let root = temporary_directory("inventory-state");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let saved = sample_saved(&root);
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = BlobMergeCheckValidationContext {
            identity: &saved.identity,
            valid: true,
            mods_directory: root.join("Mods"),
            vanilla_directory: root.join("Vanilla"),
            inventory_path: root.join("MergeInventory.xml"),
            inventory_update_interrupted: true,
            managed_inventory_fingerprint: &saved.managed_inventory,
            vanilla_paths: &saved.vanilla_paths,
            settings_fingerprints: &settings,
            inventory_fingerprints: &inventories,
            placement_fingerprint: "placement",
            output_presence: &outputs,
            sources: &[],
        };
        assert!(saved.filter(&current).is_none());
        let current = BlobMergeCheckValidationContext {
            inventory_update_interrupted: false,
            managed_inventory_fingerprint: "different",
            ..current
        };
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_envelope_is_a_cache_miss() {
        let root = temporary_directory("corrupt");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let saved = sample_saved(&root);
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &[], &settings, &inventories, &outputs);
        let mut cache = BlobMergeCheckCache::new(
            root.join("Cache"),
            root.join("Mods"),
            root.join("MergeInventory.xml"),
            "E".repeat(64).as_str(),
        );
        fs::create_dir_all(root.join("Cache")).unwrap();
        fs::write(cache.file_path(), b"{not-json").unwrap();
        assert!(cache.read("scan-identity", &current).is_none());
        assert_eq!(cache.stats().corruptions, 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn source_used_by_scope_must_match_identity_and_inputs() {
        let root = temporary_directory("scope-source");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let mut saved = sample_saved(&root);
        saved.scopes.get_mut("modA\nmodB").unwrap().sources.insert(
            "modA".into(),
            SavedBlobMergeSource {
                identity: "old".into(),
                inputs: Vec::new(),
                paths: vec!["blob.rsblob".into()],
            },
        );
        let sources = vec![CurrentPlanSource {
            name: "modA".into(),
            identity: "new".into(),
            paths: vec!["blob.rsblob".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: Some(ChangedSourceFacts::default()),
        }];
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &sources, &settings, &inventories, &outputs);
        assert!(saved.filter(&current).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn output_readiness_failures_are_preserved_only_for_retained_results() {
        let root = temporary_directory("failures");
        fs::create_dir_all(root.join("Mods")).unwrap();
        fs::create_dir_all(root.join("Vanilla")).unwrap();
        let mut saved = sample_saved(&root);
        saved
            .recovery_failures
            .insert("modA".into(), DeferredText::new("recovery failed"));
        let (settings, inventories) = fingerprints();
        let outputs = BTreeMap::new();
        let current = context(&saved, &root, &[], &settings, &inventories, &outputs);
        let filtered = saved.filter(&current).unwrap();
        assert!(filtered.recovery_failures.contains_key("modA"));
        let _ = fs::remove_dir_all(root);
    }
}

// ---------------------------------------------------------------------------
// Static helper fingerprints ported from BlobMergeCheckCache.cs (batches 031+
// and 077). These mirror the C# JSON serializations byte for byte where the
// payload shapes are compatible.
// ---------------------------------------------------------------------------

/// `BlobMergeCheckCache.SourceIdentity`.
pub fn source_identity(source: &crate::blob_merge_workspace::BlobMergeSource) -> String {
    let mut blobs = source.blobs.clone();
    blobs.sort_by_key(|path| path.to_ascii_lowercase());
    serde_json::to_string(&serde_json::json!({
        "Name": source.name,
        "Directory": source.directory,
        "IsModIo": source.is_mod_io,
        "ExistingLooseMerge": source.is_existing_loose_merge,
        "StateKnown": source.state_known,
        "Blobs": blobs,
    }))
    .unwrap_or_default()
}

/// `BlobMergeCheckCache.PlacementFingerprint`.
pub fn placement_fingerprint(
    sources: &[crate::blob_merge_workspace::BlobMergeSource],
    settings: &[crate::load_order::ModLoadSetting],
) -> String {
    let mut names: Vec<String> = sources
        .iter()
        .filter(|source| !source.is_mod_io)
        .map(|source| source.name.clone())
        .chain(settings.iter().map(|setting| setting.mod_name.clone()))
        .collect();
    names.sort();
    names.dedup();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    serde_json::to_string(&names).unwrap_or_default()
}

/// `BlobMergeCheckCache.ActivePaths`.
pub fn active_paths(source: &crate::blob_merge_workspace::BlobMergeSource) -> Vec<String> {
    if !source.blobs.is_empty() {
        let mut blobs = source.blobs.clone();
        blobs.sort_by_key(|path| path.to_ascii_lowercase());
        return blobs;
    }
    script_paths(&Path::new(&source.directory).join("content").join("scripts"))
}

/// `BlobMergeCheckCache.ScriptPaths`.
pub fn script_paths(content: &Path) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    if !content.is_dir() {
        return result;
    }
    collect_script_paths(content, &mut result);
    result.sort_by_key(|path| path.to_ascii_lowercase());
    result
}

fn collect_script_paths(directory: &Path, result: &mut Vec<String>) {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_script_paths(&path, result);
        } else if path.to_string_lossy().to_ascii_lowercase().ends_with(".ws")
            || path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"))
        {
            result.push(path.to_string_lossy().into_owned());
        }
    }
}

/// `BlobMergeCheckCache.Matches` for a saved source observation.
pub fn matches_saved_source(
    before: &SavedBlobMergeSource,
    source: &crate::blob_merge_workspace::BlobMergeSource,
) -> bool {
    if before.identity != source_identity(source)
        || !same_strings_ignore_case(&before.paths, &active_paths(source))
    {
        return false;
    }
    verify_inputs(&before.inputs).is_ok()
}

fn same_strings_ignore_case(left: &[String], right: &[String]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// `BlobMergeCheckCache.ReadInventory`: a missing file yields an empty
/// inventory and a malformed file yields the default snapshot.
pub fn read_inventory(path: &str) -> crate::merge_inventory::MergeInventorySnapshot {
    match fs::read(path) {
        Ok(bytes) => {
            crate::merge_inventory::MergeInventorySnapshot::from_xml(&bytes).unwrap_or_default()
        }
        Err(_) => crate::merge_inventory::MergeInventorySnapshot::default(),
    }
}

/// `BlobMergeCheckCache.ManagedInventoryFingerprint`.
pub fn managed_inventory_fingerprint(
    inventory: &crate::merge_inventory::MergeInventorySnapshot,
) -> String {
    inventory_hash(inventory, |merge| merge.is_blob_merge(), true)
}

/// `BlobMergeCheckCache.InventoryFingerprint`.
pub fn inventory_fingerprint(
    inventory: &crate::merge_inventory::MergeInventorySnapshot,
    scope: &MergeDependencyScope,
    outputs: &[String],
    mods: &str,
) -> String {
    let mut paths: HashSet<String> = scope
        .paths
        .iter()
        .chain(scope.files.iter().map(|file| &file.path))
        .map(|path| path.replace('\\', "/"))
        .map(|path| path.to_ascii_lowercase())
        .collect();
    for output in outputs {
        paths.insert(output.to_ascii_lowercase());
    }

    inventory_hash(
        inventory,
        |merge: &crate::merge_inventory::InventoryMerge| {
            if merge.kind() != crate::merge_inventory::InventoryMergeKind::Script {
                return false;
            }
            if paths.contains(&merge.relative_path.replace('\\', "/").to_ascii_lowercase()) {
                return true;
            }
            let managed = Path::new(mods)
                .join(&merge.merged_mod_name)
                .join("content")
                .join("scripts")
                .join(&merge.relative_path)
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase();
            paths.contains(&managed)
        },
        false,
    )
}

/// `BlobMergeCheckCache.InventoryHash`.
fn inventory_hash(
    inventory: &crate::merge_inventory::MergeInventorySnapshot,
    include: impl Fn(&crate::merge_inventory::InventoryMerge) -> bool,
    managed: bool,
) -> String {
    let mut merges: Vec<crate::merge_inventory::InventoryMerge> = inventory
        .merges
        .iter()
        .filter(|merge| include(merge))
        .cloned()
        .collect();
    merges.sort_by(|left, right| {
        left.merged_mod_name
            .to_ascii_lowercase()
            .cmp(&right.merged_mod_name.to_ascii_lowercase())
            .then_with(|| {
                left.relative_path
                    .to_ascii_lowercase()
                    .cmp(&right.relative_path.to_ascii_lowercase())
            })
    });

    let subset = crate::merge_inventory::MergeInventorySnapshot {
        merges,
        load_error: None,
        blob_merge_state_present: managed && inventory.blob_merge_state_present,
        blob_merge_state_xml: if managed {
            inventory.blob_merge_state_xml.clone()
        } else {
            None
        },
        root_xmlns: Vec::new(),
        change_flags: Default::default(),
    };
    subset
        .to_xml()
        .map(|bytes| hash_bytes(&bytes))
        .unwrap_or_default()
}

/// `BlobMergeCheckCache.ScopeSources`.
pub fn scope_sources(
    sources: &[crate::blob_merge_workspace::BlobMergeSource],
    snapshot: &[MergeInputFile],
    scope: &MergeDependencyScope,
) -> BTreeMap<String, SavedBlobMergeSource> {
    let mut result = BTreeMap::new();
    for source in sources {
        if !scope
            .mods
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&source.name))
        {
            continue;
        }

        let scripts_root = Path::new(&source.directory).join("content").join("scripts");
        let directory_prefix = format!(
            "{}/",
            source
                .directory
                .trim_end_matches('/')
                .trim_end_matches('\\')
                .replace('\\', "/")
        );
        let observed: Vec<&MergeInputFile> = snapshot
            .iter()
            .filter(|input| {
                input
                    .path
                    .replace('\\', "/")
                    .to_ascii_lowercase()
                    .starts_with(&directory_prefix.to_ascii_lowercase())
            })
            .collect();

        let blobs: Vec<MergeInputFile> = observed
            .iter()
            .filter(|input| input.path.to_ascii_lowercase().ends_with(".rsblob"))
            .map(|input| (*input).clone())
            .collect();

        let inputs = if !blobs.is_empty() {
            blobs
        } else {
            observed
                .iter()
                .filter(|input| {
                    let path = input.path.replace('\\', "/");
                    path.to_ascii_lowercase().starts_with(
                        &scripts_root
                            .to_string_lossy()
                            .replace('\\', "/")
                            .to_ascii_lowercase(),
                    ) && scope.files.iter().any(|file| {
                        file.mod_name.eq_ignore_ascii_case(&source.name)
                            && file
                                .path
                                .eq_ignore_ascii_case(&relative_from(&path, &scripts_root))
                    })
                })
                .map(|input| (*input).clone())
                .collect()
        };

        let paths = inputs.iter().map(|input| input.path.clone()).collect();
        result.insert(
            source.name.clone(),
            SavedBlobMergeSource {
                identity: source_identity(source),
                inputs,
                paths,
            },
        );
    }
    result
}

fn relative_from(path: &str, root: &Path) -> String {
    let root_text = root.to_string_lossy().replace('\\', "/");
    let normalized = path.replace('\\', "/");
    if normalized.len() > root_text.len()
        && normalized
            .to_ascii_lowercase()
            .starts_with(&root_text.to_ascii_lowercase())
    {
        normalized[root_text.len()..]
            .trim_start_matches('/')
            .to_owned()
    } else {
        normalized.clone()
    }
}

/// `BlobMergeCheckCache.Inspect`: look for both declarations and name
/// references in changed files. Either can affect an existing plan.
pub fn inspect_source(
    source: &crate::blob_merge_workspace::BlobMergeSource,
    paths: &[String],
) -> Option<(Vec<String>, Vec<String>, Vec<String>)> {
    let mut items: Vec<wscompiler_core::ast::Item> = Vec::new();
    let mut mentioned: HashSet<String> = HashSet::new();

    for path in paths {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(_) => return None,
        };

        if !source.blobs.is_empty() {
            let reference = match wscompiler_core::blob_references::read_bytes(&data, path.clone())
            {
                Ok(reference) => reference,
                Err(_) => return None,
            };
            items.extend(reference.items);

            let blob = wscompiler_core::ScriptBlob::from_bytes(&data, path.clone()).ok()?;
            for symbol in blob.names.iter().chain(
                wscompiler_core::blob_references::linked_symbols_bytes(&data, path.clone())
                    .iter()
                    .flatten(),
            ) {
                for word in identifier_words(symbol) {
                    mentioned.insert(word);
                }
            }
        } else {
            let text = wscompiler_core::text_decoding::decode(&data);
            match wscompiler_core::parser::Parser::parse_source(&text, true) {
                Ok(parsed) => items.extend(parsed),
                Err(_) => return None,
            }
            if let Ok(tokens) = wscompiler_core::lexer::tokenize(&text, true) {
                for token in tokens {
                    if token.kind == wscompiler_core::lexer::TokKind::Ident {
                        mentioned.insert(token.text);
                    }
                }
            }
        }
    }

    let relative = if source.blobs.is_empty() {
        paths
            .iter()
            .map(|path| {
                relative_from(
                    &path.replace('\\', "/"),
                    &Path::new(&source.directory).join("content").join("scripts"),
                )
            })
            .collect()
    } else {
        Vec::new()
    };

    Some((
        crate::merge_plan_cache::MergeDependencyScope::declared_names(items.iter()),
        mentioned.into_iter().collect(),
        relative,
    ))
}

/// The C# `Regex.Matches(symbol, "[\p{L}_][\p{L}\p{N}_]*")` scan.
fn identifier_words(symbol: &str) -> Vec<String> {
    let chars: Vec<char> = symbol.chars().collect();
    let mut result = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let starts = chars[index].is_alphabetic() || chars[index] == '_';
        if starts {
            let start = index;
            index += 1;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            result.push(chars[start..index].iter().collect());
        } else {
            index += 1;
        }
    }
    result
}

#[cfg(test)]
mod helper_tests {
    use super::*;
    use crate::blob_merge_preflight::{scope_fingerprint, settings_fingerprint};
    use crate::blob_merge_workspace::BlobMergeSource;
    use crate::load_order::ModLoadSetting;

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-checkcache-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn source(name: &str, directory: &str, blobs: &[&str]) -> BlobMergeSource {
        BlobMergeSource {
            name: name.to_owned(),
            directory: directory.to_owned(),
            is_mod_io: false,
            blobs: blobs.iter().map(|path| path.to_string()).collect(),
            is_existing_loose_merge: false,
            state_known: true,
        }
    }

    #[test]
    fn settings_fingerprints_are_ordered_and_scoped() {
        let first = ModLoadSetting {
            mod_name: "modA".to_owned(),
            priority: Some(1),
            is_enabled: Some(true),
            is_external: false,
            state_known: true,
            vk: None,
            origin: None,
            mod_io_id: 0,
        };
        let second = ModLoadSetting {
            mod_name: "modB".to_owned(),
            priority: Some(2),
            is_enabled: Some(false),
            is_external: false,
            state_known: true,
            vk: None,
            origin: None,
            mod_io_id: 0,
        };

        let forward = settings_fingerprint(&[first.clone(), second.clone()], true);
        let backward = settings_fingerprint(&[second.clone(), first.clone()], true);
        assert_eq!(forward, backward);
        assert!(forward.ends_with("True"));
        assert_ne!(
            forward,
            settings_fingerprint(&[first.clone(), second.clone()], false)
        );

        let scoped = scope_fingerprint(&[first, second], &["modA".to_owned()], true);
        assert!(scoped.contains("modA"));
        assert!(!scoped.contains("modB"));
    }

    #[test]
    fn source_identity_orders_blobs_and_reacts_to_changes() {
        let base = source(
            "modX",
            "/mods/modX",
            &["/mods/modX/b.rsblob", "/mods/modX/a.rsblob"],
        );
        let reordered = source(
            "modX",
            "/mods/modX",
            &["/mods/modX/a.rsblob", "/mods/modX/b.rsblob"],
        );
        assert_eq!(source_identity(&base), source_identity(&reordered));

        let changed = source("modX", "/mods/modX", &["/mods/modX/a.rsblob"]);
        assert_ne!(source_identity(&base), source_identity(&changed));

        let mut disabled = source("modX", "/mods/modX", &["/mods/modX/a.rsblob"]);
        disabled.state_known = false;
        assert_ne!(source_identity(&base), source_identity(&disabled));
    }

    #[test]
    fn inventory_fingerprints_react_to_relevant_merges() {
        let mut inventory = crate::merge_inventory::MergeInventorySnapshot::default();
        inventory
            .merges
            .push(crate::merge_inventory::InventoryMerge {
                relative_path: "game/actor.ws".to_owned(),
                bundle_name: None,
                merged_mod_name: "mod0000_MergedScripts".to_owned(),
                blob_merge_id: None,
                mods: Vec::new(),
            });
        inventory
            .merges
            .push(crate::merge_inventory::InventoryMerge {
                relative_path: "game/other.ws".to_owned(),
                bundle_name: None,
                merged_mod_name: "mod0000_MergedScripts".to_owned(),
                blob_merge_id: None,
                mods: Vec::new(),
            });

        let scope = MergeDependencyScope {
            mods: vec!["mod0000_MergedScripts".to_owned()],
            changed_names: Vec::new(),
            overlap_names: Vec::new(),
            used_names: Vec::new(),
            paths: vec!["game/actor.ws".to_owned()],
            files: Vec::new(),
            defined_symbols: None,
            used_symbols: None,
        };
        let with_actor = inventory_fingerprint(&inventory, &scope, &[], "/mods");
        let without = inventory_fingerprint(
            &crate::merge_inventory::MergeInventorySnapshot::default(),
            &scope,
            &[],
            "/mods",
        );
        assert_ne!(with_actor, without);

        // The other script merge is outside the scope and does not change the hash.
        let narrow = MergeDependencyScope {
            paths: Vec::new(),
            ..scope.clone()
        };
        assert_ne!(
            inventory_fingerprint(&inventory, &narrow, &[], "/mods"),
            with_actor
        );

        // Managed fingerprints only include blob merges.
        assert_eq!(
            managed_inventory_fingerprint(&inventory),
            managed_inventory_fingerprint(
                &crate::merge_inventory::MergeInventorySnapshot::default()
            )
        );
    }

    #[test]
    fn scope_sources_prefers_blobs_and_matches_scope_files() {
        let root = unique_root("sources");
        let directory = root.join("modY");
        let scripts = directory.join("content").join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        fs::write(scripts.join("file.ws"), b"class Y {}").unwrap();

        let loose = source("modY", &directory.to_string_lossy(), &[]);
        let mut scope = MergeDependencyScope {
            mods: vec!["modY".to_owned()],
            changed_names: Vec::new(),
            overlap_names: Vec::new(),
            used_names: Vec::new(),
            paths: Vec::new(),
            files: vec![MergeSourceFile {
                mod_name: "modY".to_owned(),
                path: "file.ws".to_owned(),
            }],
            defined_symbols: None,
            used_symbols: None,
        };
        let inputs = vec![MergeInputFile::new(
            scripts.join("file.ws").to_string_lossy(),
            "hash",
        )];
        let sources = scope_sources(&[loose], &inputs, &scope);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources["modY"].inputs.len(), 1);

        // A file outside the scope's file list is not observed.
        scope.files.clear();
        let empty = scope_sources(
            &[source("modY", &directory.to_string_lossy(), &[])],
            &inputs,
            &scope,
        );
        assert_eq!(empty["modY"].inputs.len(), 0);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inspect_source_reports_declarations_and_mentions() {
        let root = unique_root("inspect");
        let directory = root.join("modZ");
        let scripts = directory.join("content").join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        fs::write(scripts.join("file.ws"), b"class Zed extends CObject {}").unwrap();

        let declared = inspect_source(
            &source("modZ", &directory.to_string_lossy(), &[]),
            &[scripts.join("file.ws").to_string_lossy().into_owned()],
        )
        .unwrap();
        assert!(declared.0.iter().any(|name| name.contains("Zed")));
        assert!(declared.2.iter().any(|path| path == "file.ws"));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn script_paths_finds_scripts_and_precompiled_blobs() {
        let root = unique_root("paths");
        let content = root.join("content");
        fs::create_dir_all(&content).unwrap();
        fs::write(content.join("a.ws"), b"").unwrap();
        fs::create_dir_all(content.join("nested")).unwrap();
        fs::write(content.join("nested").join("precompiled.rsblob"), b"").unwrap();
        fs::write(content.join("ignored.txt"), b"").unwrap();

        let paths = script_paths(&content);
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().any(|path| path.ends_with("a.ws")));
        assert!(paths
            .iter()
            .any(|path| path.ends_with("precompiled.rsblob")));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn matches_saved_source_verifies_inputs() {
        let root = unique_root("match");
        let blob = root.join("a.rsblob");
        fs::write(&blob, b"blob").unwrap();

        let active = source("modW", &root.to_string_lossy(), &[blob.to_str().unwrap()]);
        let saved = SavedBlobMergeSource {
            identity: source_identity(&active),
            inputs: vec![MergeInputFile::new(
                blob.to_string_lossy(),
                crate::merge_build::hash_file(&blob).unwrap(),
            )],
            paths: active_paths(&active),
        };
        assert!(matches_saved_source(&saved, &active));

        // A changed identity or altered input hash invalidates the observation.
        fs::write(&blob, b"changed").unwrap();
        assert!(!matches_saved_source(&saved, &active));

        fs::remove_dir_all(&root).unwrap();
    }
}
