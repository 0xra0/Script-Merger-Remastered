//! Persistent saved execution plans and conservative invalidation.
//!
//! This ports the persistence/validation contract of
//! `BlobMerging/BlobMergePlanCache.cs`. The caller supplies the current scan
//! snapshot and semantic facts for changed sources; a cache hit is returned
//! only after hashes, settings, inventory scope, outputs and source relevance
//! have all been checked. Cache failures are misses, never merge failures.

use crate::merge_build::{hash_bytes, verify_inputs, MergeBuildError, MergeInputFile};
use crate::merge_plan::MergePlan;
use crate::merge_plan_cache::{CachedExecutionPlan, MergeDependencyScope, SavedBodyComparison};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAXIMUM_SAVED_PLAN_BYTES: usize = 128 * 1024 * 1024;
pub const MAXIMUM_SAVED_PLAN_FILES: usize = 64;
pub const MAXIMUM_SAVED_PLAN_DISK_BYTES: u64 = 32 * 1024 * 1024;

const CACHE_KIND: &str = "execution-plan";
const CACHE_SEMANTICS: &str = "ScriptMergerRemastered/rust/saved-execution-plan/v1";
static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(1);

/// One source snapshot used either by a saved dependency scope or by the
/// broader observed-source set. `paths` is the sorted active-path list from
/// the scan; `inputs` records the content hashes and moved-source read paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedPlanSource {
    pub identity: String,
    pub inputs: Vec<MergeInputFile>,
    pub paths: Vec<String>,
}

/// Selection-specific validation facts captured with a saved plan.
/// Output keys are relative to `mods_directory`, unlike the C# absolute-path
/// dictionary, so they can be safely resolved on the current platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedPlanScope {
    pub dependencies: MergeDependencyScope,
    pub settings_mods: Vec<String>,
    pub fingerprint: String,
    pub outputs: BTreeMap<String, bool>,
    pub placement_context: Option<String>,
    pub sources: BTreeMap<String, SavedPlanSource>,
    pub inventory: String,
}

/// Persistent equivalent of C# `SavedExecutionPlan`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedExecutionPlan {
    pub plan: MergePlan,
    pub scope: SavedPlanScope,
    pub observed_sources: BTreeMap<String, SavedPlanSource>,
    pub global_inputs: Vec<MergeInputFile>,
    pub inventory_hash: String,
    pub comparisons: Vec<SavedBodyComparison>,
    pub comparison_attempts: Vec<String>,
}

impl SavedExecutionPlan {
    pub fn cached_plan(&self) -> CachedExecutionPlan {
        CachedExecutionPlan {
            plan: self.plan.clone(),
            scope: self.scope.dependencies.clone(),
            comparisons: self.comparisons.clone(),
            comparison_attempts: self.comparison_attempts.clone(),
        }
    }

    /// Reject incomplete or internally inconsistent JSON before it can be
    /// used as a plan. This is deliberately stricter than deserialization.
    pub fn is_structurally_valid(&self) -> bool {
        self.global_inputs.iter().all(valid_input)
            && self.scope.fingerprint.len() == 64
            && self.scope.inventory.len() == 64
            && self.scope.outputs.keys().all(|path| !path.is_empty())
            && unique_case_insensitive_keys(&self.scope.sources)
            && self
                .scope
                .sources
                .iter()
                .all(|(name, source)| !name.is_empty() && valid_saved_source(source))
            && unique_case_insensitive_keys(&self.observed_sources)
            && self
                .observed_sources
                .iter()
                .all(|(name, source)| !name.is_empty() && valid_saved_source(source))
            && self.comparisons.iter().all(|comparison| {
                !comparison.key.is_empty()
                    && !comparison.mod_name.is_empty()
                    && !comparison.value.input.is_empty()
                    && !comparison.value.source.is_empty()
                    && !comparison.value.contract.is_empty()
            })
    }

    /// Verify every input embedded in this record before persisting it.
    /// A failed or stale input makes the cache write a harmless no-op.
    pub fn verify_saved_inputs(&self) -> Result<(), MergeBuildError> {
        verify_inputs(&self.global_inputs)?;
        for source in self.scope.sources.values() {
            verify_inputs(&source.inputs)?;
        }
        for source in self.observed_sources.values() {
            verify_inputs(&source.inputs)?;
        }
        Ok(())
    }

    /// Match the saved plan against the current scan. Changed unselected
    /// sources are allowed only when their inspected declarations, references
    /// and paths are disjoint from this plan's dependency scope.
    pub fn matches(&self, current: &PlanCacheValidationContext<'_>) -> bool {
        if !self.is_structurally_valid()
            || current
                .sources
                .iter()
                .any(|source| source.is_mod_io && !source.state_known)
            || self.global_inputs.len() != current.global_inputs.len()
            || self.scope.fingerprint != current.settings_fingerprint
        {
            return false;
        }

        if !same_input_snapshot(&self.global_inputs, current.global_inputs) {
            return false;
        }
        if verify_inputs(&self.global_inputs).is_err() {
            return false;
        }

        // C# checks the scoped inventory fingerprint when the inventory's
        // overall state hash changed. Unrelated inventory edits can therefore
        // leave a plan reusable.
        if self.inventory_hash != current.inventory_hash
            && self.scope.inventory != current.inventory_fingerprint
        {
            return false;
        }

        if self
            .scope
            .placement_context
            .as_deref()
            .is_some_and(|saved| Some(saved) != current.placement_context)
        {
            return false;
        }

        let mut current_by_name: HashMap<String, &CurrentPlanSource> = HashMap::new();
        for source in current.sources {
            if current_by_name
                .insert(case_key(&source.name), source)
                .is_some()
            {
                return false;
            }
        }

        // Validate all sources explicitly used by this plan's dependency scope.
        for (name, before) in &self.scope.sources {
            let Some(now) = current_by_name.get(&case_key(name)) else {
                return false;
            };
            if before.identity != now.identity
                || before.paths.iter().any(|path| {
                    !contains_case_insensitive(&now.paths, path)
                        && !before.inputs.iter().any(|input| {
                            ordinal_ignore_case_eq(&input.path, path) && input.read_path.is_some()
                        })
                })
                || verify_inputs(&before.inputs).is_err()
            {
                return false;
            }
        }

        // Every saved output path is resolved beneath the managed Mods root;
        // safe_path rejects traversal and symlink components before checking
        // whether the file/directory presence still matches.
        for (relative, expected_exists) in &self.scope.outputs {
            let Ok(path) = crate::merge_build::safe_path(current.mods_directory, relative) else {
                return false;
            };
            let exists = path.exists();
            if exists != *expected_exists {
                return false;
            }
        }

        for now in current.sources {
            let before = find_source(&self.observed_sources, &now.name);
            let unchanged = before.is_some_and(|before| {
                before.identity == now.identity
                    && same_paths(&before.paths, &now.paths)
                    && verify_inputs(&before.inputs).is_ok()
            });
            if unchanged {
                continue;
            }

            // `None` means the changed source could not be parsed/inspected.
            // The C# implementation treats unreadable changes as relevant.
            let Some(facts) = now.changed_facts.as_ref() else {
                return false;
            };
            if intersects_ordinal(&facts.mentioned, &self.scope.dependencies.changed_names)
                || intersects_ordinal(&facts.declared, &self.scope.dependencies.used_names)
                || intersects_ordinal(&facts.declared, &self.scope.dependencies.overlap_names)
                || intersects_case_insensitive(&facts.paths, &self.scope.dependencies.paths)
            {
                return false;
            }
        }

        true
    }
}

fn valid_input(input: &MergeInputFile) -> bool {
    !input.path.is_empty()
        && (input.sha256.is_empty() || is_sha256_hex(&input.sha256))
        && input
            .suppressed_path
            .as_ref()
            .map_or(true, |value| !value.is_empty())
        && input
            .read_path
            .as_ref()
            .map_or(true, |value| !value.is_empty())
}

fn valid_saved_source(source: &SavedPlanSource) -> bool {
    !source.identity.is_empty()
        && source.inputs.iter().all(valid_input)
        && source.paths.iter().all(|path| !path.is_empty())
}

fn unique_case_insensitive_keys<T>(values: &BTreeMap<String, T>) -> bool {
    let mut seen = HashSet::with_capacity(values.len());
    values.keys().all(|key| seen.insert(case_key(key)))
}

fn same_input_snapshot(saved: &[MergeInputFile], current: &[MergeInputFile]) -> bool {
    let current_by_path: HashMap<String, &MergeInputFile> = current
        .iter()
        .map(|input| (case_key(&input.path), input))
        .collect();
    saved.iter().all(|input| {
        current_by_path
            .get(&case_key(&input.path))
            .is_some_and(|now| now.sha256 == input.sha256)
    })
}

fn same_paths(left: &[String], right: &[String]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| ordinal_ignore_case_eq(left, right))
}

fn find_source<'a>(
    sources: &'a BTreeMap<String, SavedPlanSource>,
    name: &str,
) -> Option<&'a SavedPlanSource> {
    sources
        .iter()
        .find(|(key, _)| ordinal_ignore_case_eq(key, name))
        .map(|(_, value)| value)
}

fn contains_case_insensitive(values: &[String], target: &str) -> bool {
    values
        .iter()
        .any(|value| ordinal_ignore_case_eq(value, target))
}

fn intersects_ordinal(left: &[String], right: &[String]) -> bool {
    let right: std::collections::HashSet<&str> = right.iter().map(String::as_str).collect();
    left.iter().any(|value| right.contains(value.as_str()))
}

fn intersects_case_insensitive(left: &[String], right: &[String]) -> bool {
    left.iter().any(|left| {
        right
            .iter()
            .any(|right| ordinal_ignore_case_eq(left, right))
    })
}

fn case_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(value), None) => value,
                _ => character,
            }
        })
        .collect()
}

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    case_key(left) == case_key(right)
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Current source facts supplied by the scanner. `changed_facts` must describe
/// only files changed since the saved observation; `None` is fail-closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentPlanSource {
    pub name: String,
    pub identity: String,
    pub paths: Vec<String>,
    pub is_mod_io: bool,
    pub state_known: bool,
    pub changed_facts: Option<ChangedSourceFacts>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangedSourceFacts {
    pub declared: Vec<String>,
    pub mentioned: Vec<String>,
    pub paths: Vec<String>,
}

/// Facts from the current scan required to validate one saved execution plan.
/// Inventory fingerprints are already scoped by the caller to this plan's
/// dependencies and output paths, matching `BlobMergeCheckCache`.
pub struct PlanCacheValidationContext<'a> {
    pub global_inputs: &'a [MergeInputFile],
    pub settings_fingerprint: &'a str,
    pub inventory_hash: &'a str,
    pub inventory_fingerprint: &'a str,
    pub placement_context: Option<&'a str>,
    pub mods_directory: &'a Path,
    pub sources: &'a [CurrentPlanSource],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PersistentPlanCacheStats {
    pub hits: u64,
    pub writes: u64,
    pub misses: u64,
    pub corruptions: u64,
    pub pruned_files: u64,
}

/// Disk cache for serialized `SavedExecutionPlan` values. Files contain a
/// 32-byte SHA-256 followed by a GZip-compressed JSON payload, as in the C#
/// `BlobMergeArtifacts` store. Every read is validated against the live scan.
pub struct PersistentExecutionPlanCache {
    directory: PathBuf,
    engine_fingerprint: String,
    stats: PersistentPlanCacheStats,
}

impl PersistentExecutionPlanCache {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self::with_engine_fingerprint(directory, &hash_bytes(CACHE_SEMANTICS.as_bytes()))
    }

    pub fn for_application_storage(application_storage: impl AsRef<Path>) -> Self {
        Self::new(application_storage.as_ref().join("Cache").join("Artifacts"))
    }

    pub fn with_engine_fingerprint(directory: impl Into<PathBuf>, fingerprint: &str) -> Self {
        let engine_fingerprint = if is_sha256_hex(fingerprint) {
            fingerprint.to_ascii_uppercase()
        } else {
            hash_bytes(fingerprint.as_bytes())
        };
        Self {
            directory: directory.into(),
            engine_fingerprint,
            stats: PersistentPlanCacheStats::default(),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn engine_fingerprint(&self) -> &str {
        &self.engine_fingerprint
    }

    pub fn stats(&self) -> PersistentPlanCacheStats {
        self.stats
    }

    pub fn read(
        &mut self,
        identity: &str,
        current: &PlanCacheValidationContext<'_>,
    ) -> Option<SavedExecutionPlan> {
        let path = self.file_path(identity);
        let payload = match read_compressed_payload(&path) {
            Ok(Some(payload)) => payload,
            Ok(None) => {
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };
        let saved: SavedExecutionPlan = match serde_json::from_slice(&payload) {
            Ok(saved) => saved,
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };
        if !saved.matches(current) {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        }
        self.stats.hits = self.stats.hits.saturating_add(1);
        Some(saved)
    }

    /// Read a saved plan without validation so callers can compute the
    /// per-source change facts the C# `Matches` derives internally, then
    /// validate through `read`.
    pub fn read_unvalidated(&mut self, identity: &str) -> Option<SavedExecutionPlan> {
        let path = self.file_path(identity);
        let payload = match read_compressed_payload(&path) {
            Ok(Some(payload)) => payload,
            _ => {
                self.stats.misses = self.stats.misses.saturating_add(1);
                return None;
            }
        };
        match serde_json::from_slice(&payload) {
            Ok(saved) => Some(saved),
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.stats.misses = self.stats.misses.saturating_add(1);
                None
            }
        }
    }

    /// Persist only a structurally valid plan whose source hashes still match.
    /// All failures are reported as `false`; callers continue with the in-memory plan.
    pub fn write(&mut self, identity: &str, saved: &SavedExecutionPlan) -> bool {
        if !saved.is_structurally_valid() || saved.verify_saved_inputs().is_err() {
            return false;
        }
        let Ok(payload) = serde_json::to_vec(saved) else {
            return false;
        };
        if payload.len() > MAXIMUM_SAVED_PLAN_BYTES {
            return false;
        }

        let path = self.file_path(identity);
        let temporary = self.temporary_path(&path);
        let result = (|| -> io::Result<()> {
            fs::create_dir_all(&self.directory)?;
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            let mut output = file;
            output.write_all(&Sha256::digest(&payload))?;
            let mut encoder = GzEncoder::new(output, Compression::fast());
            encoder.write_all(&payload)?;
            let output = encoder.finish()?;
            output.sync_all()?;
            drop(output);
            #[cfg(windows)]
            if path.exists() {
                fs::remove_file(&path)?;
            }
            fs::rename(&temporary, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
            return false;
        }

        self.stats.writes = self.stats.writes.saturating_add(1);
        self.prune();
        true
    }

    pub fn remove(&mut self, identity: &str) -> bool {
        let path = self.file_path(identity);
        fs::remove_file(path).is_ok()
    }

    pub fn clear(&mut self) {
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.starts_with(&format!("{}-", self.engine_fingerprint)))
            {
                let _ = fs::remove_file(path);
            }
        }
    }

    pub fn prune(&mut self) {
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        let prefix = format!("{}-", self.engine_fingerprint);
        let mut files = Vec::<(PathBuf, u64, SystemTime)>::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if !name.starts_with(&prefix) || !name.ends_with(".cache.gz") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            files.push((
                path,
                metadata.len(),
                metadata.modified().unwrap_or(UNIX_EPOCH),
            ));
        }
        files.sort_by(|left, right| right.2.cmp(&left.2));
        let mut total = 0_u64;
        for (index, (path, size, _)) in files.into_iter().enumerate() {
            total = total.saturating_add(size);
            if index >= MAXIMUM_SAVED_PLAN_FILES || total > MAXIMUM_SAVED_PLAN_DISK_BYTES {
                if fs::remove_file(path).is_ok() {
                    self.stats.pruned_files = self.stats.pruned_files.saturating_add(1);
                }
            }
        }
    }

    fn file_path(&self, identity: &str) -> PathBuf {
        let mut key = Vec::with_capacity(CACHE_KIND.len() + identity.len() + 1);
        key.extend_from_slice(CACHE_KIND.as_bytes());
        key.push(b'\n');
        key.extend_from_slice(identity.as_bytes());
        self.directory.join(format!(
            "{}-{}.cache.gz",
            self.engine_fingerprint,
            hash_bytes(&key)
        ))
    }

    fn temporary_path(&self, path: &Path) -> PathBuf {
        let sequence = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut temporary = path.as_os_str().to_os_string();
        temporary.push(format!(
            ".{}-{timestamp}-{sequence}.tmp",
            std::process::id()
        ));
        PathBuf::from(temporary)
    }
}

fn read_compressed_payload(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut input = match File::open(path) {
        Ok(input) => input,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut expected = [0_u8; 32];
    input.read_exact(&mut expected)?;
    let mut decoder = GzDecoder::new(input);
    let mut payload = Vec::new();
    std::io::Read::by_ref(&mut decoder)
        .take((MAXIMUM_SAVED_PLAN_BYTES + 1) as u64)
        .read_to_end(&mut payload)?;
    if payload.len() > MAXIMUM_SAVED_PLAN_BYTES || Sha256::digest(&payload)[..] != expected[..] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Saved plan cache checksum or size is invalid.",
        ));
    }
    Ok(Some(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_merging::MergeBodyComparison;
    use crate::merge_plan::{MergeChoice, PlannedFile};
    use std::time::{SystemTime, UNIX_EPOCH};
    use wscompiler_core::ast::{EnumDecl, Expr, ExprKind, Item};

    fn temporary_directory(label: &str) -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "smr-plan-cache-{label}-{}-{id}",
            std::process::id()
        ))
    }

    fn plan() -> MergePlan {
        MergePlan {
            files: vec![PlannedFile {
                path: "scripts/example.ws".into(),
                items: vec![Item::EnumItem(EnumDecl {
                    name: "EExample".into(),
                    members: vec![("First".into(), Some(0)), ("Second".into(), None)],
                    lines: vec![1, 2],
                })],
                compile: false,
                owners: vec!["modA".into()],
            }],
            ..Default::default()
        }
    }

    fn saved() -> SavedExecutionPlan {
        SavedExecutionPlan {
            plan: plan(),
            scope: SavedPlanScope {
                dependencies: MergeDependencyScope {
                    mods: vec!["modA".into()],
                    changed_names: vec!["Changed".into()],
                    overlap_names: vec!["Overlap".into()],
                    used_names: vec!["Used".into()],
                    paths: vec!["scripts/related.ws".into()],
                    defined_symbols: Some(vec!["type:EExample".into()]),
                    used_symbols: Some(vec!["type:Vanilla".into()]),
                    ..Default::default()
                },
                settings_mods: vec!["modA".into()],
                fingerprint: "A".repeat(64),
                outputs: BTreeMap::new(),
                placement_context: Some("placement-v1".into()),
                sources: BTreeMap::new(),
                inventory: "B".repeat(64),
            },
            observed_sources: BTreeMap::new(),
            global_inputs: Vec::new(),
            inventory_hash: "inventory-state-1".into(),
            comparisons: vec![SavedBodyComparison {
                key: "type:C/method:Run".into(),
                mod_name: "modA".into(),
                value: MergeBodyComparison {
                    input: "original".into(),
                    source: "function Run() {}".into(),
                    contract: "void()".into(),
                },
            }],
            comparison_attempts: vec!["attempt-1".into()],
        }
    }

    fn context<'a>(
        saved: &'a SavedExecutionPlan,
        sources: &'a [CurrentPlanSource],
        mods_directory: &'a Path,
    ) -> PlanCacheValidationContext<'a> {
        PlanCacheValidationContext {
            global_inputs: &saved.global_inputs,
            settings_fingerprint: &saved.scope.fingerprint,
            inventory_hash: &saved.inventory_hash,
            inventory_fingerprint: &saved.scope.inventory,
            placement_context: saved.scope.placement_context.as_deref(),
            mods_directory,
            sources,
        }
    }

    #[test]
    fn saved_execution_plan_round_trips_plan_ast_and_comparison_state() {
        let original = saved();
        let bytes = serde_json::to_vec(&original).unwrap();
        let restored: SavedExecutionPlan = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, original);
        assert_eq!(restored.plan.files[0].items, original.plan.files[0].items);
        assert_eq!(restored.comparisons, original.comparisons);
    }

    #[test]
    fn validated_disk_cache_round_trips_and_hits() {
        let directory = temporary_directory("roundtrip");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        let original = saved();
        assert!(cache.write("identity-1", &original));
        let context = context(&original, &[], &directory);
        let restored = cache.read("identity-1", &context).unwrap();
        assert_eq!(restored, original);
        assert_eq!(cache.stats().hits, 1);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn cache_rejects_a_changed_settings_fingerprint() {
        let original = saved();
        let directory = temporary_directory("settings");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-2", &original));
        let mut current = context(&original, &[], &directory);
        current.settings_fingerprint = "C";
        assert!(cache.read("identity-2", &current).is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn cache_allows_unrelated_inventory_change_but_rejects_scoped_change() {
        let original = saved();
        let directory = temporary_directory("inventory");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-3", &original));

        let mut unrelated = context(&original, &[], &directory);
        unrelated.inventory_hash = "inventory-state-2";
        assert!(cache.read("identity-3", &unrelated).is_some());

        let changed_fingerprint = "D".repeat(64);
        let mut relevant = context(&original, &[], &directory);
        relevant.inventory_hash = "inventory-state-3";
        relevant.inventory_fingerprint = &changed_fingerprint;
        assert!(cache.read("identity-3", &relevant).is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn unrelated_changed_source_is_reusable_but_relevant_change_is_not() {
        let mut original = saved();
        original.observed_sources.insert(
            "modB".into(),
            SavedPlanSource {
                identity: "source-before".into(),
                inputs: Vec::new(),
                paths: vec!["unrelated.ws".into()],
            },
        );
        let directory = temporary_directory("changed-source");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-4", &original));
        let unrelated = [CurrentPlanSource {
            name: "modB".into(),
            identity: "source-after".into(),
            paths: vec!["unrelated.ws".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: Some(ChangedSourceFacts {
                declared: vec!["Other".into()],
                mentioned: vec!["Other".into()],
                paths: vec!["other.ws".into()],
            }),
        }];
        let current = context(&original, &unrelated, &directory);
        assert!(cache.read("identity-4", &current).is_some());

        let relevant = [CurrentPlanSource {
            changed_facts: Some(ChangedSourceFacts {
                declared: vec!["Used".into()],
                mentioned: Vec::new(),
                paths: Vec::new(),
            }),
            ..unrelated[0].clone()
        }];
        let current = context(&original, &relevant, &directory);
        assert!(cache.read("identity-4", &current).is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn unreadable_changed_source_and_unknown_modio_state_fail_closed() {
        let mut original = saved();
        original.observed_sources.insert(
            "modB".into(),
            SavedPlanSource {
                identity: "source-before".into(),
                inputs: Vec::new(),
                paths: vec!["unrelated.ws".into()],
            },
        );
        let directory = temporary_directory("fail-closed");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-5", &original));
        let changed = [CurrentPlanSource {
            name: "modB".into(),
            identity: "source-after".into(),
            paths: vec!["unrelated.ws".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: None,
        }];
        assert!(cache
            .read("identity-5", &context(&original, &changed, &directory))
            .is_none());
        let unknown = [CurrentPlanSource {
            is_mod_io: true,
            state_known: false,
            changed_facts: Some(ChangedSourceFacts::default()),
            ..changed[0].clone()
        }];
        assert!(cache
            .read("identity-5", &context(&original, &unknown, &directory))
            .is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn cache_rejects_changed_placement_context() {
        let original = saved();
        let directory = temporary_directory("placement");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-6", &original));
        let mut current = context(&original, &[], &directory);
        current.placement_context = Some("placement-v2");
        assert!(cache.read("identity-6", &current).is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn invalid_or_corrupt_payload_is_a_cache_miss() {
        let directory = temporary_directory("corrupt");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        let original = saved();
        assert!(cache.write("identity-7", &original));
        let path = cache.file_path("identity-7");
        fs::write(path, b"not a cache").unwrap();
        assert!(cache
            .read("identity-7", &context(&original, &[], &directory))
            .is_none());
        assert_eq!(cache.stats().corruptions, 1);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn saved_plan_restores_the_existing_in_memory_cache_shape() {
        let original = saved();
        let restored = original.cached_plan();
        assert_eq!(restored.plan, original.plan);
        assert_eq!(restored.scope, original.scope.dependencies);
        assert_eq!(restored.comparisons.len(), 1);
        assert_eq!(restored.comparison_attempts, vec!["attempt-1"]);
    }

    #[test]
    fn changed_global_input_hash_invalidates_saved_plan() {
        let directory = temporary_directory("global-input");
        fs::create_dir_all(&directory).unwrap();
        let input_path = directory.join("load-order.json");
        fs::write(&input_path, b"before").unwrap();
        let mut original = saved();
        original.global_inputs.push(MergeInputFile::new(
            input_path.to_string_lossy(),
            crate::merge_build::hash_file(&input_path).unwrap(),
        ));
        let mut cache = PersistentExecutionPlanCache::new(directory.join("cache"));
        assert!(cache.write("identity-8", &original));
        fs::write(&input_path, b"after").unwrap();
        let current = context(&original, &[], &directory);
        assert!(cache.read("identity-8", &current).is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn changed_managed_output_presence_invalidates_saved_plan() {
        let directory = temporary_directory("output");
        fs::create_dir_all(&directory).unwrap();
        let mut original = saved();
        original
            .scope
            .outputs
            .insert("merged/content/scripts/out.ws".into(), false);
        let mut cache = PersistentExecutionPlanCache::new(directory.join("cache"));
        assert!(cache.write("identity-9", &original));
        let current = context(&original, &[], &directory);
        assert!(cache.read("identity-9", &current).is_some());
        let output = directory.join("merged/content/scripts/out.ws");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, b"unexpected").unwrap();
        assert!(cache.read("identity-9", &current).is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn dependency_scope_source_identity_must_still_match() {
        let directory = temporary_directory("scope-source");
        let mut original = saved();
        original.scope.sources.insert(
            "modA".into(),
            SavedPlanSource {
                identity: "before".into(),
                inputs: Vec::new(),
                paths: vec!["a.ws".into()],
            },
        );
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-10", &original));
        let sources = [CurrentPlanSource {
            name: "modA".into(),
            identity: "after".into(),
            paths: vec!["a.ws".into()],
            is_mod_io: false,
            state_known: true,
            changed_facts: Some(ChangedSourceFacts::default()),
        }];
        assert!(cache
            .read("identity-10", &context(&original, &sources, &directory))
            .is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn ast_named_floats_round_trip_as_system_text_json_literals() {
        let expression = Expr {
            kind: ExprKind::FloatLit {
                value: f32::NAN,
                text: "NaN".into(),
            },
            line: 1,
        };
        let json = serde_json::to_string(&expression).unwrap();
        assert!(json.contains("\"NaN\""));
        let restored: Expr = serde_json::from_str(&json).unwrap();
        match restored.kind {
            ExprKind::FloatLit { value, .. } => assert!(value.is_nan()),
            _ => panic!("expected float expression"),
        }
    }

    #[test]
    fn duplicate_current_source_names_fail_closed() {
        let original = saved();
        let directory = temporary_directory("duplicate-sources");
        let mut cache = PersistentExecutionPlanCache::new(&directory);
        assert!(cache.write("identity-11", &original));
        let sources = [
            CurrentPlanSource {
                name: "modA".into(),
                identity: "first".into(),
                paths: Vec::new(),
                is_mod_io: false,
                state_known: true,
                changed_facts: Some(ChangedSourceFacts::default()),
            },
            CurrentPlanSource {
                name: "MODA".into(),
                identity: "second".into(),
                paths: Vec::new(),
                is_mod_io: false,
                state_known: true,
                changed_facts: Some(ChangedSourceFacts::default()),
            },
        ];
        assert!(cache
            .read("identity-11", &context(&original, &sources, &directory))
            .is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn choices_remain_serializable_with_pascal_case_contract() {
        let choice = MergeChoice {
            option: "modA".into(),
            edited_source: Some("function Test() {}".into()),
        };
        let json = serde_json::to_string(&choice).unwrap();
        assert!(json.contains("\"Option\""));
        assert!(json.contains("\"EditedSource\""));
    }
}
