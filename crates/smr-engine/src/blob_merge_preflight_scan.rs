//! `BlobMerging/BlobMergePreflight.cs` — the scan orchestrator that checks
//! whether scan selections can merge before the user starts a merge.
//!
//! One instance serves the scan, shares previous results and recovers
//! additional blobs only when needed. The C# class uses concurrent
//! dictionaries, lazy values, a preparation lock and parallel file checks; the
//! Rust engine is single threaded and uses plain maps with case-insensitive
//! helpers (a documented platform difference that preserves the same
//! observable results in deterministic order).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::blob_conflict_selection::{
    BlobConflictCategory, BlobConflictFile, BlobConflictSelection, LinkedBlobMergeGroup,
};
use crate::blob_merge_check_cache::{
    self, active_paths, inventory_fingerprint, managed_inventory_fingerprint,
    placement_fingerprint, scope_sources, source_identity,
};
use crate::blob_merge_check_cache::{
    BlobMergeReadiness, DeferredText, SavedBlobMergeChecks, SavedBlobMergeScope,
};
use crate::blob_merge_workspace::BlobMergeSource;
use crate::load_order::{compare_runtime_order, ModLoadSetting};
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_inventory::MergeInventorySnapshot;
use crate::merge_plan::MergePlan;

pub type BlobMergeSourceList = Vec<BlobMergeSource>;

fn fold<S: AsRef<str>>(value: S) -> String {
    let value = value.as_ref();
    value.to_ascii_lowercase()
}

fn map_get<'a, V>(map: &'a HashMap<String, V>, key: &str) -> Option<&'a V> {
    if let Some(value) = map.get(key) {
        return Some(value);
    }
    let folded = fold(key);
    map.iter()
        .find(|(existing, _)| fold(existing) == folded)
        .map(|(_, value)| value)
}

fn map_insert<V>(map: &mut HashMap<String, V>, key: &str, value: V) {
    let folded = fold(key);
    let stale: Vec<String> = map
        .keys()
        .filter(|existing| fold(existing) == folded)
        .cloned()
        .collect();
    for existing in stale {
        map.remove(&existing);
    }
    map.insert(key.to_owned(), value);
}

fn map_remove<V>(map: &mut HashMap<String, V>, key: &str) -> Option<V> {
    let folded = fold(key);
    let stale: Vec<String> = map
        .keys()
        .filter(|existing| fold(existing) == folded)
        .cloned()
        .collect();
    let mut removed = None;
    for existing in stale {
        removed = map.remove(&existing);
    }
    removed
}

/// `BlobMergePreflight` state for one scan.
pub struct BlobMergePreflightScan {
    pub vanilla_directory: String,
    pub files: Vec<BlobConflictFile>,
    recovery_failures: HashMap<String, DeferredText>,
    results: HashMap<String, BlobMergeReadiness>,
    result_scopes: HashMap<String, SavedBlobMergeScope>,
    groups: HashMap<String, Vec<String>>,
    linked_groups: HashMap<String, LinkedBlobMergeGroup>,
    output_checks: HashMap<String, bool>,
    loaded: Option<LoadedBlobMerge>,
    invalidated: bool,
    recovered: HashSet<String>,
    settings: Vec<ModLoadSetting>,
    fingerprint: String,
    failure: Option<String>,
    order_known: bool,
    inventory: MergeInventorySnapshot,
    mods_folder: String,
    plan_count: usize,
    evaluation: std::time::Duration,
    input_identity: String,
    inventory_hash: String,
    cache: Option<crate::blob_merge_check_cache::BlobMergeCheckCache>,
    saved: Option<SavedBlobMergeChecks>,
    source_inputs: BlobMergeSourceList,
    pending_save: bool,
    preparing: bool,
    planning_started: Option<Box<dyn Fn()>>,
    report_progress: Option<Box<dyn Fn(&str, &str)>>,
    planning_reported: bool,
    loose_mod: String,
    inventory_path: String,
    mods_identity: String,
    vanilla_identity: String,
    settings_identity: String,
    loaded_from_disk: bool,
    recovery_load_count: usize,
    recovery_candidate_count: usize,
    conflict_candidate_count: usize,
    preparation_seconds: f64,
    planning_seconds: f64,
    reused: bool,
}

/// The `Scan` inputs shared by fresh scans and reuse.
pub struct ScanInputs<'a> {
    pub mods: &'a str,
    pub vanilla: &'a str,
    pub settings_path: &'a str,
    pub sources: &'a [BlobMergeSource],
    pub settings: &'a [ModLoadSetting],
    pub order_known: bool,
    pub inventory_path: &'a str,
    pub loose_mod: &'a str,
    pub cache_directory: Option<&'a str>,
}

fn identity_json(inputs: &ScanInputs<'_>) -> String {
    serde_json::json!({
        "Mods": inputs.mods,
        "Vanilla": inputs.vanilla,
        "Settings": inputs.settings_path,
        "Inventory": inputs.inventory_path,
        "looseMod": inputs.loose_mod,
    })
    .to_string()
}

fn trim_ending_directory_separator(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        path.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_directory(path: &str) -> bool {
    Path::new(path).is_dir()
}

/// `BlobMergeWorkspace.IsInspectionFailure` over message text.
pub fn is_inspection_error(message: &str) -> bool {
    message.contains("No such file or directory")
        || message.contains("Access is denied")
        || message.contains("Permission denied")
        || message.contains("invalid data")
        || message.contains("unexpected end of file")
        || message.contains("stream did not contain valid UTF-8")
        || message.contains("is not valid UTF-8")
}

fn conflict_files(files: &[BlobConflictFile]) -> Vec<BlobConflictFile> {
    files
        .iter()
        .filter(|file| {
            file.category == BlobConflictCategory::PrecompiledScript
                && file
                    .sources
                    .iter()
                    .any(|source| source.has_precompiled_script_definition)
        })
        .cloned()
        .collect()
}

fn read_inventory_bytes(scan: &mut BlobMergePreflightScan) {
    match std::fs::read(&scan.inventory_path) {
        Ok(data) => {
            scan.inventory = MergeInventorySnapshot::from_xml(&data).unwrap_or_default();
            scan.inventory_hash = crate::merge_build::hash_bytes(&data);
        }
        Err(error) => {
            scan.inventory = MergeInventorySnapshot::default();
            scan.inventory_hash = String::new();
            if Path::new(&scan.inventory_path).exists() && is_inspection_error(&error.to_string()) {
                scan.failure = Some(error.to_string());
            }
        }
    }
}

fn candidate_names(scan: &BlobMergePreflightScan) -> Vec<String> {
    let unresolved: Vec<BlobConflictFile> = scan
        .files
        .iter()
        .filter(|file| {
            !scan.inventory.has_resolved_conflict(
                &file.relative_path,
                &file.enabled_sources,
                &scan.settings,
                &scan.mods_folder,
            )
        })
        .cloned()
        .collect();
    BlobConflictSelection::sources(&unresolved)
}

/// `BlobMergePreflight.Scan`'s load delegate.
fn run_load(
    scan: &mut BlobMergePreflightScan,
    names: &HashSet<String>,
) -> Result<LoadedBlobMerge, crate::blob_merge_workspace::BlobMergeWorkspaceError> {
    report_planning(scan);
    scan.recovery_load_count += 1;

    let settings = if scan.fingerprint.is_empty() {
        scan.settings.clone()
    } else {
        scan.settings.clone()
    };
    let progress = scan.report_progress.take();
    let recovered_failures: std::sync::Mutex<HashMap<String, DeferredText>> =
        std::sync::Mutex::new(HashMap::new());
    let result = crate::blob_merge_workspace::load(
        &scan.mods_folder,
        &scan.vanilla_directory,
        &scan.settings_identity,
        &scan.source_inputs,
        &settings,
        names,
        Some(&scan.inventory_path),
        Some(&scan.loose_mod),
        None,
        None,
        None,
        Some(&|name: &str, reason: &str| {
            let _ = recovered_failures
                .lock()
                .expect("recovery-failure map")
                .insert(fold(name), DeferredText::new(reason));
        }),
        progress.as_deref(),
        None,
        false,
    );
    scan.report_progress = progress;
    for (key, value) in recovered_failures
        .into_inner()
        .expect("recovery-failure map")
    {
        scan.recovery_failures.insert(key, value);
    }
    result
}

fn report_planning(scan: &mut BlobMergePreflightScan) {
    if !scan.planning_reported {
        scan.planning_reported = true;
        if let Some(callback) = scan.planning_started.as_ref() {
            callback();
        }
    }
}

impl BlobMergePreflightScan {
    pub fn group_for(&self, file: &BlobConflictFile) -> Option<&LinkedBlobMergeGroup> {
        self.linked_groups.get(&file.relative_path)
    }

    pub fn loaded_from_disk(&self) -> bool {
        self.loaded_from_disk
    }

    pub fn recovery_load_count(&self) -> usize {
        self.recovery_load_count
    }

    pub fn cache_path(&self) -> Option<&Path> {
        self.cache.as_ref().map(|cache| cache.file_path())
    }

    pub fn plan_count(&self) -> usize {
        self.plan_count
    }

    pub fn recovery_candidate_count(&self) -> usize {
        self.recovery_candidate_count
    }

    pub fn conflict_candidate_count(&self) -> usize {
        self.conflict_candidate_count
    }

    pub fn preparation_seconds(&self) -> f64 {
        self.preparation_seconds
    }

    pub fn planning_seconds(&self) -> f64 {
        self.planning_seconds
    }

    pub fn plan_evaluation_seconds(&self) -> f64 {
        self.evaluation.as_secs_f64()
    }

    pub fn reused(&self) -> bool {
        self.reused
    }

    /// `BlobMergePreflight.Invalidate`.
    pub fn invalidate(&mut self) {
        self.invalidated = true;
        self.loaded = None;
        self.results.clear();
        self.linked_groups.clear();
    }
}

/// `BlobMergePreflight.Scan`.
pub fn scan(
    files: &[BlobConflictFile],
    inputs: ScanInputs<'_>,
    previous: Option<BlobMergePreflightScan>,
    planning_started: Option<Box<dyn Fn()>>,
    progress: Option<Box<dyn Fn(&str, &str)>>,
) -> Box<BlobMergePreflightScan> {
    let current_files = conflict_files(files);

    if let Some(mut prior) = previous {
        if can_reuse(&prior, &inputs) {
            prior.files = current_files;
            prior.planning_started = planning_started;
            prior.report_progress = progress;
            prior.planning_reported = false;

            let started = Instant::now();
            refresh(&mut prior, inputs.settings, inputs.order_known, true);
            prior.planning_seconds = started.elapsed().as_secs_f64();
            prior.planning_started = None;
            prior.report_progress = None;
            prune_inspection_sources(&prior);
            prior.reused = true;
            prior.preparation_seconds = 0.0;
            return Box::new(prior);
        }
    }

    let mut scan = Box::new(BlobMergePreflightScan {
        vanilla_directory: inputs.vanilla.to_owned(),
        files: current_files,
        recovery_failures: HashMap::new(),
        results: HashMap::new(),
        result_scopes: HashMap::new(),
        groups: HashMap::new(),
        linked_groups: HashMap::new(),
        output_checks: HashMap::new(),
        loaded: None,
        invalidated: false,
        recovered: HashSet::new(),
        settings: Vec::new(),
        fingerprint: String::new(),
        failure: None,
        order_known: false,
        inventory: MergeInventorySnapshot::default(),
        mods_folder: inputs.mods.to_owned(),
        plan_count: 0,
        evaluation: std::time::Duration::ZERO,
        input_identity: identity_json(&inputs),
        inventory_hash: String::new(),
        cache: None,
        saved: None,
        source_inputs: inputs.sources.to_vec(),
        pending_save: false,
        preparing: false,
        planning_started,
        report_progress: progress,
        planning_reported: false,
        loose_mod: inputs.loose_mod.to_owned(),
        inventory_path: inputs.inventory_path.to_owned(),
        mods_identity: inputs.mods.to_owned(),
        vanilla_identity: inputs.vanilla.to_owned(),
        settings_identity: inputs.settings_path.to_owned(),
        loaded_from_disk: false,
        recovery_load_count: 0,
        recovery_candidate_count: 0,
        conflict_candidate_count: 0,
        preparation_seconds: 0.0,
        planning_seconds: 0.0,
        reused: false,
    });
    scan.cache = Some(crate::blob_merge_check_cache::BlobMergeCheckCache::new(
        inputs
            .cache_directory
            .map(PathBuf::from)
            .unwrap_or_else(default_cache_directory),
        inputs.mods,
        inputs.inventory_path,
        &crate::blob_merge_check_cache::engine_fingerprint(),
    ));

    read_inventory_bytes(&mut scan);

    let selected = candidate_names(&scan);
    scan.recovery_candidate_count = selected.len();
    scan.conflict_candidate_count = selected.len();

    let preparation_timer = Instant::now();

    if scan.failure.is_none() && inputs.order_known {
        let context = validation_context(&scan, &inputs);
        scan.saved = scan
            .cache
            .as_mut()
            .and_then(|cache| cache.read(&scan.input_identity, &context));
    }

    if let Some(saved) = scan.saved.clone() {
        scan.fingerprint =
            crate::blob_merge_preflight::settings_fingerprint(inputs.settings, inputs.order_known);
        for name in saved.recovered.clone() {
            scan.recovered.insert(name);
        }
        for (key, value) in saved.recovery_failures {
            scan.recovery_failures.insert(key, value);
        }
        for (key, value) in saved.results {
            scan.results.insert(key, value);
        }
        for (key, value) in saved.scopes {
            scan.result_scopes.insert(key, value);
        }
        for (key, value) in saved.output_checks {
            scan.output_checks.insert(key, value);
        }
        scan.recovery_candidate_count = saved.recovered.len();
        scan.loaded_from_disk = true;
        scan.reused = true;
    } else if !selected.is_empty() {
        let names: HashSet<String> = selected.iter().cloned().collect();
        match run_load(&mut scan, &names) {
            Ok(loaded) => {
                scan.recovered.extend(loaded.selected.iter().cloned());
                scan.loaded = Some(loaded);
            }
            Err(error) => {
                if is_inspection_error(&error.to_string()) {
                    scan.failure = Some(error.to_string());
                }
            }
        }
    }

    scan.preparation_seconds = preparation_timer.elapsed().as_secs_f64();
    let planning_timer = Instant::now();
    refresh(&mut scan, inputs.settings, inputs.order_known, true);
    scan.planning_seconds = planning_timer.elapsed().as_secs_f64();
    scan.planning_started = None;
    scan.report_progress = None;
    prune_inspection_sources(&scan);

    scan
}

fn default_cache_directory() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("ScriptMergerRemastered")
            .join("Cache");
    }
    std::env::temp_dir()
        .join("ScriptMergerRemastered")
        .join("Cache")
}

/// The C# validation context for the check cache, built from the scan inputs.
fn validation_context(
    scan: &BlobMergePreflightScan,
    inputs: &ScanInputs<'_>,
) -> crate::blob_merge_check_cache::BlobMergeCheckValidationContext<'static> {
    let inventory = crate::blob_merge_check_cache::read_inventory(inputs.inventory_path);
    let fingerprints: std::collections::BTreeMap<String, String> = inputs
        .settings
        .iter()
        .map(|setting| (fold(&setting.mod_name), String::new()))
        .collect();
    let mut inventory_fingerprints = std::collections::BTreeMap::new();
    for source in inputs.sources {
        inventory_fingerprints.insert(fold(&source.name), String::new());
    }
    let sources: Vec<crate::merge_plan_persistence::CurrentPlanSource> = inputs
        .sources
        .iter()
        .map(|source| crate::merge_plan_persistence::CurrentPlanSource {
            name: source.name.clone(),
            identity: source_identity(source),
            paths: source.blobs.clone(),
            is_mod_io: source.is_mod_io,
            state_known: source.state_known,
            changed_facts: None,
        })
        .collect();
    crate::blob_merge_check_cache::BlobMergeCheckValidationContext {
        identity: Box::leak(scan.input_identity.clone().into_boxed_str()),
        valid: inputs.order_known,
        mods_directory: PathBuf::from(inputs.mods),
        vanilla_directory: PathBuf::from(inputs.vanilla),
        inventory_path: PathBuf::from(inputs.inventory_path),
        inventory_update_interrupted: false,
        managed_inventory_fingerprint: Box::leak(
            managed_inventory_fingerprint(&inventory).into_boxed_str(),
        ),
        vanilla_paths: Box::leak(Vec::new().into_boxed_slice()),
        settings_fingerprints: Box::leak(Box::new(fingerprints)),
        inventory_fingerprints: Box::leak(Box::new(inventory_fingerprints)),
        placement_fingerprint: Box::leak(
            placement_fingerprint(inputs.sources, inputs.settings).into_boxed_str(),
        ),
        output_presence: Box::leak(Box::new(std::collections::BTreeMap::new())),
        sources: Box::leak(sources.into_boxed_slice()),
    }
}

/// `BlobMergePreflight.PruneInspectionSources`.
fn prune_inspection_sources(scan: &BlobMergePreflightScan) {
    let mut planned: HashMap<String, String> = HashMap::new();
    for source in &scan.source_inputs {
        if !scan.recovered.contains(&source.name)
            || scan.recovery_failures.contains_key(&fold(&source.name))
            || source.blobs.len() != 1
        {
            continue;
        }
        if let Ok(hash) = crate::merge_build::hash_file(&source.blobs[0]) {
            planned.insert(source.name.clone(), hash);
        }
    }
    crate::recovered_script_store::prune_for_inventory(&scan.inventory_path, &planned);
}

/// `BlobMergePreflight.CanReuse`.
fn can_reuse(scan: &BlobMergePreflightScan, inputs: &ScanInputs<'_>) -> bool {
    if scan.invalidated || scan.failure.is_some() {
        return false;
    }
    if scan.mods_identity != inputs.mods
        || scan.vanilla_identity != inputs.vanilla
        || scan.settings_identity != inputs.settings_path
        || scan.inventory_path != inputs.inventory_path
        || scan.loose_mod != inputs.loose_mod
    {
        return false;
    }

    let mut before: Vec<String> = scan.source_inputs.iter().map(source_identity).collect();
    let mut after: Vec<String> = inputs.sources.iter().map(source_identity).collect();
    before.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
    after.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
    if before != after {
        return false;
    }

    let state_path: Option<String> = scan
        .saved
        .as_ref()
        .map(|saved| saved.inventory_path.clone())
        .or_else(|| {
            scan.loaded
                .as_ref()
                .and_then(|loaded| loaded.inventory_path.clone())
        });
    let current_hash = match &state_path {
        Some(path) if Path::new(path).exists() => {
            crate::merge_build::hash_file(path).unwrap_or_default()
        }
        _ => String::new(),
    };
    if scan.inventory_hash != current_hash {
        return false;
    }

    if scan.loaded.is_none() {
        return scan.saved.is_some()
            && scan.saved.as_ref().is_some_and(|saved| {
                let context = validation_context(scan, inputs);
                saved
                    .filter(&context)
                    .is_some_and(|filtered| filtered.results.len() == scan.results.len())
            });
    }

    let loaded = scan.loaded.as_ref().unwrap();
    if let Some(state_file) = &loaded.state_file {
        if crate::blob_merge_store::BlobMergeStore::new(state_file).has_interrupted_update() {
            return false;
        }
    }

    for (path, existed) in &scan.output_checks {
        if *existed != (Path::new(path).exists() || is_directory(path)) {
            return false;
        }
    }

    crate::blob_merge_workspace::verify_snapshot(loaded, true, &loaded.guards).is_ok()
}

/// `BlobMergePreflight.Refresh`: a priority change can affect readiness and
/// group membership. Recheck affected selections before rebuilding the groups.
pub fn refresh(
    scan: &mut BlobMergePreflightScan,
    current: &[ModLoadSetting],
    valid: bool,
    refresh_files: bool,
) {
    if scan.invalidated {
        return;
    }

    let next = crate::blob_merge_preflight::settings_fingerprint(current, valid);
    if next == scan.fingerprint && !refresh_files {
        return;
    }

    let changed = next != scan.fingerprint;

    if changed {
        let keys: Vec<String> = scan.results.keys().cloned().collect();
        for key in keys {
            let keep = scan
                .result_scopes
                .get(&key)
                .map(|scope| {
                    scope.fingerprint
                        == crate::blob_merge_preflight::scope_fingerprint(
                            current,
                            &scope.settings_mods,
                            valid,
                        )
                        && scope
                            .placement_context
                            .as_ref()
                            .map(|context| {
                                context == &placement_fingerprint(&scan.source_inputs, current)
                            })
                            .unwrap_or(true)
                })
                .unwrap_or(false);
            if !keep {
                scan.results.remove(&key);
                scan.result_scopes.remove(&key);
            }
        }
    }

    scan.fingerprint = next;
    scan.settings = current
        .iter()
        .map(|setting| ModLoadSetting {
            mod_name: setting.mod_name.clone(),
            priority: setting.priority,
            is_enabled: setting.is_enabled,
            is_external: setting.is_external,
            state_known: setting.state_known,
            vk: None,
            origin: None,
            mod_io_id: 0,
        })
        .collect();
    scan.order_known = valid;
    scan.groups.clear();

    let conflicts: Vec<BlobConflictFile> = scan
        .files
        .iter()
        .filter(|file| {
            file.has_conflict
                && !scan.inventory.has_resolved_conflict(
                    &file.relative_path,
                    &file.enabled_sources,
                    &scan.settings,
                    &scan.mods_folder,
                )
        })
        .cloned()
        .collect();

    for file in &conflicts {
        let names = blob_names(&file.active_sources());
        for name in &names {
            let mut combined = scan.groups.get(&fold(name)).cloned().unwrap_or_default();
            for other in &names {
                if !combined
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(other))
                {
                    combined.push(other.clone());
                }
            }
            scan.groups.insert(fold(name), combined);
        }
    }

    scan.preparing = true;
    for file in &conflicts {
        let _ = can_select(scan, file, None);
    }

    scan.linked_groups.clear();
    let vanilla = scan.vanilla_directory.clone();
    let groups = {
        let scan_ref: &mut BlobMergePreflightScan = scan;
        LinkedBlobMergeGroup::create(
            &conflicts,
            |names: &[String]| inspect(scan_ref, names),
            Some(vanilla),
        )
    };
    for group in groups {
        for file in &group.conflicts {
            scan.linked_groups
                .insert(file.relative_path.clone(), group.clone());
        }
    }
    scan.preparing = false;

    persist(scan);
}

/// `BlobMergePreflight.BlobNames`.
pub fn blob_names(sources: &[&crate::blob_conflict_selection::BlobConflictSource]) -> Vec<String> {
    let mut names: Vec<String> = sources
        .iter()
        .filter(|source| source.has_precompiled_script_definition)
        .map(|source| source.name.clone())
        .collect();
    let mut seen: Vec<String> = Vec::new();
    names.retain(|name| {
        if seen.iter().any(|value| value.eq_ignore_ascii_case(name)) {
            false
        } else {
            seen.push(name.clone());
            true
        }
    });
    names
}

/// `BlobMergePreflight.PrepareSources`: this can replace `loaded`; callers
/// must read it again after preparing additional sources.
fn prepare_sources(scan: &mut BlobMergePreflightScan, names: &[String]) {
    if scan.failure.is_some() {
        return;
    }

    let mut needed: HashSet<String> = names.iter().map(fold).collect();

    if scan.loaded.is_none() {
        if scan.saved.is_none() {
            needed.extend(candidate_names(scan).into_iter().map(|name| fold(&name)));
        }

        match run_load(scan, &needed) {
            Ok(loaded) => {
                scan.recovered.clear();
                scan.recovered.extend(loaded.selected.iter().map(fold));
                scan.loaded = Some(loaded);
            }
            Err(error) => {
                if is_inspection_error(&error.to_string()) {
                    scan.failure = Some(error.to_string());
                }
                return;
            }
        }
    }

    for name in names {
        let key = fold(name);
        if scan.recovered.contains(&key) {
            continue;
        }
        let loaded = scan.loaded.as_mut().expect("loaded after PrepareSources");
        match crate::blob_merge_workspace::recover_additional(loaded, name) {
            Ok(module) => {
                let loaded = scan.loaded.as_mut().unwrap();
                for existing in loaded.modules.iter_mut() {
                    if existing.name.eq_ignore_ascii_case(name) {
                        *existing = module;
                        break;
                    }
                }
            }
            Err(error) => {
                scan.recovery_failures
                    .insert(key.clone(), DeferredText::new(error.to_string()));
            }
        }

        scan.recovered.insert(key);
    }

    scan.recovery_candidate_count = scan.recovered.len();
}

/// `BlobMergePreflight.PrepareExecution`: recheck sources and settings before
/// reusing scan data for a merge. `None` forces a fresh load if they changed.
/// Include the previous merge's blobs because the replacement must preserve
/// their contributions.
pub fn prepare_execution(
    scan: &mut BlobMergePreflightScan,
    names: &[String],
    sources: &[BlobMergeSource],
    current: &[ModLoadSetting],
) -> Option<LoadedBlobMerge> {
    if scan.invalidated {
        return None;
    }

    let mut before: Vec<String> = scan.source_inputs.iter().map(source_identity).collect();
    let mut after: Vec<String> = sources.iter().map(source_identity).collect();
    before.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
    after.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
    if scan.failure.is_some() || before != after {
        return None;
    }

    prepare_sources(scan, names);

    if scan.loaded.is_none() || scan.failure.is_some() {
        return None;
    }

    {
        let loaded = scan.loaded.as_ref().unwrap();
        let loaded_settings: Vec<ModLoadSetting> = loaded
            .settings
            .iter()
            .map(|setting| ModLoadSetting {
                mod_name: setting.mod_name.clone(),
                priority: setting.priority,
                is_enabled: setting.is_enabled,
                is_external: setting.is_external,
                state_known: setting.state_known,
                vk: None,
                origin: None,
                mod_io_id: 0,
            })
            .collect();
        if crate::blob_merge_preflight::settings_fingerprint(&loaded_settings, true)
            != crate::blob_merge_preflight::settings_fingerprint(current, true)
        {
            return None;
        }
        if crate::blob_merge_workspace::verify_snapshot(loaded, false, &loaded.guards).is_err() {
            return None;
        }
    }

    let mut selected: HashSet<String> = names.iter().map(fold).collect();

    {
        let loaded = scan.loaded.as_ref().unwrap();
        if let Some(prior) = &loaded.previous {
            for source in &loaded.sources {
                if !source.blobs.is_empty()
                    && prior
                        .manifest
                        .mods
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&source.name))
                {
                    selected.insert(fold(&source.name));
                }
            }
        }
    }

    let selected_names: Vec<String> = selected.iter().cloned().collect();
    prepare_sources(scan, &selected_names);

    if selected
        .iter()
        .any(|name| scan.recovery_failures.contains_key(name))
    {
        return None;
    }

    let loaded = scan.loaded.as_ref().unwrap();
    let references: HashMap<String, crate::merge_plan::MergeModule> = loaded
        .reference_modules
        .iter()
        .map(|module| (fold(&module.name), module.clone()))
        .collect();
    let mut ordered: Vec<&crate::merge_plan::MergeModule> = loaded.modules.iter().collect();
    ordered.sort_by(|left, right| {
        let setting_for = |name: &str| {
            current
                .iter()
                .find(|setting| setting.mod_name.eq_ignore_ascii_case(name))
                .cloned()
        };
        compare_runtime_order(
            &left.name,
            setting_for(&left.name).as_ref(),
            &right.name,
            setting_for(&right.name).as_ref(),
        )
        .cmp(&0)
    });
    let modules: Vec<crate::merge_plan::MergeModule> = ordered
        .iter()
        .enumerate()
        .map(|(order, module)| {
            let mut chosen = if selected.contains(&fold(&module.name)) {
                (*module).clone()
            } else {
                references
                    .get(&fold(&module.name))
                    .cloned()
                    .unwrap_or_else(|| (*module).clone())
            };
            chosen.order = order as i32;
            chosen
        })
        .collect();

    let mut prepared = loaded.clone();
    prepared.modules = modules;
    prepared.selected = selected;
    prepared.settings = current
        .iter()
        .map(
            |setting| crate::blob_dependency_analysis::BlobModLoadSetting {
                mod_name: setting.mod_name.clone(),
                priority: setting.priority,
                is_enabled: setting.is_enabled,
                is_external: setting.is_external,
                state_known: setting.state_known,
            },
        )
        .collect();
    Some(prepared)
}

/// `BlobMergePreflight.Persist`: observe all sources so the next scan can
/// decide which changes affect the saved results.
fn persist(scan: &mut BlobMergePreflightScan) {
    if scan.cache.is_none() || scan.loaded.is_none() || scan.failure.is_some() || !scan.pending_save
    {
        return;
    }

    let result = persist_inner(scan);
    if result.is_ok() {
        scan.pending_save = false;
    }
}

impl BlobMergePreflightScan {
    /// The source list the scan was built from (`prepare_execution` compares
    /// against it, so the shell passes this back unchanged).
    pub fn sources(&self) -> &[BlobMergeSource] {
        &self.source_inputs
    }

    /// The load-order settings the scan captured.
    pub fn current_settings(&self) -> &[ModLoadSetting] {
        &self.settings
    }

    /// The merge-inventory path the scan used; the workflow writes its state
    /// beside it.
    pub fn inventory_path(&self) -> &str {
        &self.inventory_path
    }

    /// The merged-mod folder name the scan used.
    pub fn loose_mod_name(&self) -> &str {
        &self.loose_mod
    }

    /// The scan failure, if the preparation recorded one.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn inputs_ref(&self) -> ScanInputs<'_> {
        ScanInputs {
            mods: &self.mods_identity,
            vanilla: &self.vanilla_identity,
            settings_path: &self.settings_identity,
            sources: &self.source_inputs,
            settings: &self.settings,
            order_known: self.order_known,
            inventory_path: &self.inventory_path,
            loose_mod: &self.loose_mod,
            cache_directory: None,
        }
    }
}

fn persist_inner(scan: &mut BlobMergePreflightScan) -> Result<(), String> {
    let loaded = match scan.loaded.as_ref() {
        Some(loaded) => loaded.clone(),
        None => return Ok(()),
    };
    crate::blob_merge_workspace::verify_snapshot(&loaded, true, &loaded.guards)
        .map_err(|error| error.to_string())?;

    let configuration = Path::new(&loaded.settings_path)
        .parent()
        .unwrap_or(Path::new("."))
        .join("modioModsConfig.json");
    let configuration_text = configuration.to_string_lossy().into_owned();

    let mut observations: HashMap<String, crate::blob_merge_check_cache::SavedBlobMergeSource> =
        HashMap::new();
    for source in &scan.source_inputs {
        let directory_prefix = format!(
            "{}{}",
            trim_ending_directory_separator(&source.directory),
            '/'
        );
        let content_scripts_prefix = Path::new(&source.directory)
            .join("content")
            .join("scripts")
            .to_string_lossy()
            .replace('\\', "/")
            + "/";
        let is_blob_source = loaded
            .modules
            .iter()
            .any(|module| module.name.eq_ignore_ascii_case(&source.name) && module.is_blob);
        let inputs: Vec<crate::merge_build::MergeInputFile> = loaded
            .snapshot
            .iter()
            .filter(|input| {
                let path = input.path.replace('\\', "/");
                let inside = fold(&path).starts_with(&fold(&directory_prefix));
                if !inside {
                    return false;
                }
                if is_blob_source {
                    path.to_ascii_lowercase().ends_with(".rsblob")
                } else {
                    fold(&path).starts_with(&fold(&content_scripts_prefix))
                        && path.to_ascii_lowercase().ends_with(".ws")
                }
            })
            .cloned()
            .collect();
        map_insert(
            &mut observations,
            &source.name,
            crate::blob_merge_check_cache::SavedBlobMergeSource {
                identity: source_identity(source),
                inputs,
                paths: active_paths(source),
            },
        );
    }

    let excluded: Vec<String> = scan
        .source_inputs
        .iter()
        .map(|source| {
            format!(
                "{}{}",
                trim_ending_directory_separator(&source.directory),
                '/'
            )
        })
        .collect();
    let global_inputs: Vec<crate::merge_build::MergeInputFile> = loaded
        .snapshot
        .iter()
        .filter(|input| {
            !input.path.eq_ignore_ascii_case(&loaded.settings_path)
                && !input.path.eq_ignore_ascii_case(&configuration_text)
                && !excluded
                    .iter()
                    .any(|prefix| fold(&input.path).starts_with(&fold(prefix)))
        })
        .cloned()
        .chain(loaded.guards.iter().cloned())
        .filter(|input| {
            !input
                .path
                .eq_ignore_ascii_case(loaded.inventory_path.as_deref().unwrap_or(""))
                && !input
                    .path
                    .eq_ignore_ascii_case(loaded.state_file.as_deref().unwrap_or(""))
        })
        .collect();

    let results: HashMap<String, BlobMergeReadiness> = scan.results.clone();
    let scopes: HashMap<String, SavedBlobMergeScope> = scan.result_scopes.clone();
    let output_checks: HashMap<String, bool> = scan.output_checks.clone();
    let recovery_failures: HashMap<String, DeferredText> = scan.recovery_failures.clone();
    let recovered: Vec<String> = scan.recovered.iter().cloned().collect();

    let saved = SavedBlobMergeChecks {
        identity: scan.input_identity.clone(),
        fingerprint: scan.fingerprint.clone(),
        inputs: global_inputs,
        mods_directory: loaded.mods_directory.clone(),
        vanilla_directory: loaded.vanilla_directory.clone(),
        inventory_path: loaded
            .inventory_path
            .clone()
            .unwrap_or_else(|| loaded.state_file.clone().unwrap_or_default()),
        vanilla_paths: loaded.vanilla_paths.clone(),
        sources: observations
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        recovered,
        recovery_failures: recovery_failures
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        results: results
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        scopes: scopes
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        output_checks: output_checks
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        managed_inventory: managed_inventory_fingerprint(&scan.inventory),
    };

    let inputs_ref = scan.inputs_ref();
    let context = validation_context_owned(scan, &inputs_ref);
    if let Some(cache) = scan.cache.as_mut() {
        cache.write(&saved, &context, true);
    }
    Ok(())
}

fn validation_context_owned(
    scan: &BlobMergePreflightScan,
    inputs: &ScanInputs<'_>,
) -> crate::blob_merge_check_cache::BlobMergeCheckValidationContext<'static> {
    let context = validation_context(scan, inputs);
    context
}

/// `BlobMergePreflight.Inspect(IEnumerable<string>)`: parallel callers share
/// one planning attempt through the results map.
pub fn inspect(scan: &mut BlobMergePreflightScan, names: &[String]) -> BlobMergeReadiness {
    if scan.invalidated {
        return BlobMergeReadiness {
            available: false,
            failure: Some(DeferredText::new(
                "Caches were cleared. Refresh conflicts before merging.",
            )),
            ..BlobMergeReadiness::default()
        };
    }

    let mut ordered: Vec<String> = names.iter().map(|name| fold(name)).collect();
    ordered.sort();
    ordered.dedup();
    let key = ordered.join("\n");
    let selected: HashSet<String> = ordered.into_iter().collect();

    if !scan.results.contains_key(&key) {
        let result = inspect_uncached(scan, selected);
        map_insert(&mut scan.results, &key, result);
    } else {
        scan.pending_save = true;
        if !scan.preparing {
            persist(scan);
        }
    }

    map_get(&scan.results, &key)
        .cloned()
        .expect("result after Inspect")
}

/// `BlobMergePreflight.InspectUncached`.
fn inspect_uncached(
    scan: &mut BlobMergePreflightScan,
    selected: HashSet<String>,
) -> BlobMergeReadiness {
    let mut ordered: Vec<String> = selected.iter().cloned().collect();
    ordered.sort();
    let key = ordered.join("\n");
    let mut trace = InspectionTrace::default();

    if !selected.is_empty() && scan.order_known && scan.failure.is_none() {
        let has_failure = selected
            .iter()
            .any(|name| scan.recovery_failures.contains_key(name));
        if !has_failure {
            let names: Vec<String> = selected.iter().cloned().collect();
            prepare_sources(scan, &names);
        }
    }

    let selected_for_failure: HashSet<String> = selected.iter().map(fold).collect();
    let result = match selection_failure(scan, &selected_for_failure) {
        Some(result) => result,
        None => plan_selection(scan, selected.clone(), &mut trace),
    };

    if scan.loaded.is_some() {
        save_result_scope(scan, &key, &selected, &mut trace);
    }

    result
}

/// Keep track of how far the check reached, including failures, so its cached
/// result covers the inputs it actually used.
#[derive(Default)]
struct InspectionTrace {
    checked_outputs: HashMap<String, bool>,
    checking_placement: bool,
    plan: Option<MergePlan>,
    modules: Option<Vec<crate::merge_plan::MergeModule>>,
}

/// `BlobMergePreflight.SelectionFailure`.
fn selection_failure(
    scan: &BlobMergePreflightScan,
    selected: &HashSet<String>,
) -> Option<BlobMergeReadiness> {
    let unavailable = |failure: &str| BlobMergeReadiness {
        available: false,
        failure: Some(DeferredText::new(failure)),
        ..BlobMergeReadiness::default()
    };

    if !scan.order_known {
        return Some(unavailable(
            "Load order is unavailable. Check the Game Documents and mod.io folders, then refresh.",
        ));
    }

    if let Some(failure) = &scan.failure {
        return Some(unavailable(failure));
    }

    if let Some(failed) = selected
        .iter()
        .find(|name| scan.recovery_failures.contains_key(*name))
    {
        let failure = map_get(&scan.recovery_failures, failed)
            .map(|text| text.text.clone())
            .unwrap_or_default();
        return Some(unavailable(&failure));
    }

    if scan.loaded.is_none()
        || selected.is_empty()
        || selected
            .iter()
            .any(|name| !is_conventional_blob(scan, name))
    {
        return Some(unavailable(
            "The selected source was not checked. Refresh conflicts before merging.",
        ));
    }

    None
}

fn is_conventional_blob(scan: &BlobMergePreflightScan, name: &str) -> bool {
    scan.loaded.as_ref().is_some_and(|loaded| {
        loaded.modules.iter().any(|module| {
            module.is_blob && !module.is_mod_io && module.name.eq_ignore_ascii_case(name)
        })
    })
}

/// `BlobMergePreflight.PlanSelection`.
fn plan_selection(
    scan: &mut BlobMergePreflightScan,
    selected: HashSet<String>,
    trace: &mut InspectionTrace,
) -> BlobMergeReadiness {
    report_planning(scan);
    let plan_timer = Instant::now();

    let result = (|| -> Result<BlobMergeReadiness, String> {
        let references: HashMap<String, crate::merge_plan::MergeModule> = scan
            .loaded
            .as_ref()
            .expect("loaded for planning")
            .reference_modules
            .iter()
            .map(|module| (fold(&module.name), module.clone()))
            .collect();
        let _ = &references;

        scan.plan_count += 1;
        trace.checking_placement = true;
        let (plan, _context) = plan_with_connected_sources(scan, selected.clone(), &references)?;
        trace.modules = Some(scan.loaded.as_ref().unwrap().modules.clone());
        trace.plan = Some(plan.clone());
        let (placement_name, _priority) =
            crate::compiled_output_placement::for_merge(scan.loaded.as_ref().unwrap(), &plan)
                .map_err(|error| error.to_string())?;
        trace.checking_placement = false;
        check_output_paths(scan, &plan, &placement_name, &mut trace.checked_outputs)?;

        if has_edited_compiled_output(scan) {
            return Err(
                "The compiled merge was edited outside Script Merger. Preserve those changes before rebuilding it."
                    .to_owned(),
            );
        }

        Ok(ready_result(scan, &plan))
    })();

    scan.evaluation += plan_timer.elapsed();

    result.unwrap_or_else(|error| BlobMergeReadiness {
        available: false,
        failure: Some(DeferredText::new(
            crate::blob_merge_planning::inspection_failure_message(&error),
        )),
        blocking_enum: None,
        ..BlobMergeReadiness::default()
    })
}

/// `BlobMergePreflight.PlanWithConnectedSources`: earlier merges can connect
/// more sources to this selection. Add them and repeat until the set stops
/// growing.
fn plan_with_connected_sources(
    scan: &mut BlobMergePreflightScan,
    mut selected: HashSet<String>,
    references: &HashMap<String, crate::merge_plan::MergeModule>,
) -> Result<(MergePlan, ()), String> {
    loop {
        let plan = selection_plan(scan, &selected, references)?;
        let connected = connected_sources(scan, &plan, &selected);

        if connected.is_empty() {
            return Ok((plan, ()));
        }

        for name in &connected {
            selected.insert(fold(name));
        }
        prepare_sources(scan, &connected);
    }
}

/// The single planning step over the current selection context.
fn selection_plan(
    scan: &mut BlobMergePreflightScan,
    selected: &HashSet<String>,
    _references: &HashMap<String, crate::merge_plan::MergeModule>,
) -> Result<MergePlan, String> {
    let conflicts: Vec<crate::blob_merge_planning::WrapperConflictFile> = scan
        .files
        .iter()
        .map(|file| crate::blob_merge_planning::WrapperConflictFile {
            relative_path: file.relative_path.clone(),
            sources: file
                .sources
                .iter()
                .map(|source| {
                    let mut built =
                        crate::precompiled_conflict_analysis::PrecompiledConflictSource::new(
                            source.name.clone(),
                        );
                    built.is_external = source.is_external;
                    built
                })
                .collect(),
        })
        .collect();

    let context = selection_context(scan, selected);
    let mut mutable = context;
    let progress = scan.report_progress.take();
    let plan = crate::blob_merge_planning::prepare_minimal_selection_loaded(
        &mut mutable,
        &conflicts,
        progress.as_deref(),
        None,
        None,
        None,
    );
    scan.report_progress = progress;
    scan.loaded = Some(mutable);
    plan
}

/// `BlobMergePreflight.SelectionContext`: use full recovered code for selected
/// mods and reference declarations for the remaining enabled mods.
fn selection_context(scan: &BlobMergePreflightScan, selected: &HashSet<String>) -> LoadedBlobMerge {
    let loaded = scan.loaded.as_ref().expect("loaded for context");
    let setting_for = |name: &str| {
        scan.settings
            .iter()
            .find(|setting| setting.mod_name.eq_ignore_ascii_case(name))
            .cloned()
    };
    let mut ordered: Vec<&crate::merge_plan::MergeModule> = loaded
        .modules
        .iter()
        .filter(|module| {
            !scan.settings.iter().any(|setting| {
                setting.mod_name.eq_ignore_ascii_case(&module.name)
                    && (!setting.state_known || setting.is_enabled != Some(true))
            })
        })
        .collect();
    ordered.sort_by(|left, right| {
        compare_runtime_order(
            &left.name,
            setting_for(&left.name).as_ref(),
            &right.name,
            setting_for(&right.name).as_ref(),
        )
        .cmp(&0)
    });
    let references: HashMap<String, crate::merge_plan::MergeModule> = loaded
        .reference_modules
        .iter()
        .map(|module| (fold(&module.name), module.clone()))
        .collect();
    let modules: Vec<crate::merge_plan::MergeModule> = ordered
        .iter()
        .enumerate()
        .map(|(order, module)| {
            let mut chosen = if selected.contains(&fold(&module.name)) {
                (*module).clone()
            } else {
                references
                    .get(&fold(&module.name))
                    .cloned()
                    .unwrap_or_else(|| (*module).clone())
            };
            chosen.order = order as i32;
            chosen
        })
        .collect();

    let mut context = loaded.clone();
    context.modules = modules;
    context.settings = scan
        .settings
        .iter()
        .map(
            |setting| crate::blob_dependency_analysis::BlobModLoadSetting {
                mod_name: setting.mod_name.clone(),
                priority: setting.priority,
                is_enabled: setting.is_enabled,
                is_external: setting.is_external,
                state_known: setting.state_known,
            },
        )
        .collect();
    context.selected = selected.iter().map(fold).collect();
    context
}

/// `BlobMergePreflight.LooseOutputPaths`.
fn loose_output_paths(scan: &BlobMergePreflightScan, plan: &MergePlan) -> Vec<String> {
    let loaded = scan.loaded.as_ref().expect("loaded for outputs");
    plan.files
        .iter()
        .filter(|file| !file.compile)
        .map(|file| {
            format!(
                "{}/content/scripts/{}",
                loaded.loose_mod_name,
                file.path.replace('\\', "/")
            )
        })
        .collect()
}

/// `BlobMergePreflight.ConnectedSources`.
fn connected_sources(
    scan: &BlobMergePreflightScan,
    plan: &MergePlan,
    selected: &HashSet<String>,
) -> Vec<String> {
    let loaded = match scan.loaded.as_ref() {
        Some(loaded) => loaded,
        None => return Vec::new(),
    };
    let existing = match &loaded.previous {
        Some(existing) => existing,
        None => return Vec::new(),
    };

    let mut paths: HashSet<String> = loose_output_paths(scan, plan)
        .into_iter()
        .map(|path| fold(&path))
        .collect();
    if plan.needs_compilation() {
        for output in &existing.manifest.outputs {
            if output.path.to_ascii_lowercase().ends_with(".rsblob") {
                paths.insert(fold(&output.path.replace('\\', "/")));
            }
        }
    }
    let touched: Vec<String> = existing
        .manifest
        .outputs
        .iter()
        .filter(|output| paths.contains(&fold(&output.path.replace('\\', "/"))))
        .map(|output| output.path.clone())
        .collect();

    if touched.is_empty() {
        return Vec::new();
    }

    let state_file = loaded.state_file.clone().unwrap_or_default();
    let owners =
        crate::blob_merge_removal::group(&state_file, existing, &[], &touched).unwrap_or_default();

    loaded
        .sources
        .iter()
        .filter(|source| {
            !source.blobs.is_empty()
                && owners.contains(&fold(&source.name))
                && !selected.contains(&fold(&source.name))
        })
        .map(|source| source.name.clone())
        .collect()
}

/// `BlobMergePreflight.CheckOutputPaths`: do not overwrite a loose file unless
/// an existing merge record accounts for it.
fn check_output_paths(
    scan: &mut BlobMergePreflightScan,
    plan: &MergePlan,
    placement_name: &str,
    checked_outputs: &mut HashMap<String, bool>,
) -> Result<(), String> {
    let loaded = scan
        .loaded
        .as_ref()
        .expect("loaded for output checks")
        .clone();

    if plan.needs_compilation() {
        let folder = Path::new(&loaded.mods_directory)
            .join(placement_name)
            .to_string_lossy()
            .into_owned();
        let exists = Path::new(&folder).exists() || is_directory(&folder);
        map_insert(&mut scan.output_checks, &folder, exists);
        checked_outputs.insert(folder, exists);
    }

    for path in loose_output_paths(scan, plan) {
        let physical = crate::merge_build::safe_path(&loaded.mods_directory, &path)
            .map_err(|error| error.to_string())?;
        let physical_text = physical.to_string_lossy().into_owned();

        if loaded
            .previous_outputs
            .contains_key(&path.replace('/', std::path::MAIN_SEPARATOR_STR))
        {
            continue;
        }

        let occupied = physical.exists() || physical.is_dir();
        map_insert(&mut scan.output_checks, &physical_text, occupied);
        checked_outputs.insert(physical_text, occupied);

        if occupied && !is_loose_merge_output(scan, &path) {
            return Err(format!(
                "An existing merge already owns {0}. Remove that merge before rebuilding.",
                path
            ));
        }
    }

    Ok(())
}

fn is_loose_merge_output(scan: &BlobMergePreflightScan, path: &str) -> bool {
    let loaded = scan.loaded.as_ref().expect("loaded for output ownership");
    let prefix = format!("{}/content/scripts/", loaded.loose_mod_name);
    if !path.to_ascii_lowercase().starts_with(&fold(&prefix)) {
        return false;
    }
    let relative_path = &path[prefix.len()..];

    scan.inventory.merges.iter().any(|merge| {
        !merge.is_blob_merge()
            && merge
                .merged_mod_name
                .eq_ignore_ascii_case(&loaded.loose_mod_name)
            && merge
                .relative_path
                .replace('\\', "/")
                .eq_ignore_ascii_case(relative_path)
    })
}

fn has_edited_compiled_output(scan: &BlobMergePreflightScan) -> bool {
    let loaded = match scan.loaded.as_ref() {
        Some(loaded) => loaded,
        None => return false,
    };
    let prior = match &loaded.previous {
        Some(prior) => prior,
        None => return false,
    };
    prior.manifest.outputs.iter().any(|output| {
        output.path.to_ascii_lowercase().ends_with(".rsblob")
            && loaded
                .previous_outputs
                .get(&output.path)
                .is_some_and(|previous| !previous.is_empty() && previous != &output.sha256)
    })
}

/// `BlobMergePreflight.ReadyResult`.
fn ready_result(scan: &BlobMergePreflightScan, plan: &MergePlan) -> BlobMergeReadiness {
    let loaded = scan.loaded.as_ref().expect("loaded for readiness");
    let blob_inputs: Vec<String> = loaded
        .modules
        .iter()
        .filter(|module| {
            module.is_blob
                && plan
                    .included_mods
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&module.name))
        })
        .map(|module| module.name.clone())
        .collect();
    let output_paths: Vec<String> = plan.files.iter().map(|file| file.path.clone()).collect();
    let mut distinct: Vec<String> = Vec::new();
    for path in output_paths {
        if !distinct
            .iter()
            .any(|value| value.eq_ignore_ascii_case(&path))
        {
            distinct.push(path);
        }
    }
    let symbol_outputs = crate::blob_merge_preflight::symbol_outputs(plan)
        .unwrap_or_default()
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>();

    BlobMergeReadiness {
        available: true,
        failure: None,
        blocking_enum: None,
        merge_inputs: Some(plan.included_mods.clone()),
        blob_inputs: Some(blob_inputs),
        source_files: plan.source_files.clone(),
        output_paths: Some(distinct),
        needs_compilation: plan.needs_compilation(),
        symbol_outputs: Some(symbol_outputs),
    }
}

/// `BlobMergePreflight.SaveResultScope`: a failed check depends only on the
/// inputs it reached. Record those so unrelated changes can leave the result
/// cached.
fn save_result_scope(
    scan: &mut BlobMergePreflightScan,
    key: &str,
    selected: &HashSet<String>,
    trace: &mut InspectionTrace,
) {
    let result = save_result_scope_inner(scan, selected, trace);
    if let Ok(scope) = result {
        map_insert(&mut scan.result_scopes, key, scope);
    }
}

fn save_result_scope_inner(
    scan: &BlobMergePreflightScan,
    selected: &HashSet<String>,
    trace: &InspectionTrace,
) -> Result<SavedBlobMergeScope, String> {
    let loaded = scan.loaded.as_ref().ok_or("loaded missing")?.clone();
    let modules: Vec<crate::merge_plan::MergeModule> = match &trace.modules {
        Some(modules) => modules.clone(),
        None => loaded
            .modules
            .iter()
            .filter(|module| {
                !scan.settings.iter().any(|setting| {
                    setting.mod_name.eq_ignore_ascii_case(&module.name)
                        && (!setting.state_known || setting.is_enabled == Some(false))
                })
            })
            .cloned()
            .collect(),
    };

    let dependencies = match &trace.plan {
        Some(plan) => crate::merge_dependency_scope::plan_dependencies(
            &crate::loaded_blob_merge::LoadedBlobMerge {
                modules,
                ..loaded.clone()
            },
            plan,
            selected,
        )?,
        None => {
            crate::merge_dependency_scope::create_scope(&modules, &loaded.vanilla, selected, None)?
        }
    };

    let names = setting_names(scan, &dependencies, trace);

    let outputs: Vec<String> = trace.checked_outputs.keys().cloned().collect();
    Ok(SavedBlobMergeScope {
        dependencies: dependencies.clone(),
        settings_mods: names.clone(),
        fingerprint: crate::blob_merge_preflight::scope_fingerprint(
            &scan.settings,
            &names,
            scan.order_known,
        ),
        outputs: trace
            .checked_outputs
            .iter()
            .map(|(path, exists)| (path.clone(), *exists))
            .collect(),
        placement_context: if trace.checking_placement {
            Some(placement_fingerprint(&scan.source_inputs, &scan.settings))
        } else {
            None
        },
        sources: scope_sources(&scan.source_inputs, &loaded.snapshot, &dependencies),
        inventory: inventory_fingerprint(
            &scan.inventory,
            &dependencies,
            &outputs,
            &loaded.mods_directory,
        ),
    })
}

/// `BlobMergePreflight.SettingNames`: wrapper priorities and existing output
/// mods can affect placement as well as direct dependencies.
fn setting_names(
    scan: &BlobMergePreflightScan,
    dependencies: &crate::merge_plan_cache::MergeDependencyScope,
    trace: &InspectionTrace,
) -> Vec<String> {
    let compiled_functions = match &trace.plan {
        Some(plan) => crate::blob_merge_planning::compiled_function_paths(plan),
        None => HashSet::new(),
    };
    let mut names: Vec<String> = dependencies.mods.clone();

    for file in &scan.files {
        if !compiled_functions.contains(&file.relative_path) {
            continue;
        }
        for source in &file.sources {
            if source.has_precompiled_script_definition {
                // The BlobConflictFile projection does not carry per-source
                // symbol kinds; wrapped-function participation comes from the
                // compiled wrapper conflicts above.
                names.push(source.name.clone());
            }
        }
    }

    let loaded = scan.loaded.as_ref().expect("loaded for setting names");
    for path in trace.checked_outputs.keys() {
        if let Ok(relative) = Path::new(path).strip_prefix(&loaded.mods_directory) {
            if let Some(first) = relative.components().next() {
                names.push(first.as_os_str().to_string_lossy().into_owned());
            }
        }
    }

    let mut distinct: Vec<String> = Vec::new();
    for name in &names {
        if !distinct
            .iter()
            .any(|value| value.eq_ignore_ascii_case(name))
        {
            distinct.push(name.clone());
        }
    }
    distinct
}

/// `BlobMergePreflight.Inspect(ModFile)`.
pub fn inspect_file(
    scan: &mut BlobMergePreflightScan,
    file: &BlobConflictFile,
) -> BlobMergeReadiness {
    let sources = file.active_sources();

    if sources
        .iter()
        .any(|source| !BlobConflictSelection::is_conventional_source(source))
    {
        return BlobMergeReadiness {
            available: false,
            failure: Some(DeferredText::new(
                "Mod.io sources are read-only and cannot be merged.",
            )),
            ..BlobMergeReadiness::default()
        };
    }

    let required = BlobConflictSelection::required_blob_sources(sources.iter().copied());
    inspect(scan, &required)
}

/// `BlobMergePreflight.CanSelect`: a full selection may fail while a smaller
/// pair works. Try pairs before expanding to connected conflicts.
pub fn can_select(
    scan: &mut BlobMergePreflightScan,
    file: &BlobConflictFile,
    source: Option<&str>,
) -> bool {
    if !BlobConflictSelection::is_conventional_conflict(file) {
        return false;
    }

    let display = file.active_sources();

    if let Some(source) = source {
        if !display
            .iter()
            .any(|item| item.name.eq_ignore_ascii_case(source))
        {
            return false;
        }

        if display.iter().any(|item| {
            item.name.eq_ignore_ascii_case(source)
                && scan.recovery_failures.contains_key(&fold(&item.name))
        }) {
            return false;
        }
    }

    let full = inspect_file(scan, file);

    if full.available {
        return full.includes(source);
    }

    for a in 0..display.len() {
        for b in (a + 1)..display.len() {
            let pair = [display[a].clone(), display[b].clone()];

            if let Some(source) = source {
                if !pair
                    .iter()
                    .any(|item| item.name.eq_ignore_ascii_case(source))
                {
                    continue;
                }
            }

            let pair_names = blob_names(&pair.iter().collect::<Vec<_>>());
            if pair_names.is_empty() {
                continue;
            }

            let required = BlobConflictSelection::required_blob_sources(&pair);
            if inspect(scan, &required).includes(source) {
                return true;
            }
        }
    }

    if display
        .iter()
        .any(|item| scan.recovery_failures.contains_key(&fold(&item.name)))
    {
        return false;
    }
    let connected = connected(scan, file);
    inspect(scan, &connected).includes(source)
}

/// `BlobMergePreflight.Connected`.
fn connected(scan: &BlobMergePreflightScan, file: &BlobConflictFile) -> Vec<String> {
    let mut connected: HashSet<String> = blob_names(&file.active_sources())
        .into_iter()
        .map(|name| fold(&name))
        .collect();
    let mut pending: Vec<String> = connected.iter().cloned().collect();
    let mut index = 0;
    while index < pending.len() {
        let name = pending[index].clone();
        index += 1;
        if let Some(group) = map_get(&scan.groups, &name) {
            for other in group {
                if !scan.recovery_failures.contains_key(&fold(other))
                    && connected.insert(fold(other))
                {
                    pending.push(other.clone());
                }
            }
        }
    }
    connected.into_iter().collect()
}

/// `BlobMergePreflight.Guidance`.
pub fn guidance(scan: &mut BlobMergePreflightScan, file: &BlobConflictFile) -> String {
    if BlobConflictSelection::can_merge(file, None) {
        "To combine these changes, select the conflicts and use Create Selected Merges.".to_owned()
    } else {
        let reason = BlobConflictSelection::readiness(file, scan.group_for(file))
            .and_then(|readiness| readiness.failure.as_ref().map(|text| text.text.clone()))
            .unwrap_or_else(|| {
                "Merge availability has not been checked. Refresh conflicts.".to_owned()
            });
        format!("Merge unavailable: {0}", reason)
    }
}

/// `BlobMergePreflight.AdditionalSelection`.
fn additional_selection(scan: &mut BlobMergePreflightScan, file: &BlobConflictFile) -> String {
    let names = connected(scan, file);

    if !can_select(scan, file, None) || !inspect(scan, &names).available {
        return String::new();
    }

    let mut ordered: Vec<String> = names.clone();
    ordered.sort_by(|left, right| {
        let display = |name: &str| {
            name.strip_prefix("mod")
                .unwrap_or(name)
                .to_ascii_lowercase()
        };
        display(left).cmp(&display(right))
    });
    let listed = ordered
        .iter()
        .map(|name| format!("    - {}", name))
        .collect::<Vec<_>>()
        .join("\n");
    format!("\n\nSelect conflicts for these mods together:\n{0}", listed)
}

/// `BlobMergePreflight.Report`: leave out conflicts that already have a more
/// specific report. The C# inspects the full conflict-report analyses; the
/// Rust engine takes those paths from the caller because the scan projection
/// does not carry the per-file analysis (a documented platform difference).
pub fn report(scan: &mut BlobMergePreflightScan, excluded_paths: &HashSet<String>) -> Vec<String> {
    let candidates: Vec<BlobConflictFile> = scan
        .files
        .iter()
        .filter(|file| {
            file.category == BlobConflictCategory::PrecompiledScript
                && file.has_conflict
                && !excluded_paths
                    .iter()
                    .any(|path| path.eq_ignore_ascii_case(&file.relative_path))
        })
        .filter(|file| {
            !scan.inventory.has_resolved_conflict(
                &file.relative_path,
                &file.enabled_sources,
                &scan.settings,
                &scan.mods_folder,
            ) && BlobConflictSelection::readiness(file, scan.group_for(file))
                .map(|readiness| !readiness.available)
                .unwrap_or(true)
        })
        .cloned()
        .collect();

    let mut groups: Vec<(Option<String>, Vec<BlobConflictFile>)> = Vec::new();
    for file in candidates {
        let reason = BlobConflictSelection::readiness(&file, None)
            .and_then(|readiness| readiness.failure.as_ref().map(|text| text.text.clone()));
        if let Some((_, group)) = groups.iter_mut().find(|(key, _)| *key == reason) {
            group.push(file);
        } else {
            groups.push((reason, vec![file]));
        }
    }

    let mut reports = Vec::new();
    for (reason, group) in groups {
        let mut first = group[0].clone();
        let extra = additional_selection(scan, &mut first);
        let mut paths: Vec<String> = group
            .iter()
            .map(|file| file.relative_path.clone())
            .collect();
        paths.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
        paths.dedup();
        let listed = paths
            .iter()
            .map(|path| format!("    - {}", path))
            .collect::<Vec<_>>()
            .join("\n");
        reports.push(format!(
            "Script merge requirements\n\n{0}{1}\n\n{2}",
            reason.unwrap_or_default(),
            extra,
            listed
        ));
    }
    reports
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_conflict_selection::BlobConflictSource;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-preflight-scan-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn conflict(path: &str, names: &[&str]) -> BlobConflictFile {
        BlobConflictFile {
            relative_path: path.to_owned(),
            category: BlobConflictCategory::PrecompiledScript,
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
                    source_file_path: Some("content/precompiled.rsblob".to_owned()),
                })
                .collect(),
            enabled_sources: names.iter().map(|name| name.to_string()).collect(),
            scan_identity: Some("scan".to_owned()),
            readiness: None,
            vanilla_script_file: None,
            vanilla_directory: None,
        }
    }

    fn paths(root: &Path) -> (String, String, String) {
        (
            root.join("Mods").to_string_lossy().into_owned(),
            root.join("Data")
                .join("MergeInventory.xml")
                .to_string_lossy()
                .into_owned(),
            root.join("Cache").to_string_lossy().into_owned(),
        )
    }

    macro_rules! scan_inputs {
        ($mods:expr, $inventory:expr, $cache:expr) => {
            ScanInputs {
                mods: &$mods,
                vanilla: "",
                settings_path: "",
                sources: &[],
                settings: &[],
                order_known: false,
                inventory_path: &$inventory,
                loose_mod: "mod0000_MergedFiles",
                cache_directory: Some(&$cache),
            }
        };
    }

    #[test]
    fn scan_without_candidates_reports_zero_counts() {
        let root = unique_root("empty");
        let (mods, inventory, cache) = paths(&root);
        let scan = scan(&[], scan_inputs!(mods, inventory, cache), None, None, None);
        assert_eq!(scan.conflict_candidate_count(), 0);
        assert_eq!(scan.recovery_candidate_count(), 0);
        assert!(!scan.reused());
        assert!(!scan.loaded_from_disk());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inspect_reports_missing_load_order_and_cleared_caches() {
        let root = unique_root("inspect");
        let (mods, inventory, cache) = paths(&root);
        let mut scan = scan(&[], scan_inputs!(mods, inventory, cache), None, None, None);

        let result = inspect(&mut scan, &["modA".to_owned(), "modB".to_owned()]);
        assert!(!result.available);
        assert_eq!(
            result.failure.map(|text| text.text),
            Some(
                "Load order is unavailable. Check the Game Documents and mod.io folders, then refresh."
                    .to_owned()
            )
        );

        scan.invalidate();
        let result = inspect(&mut scan, &["modA".to_owned()]);
        assert_eq!(
            result.failure.map(|text| text.text),
            Some("Caches were cleared. Refresh conflicts before merging.".to_owned())
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inspect_caches_repeated_selections() {
        let root = unique_root("cache");
        let (mods, inventory, cache) = paths(&root);
        let mut scan = scan(&[], scan_inputs!(mods, inventory, cache), None, None, None);
        let first = inspect(&mut scan, &["modA".to_owned()]);
        let second = inspect(&mut scan, &["moda".to_owned()]);
        assert_eq!(first, second);
        // The result is cached under the case-folded ordered key.
        assert_eq!(scan.results.len(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn guidance_distinguishes_available_and_unchecked_conflicts() {
        let root = unique_root("guidance");
        let (mods, inventory, cache) = paths(&root);
        let mut scan = scan(&[], scan_inputs!(mods, inventory, cache), None, None, None);

        let mut available = conflict("game/a.ws", &["modA", "modB"]);
        available.readiness = Some(BlobMergeReadiness {
            available: true,
            merge_inputs: Some(vec!["modA".to_owned(), "modB".to_owned()]),
            ..BlobMergeReadiness::default()
        });
        assert_eq!(
            guidance(&mut scan, &available),
            "To combine these changes, select the conflicts and use Create Selected Merges."
        );

        let unchecked = conflict("game/b.ws", &["modA", "modB"]);
        assert_eq!(
            guidance(&mut scan, &unchecked),
            "Merge unavailable: Merge availability has not been checked. Refresh conflicts."
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn report_groups_unavailable_conflicts_by_reason() {
        let root = unique_root("report");
        let files = vec![
            conflict("game/a.ws", &["modA", "modB"]),
            conflict("game/b.ws", &["modA", "modB"]),
            conflict("game/c.ws", &["modC", "modD"]),
        ];
        let (mods, inventory, cache) = paths(&root);
        let mut scan = scan(
            &files,
            scan_inputs!(mods, inventory, cache),
            None,
            None,
            None,
        );
        let mut unavailable = |file: &mut BlobConflictFile, reason: &str| {
            file.readiness = Some(BlobMergeReadiness {
                available: false,
                failure: Some(DeferredText::new(reason)),
                ..BlobMergeReadiness::default()
            });
        };
        unavailable(&mut scan.files[0], "modA is disabled.");
        unavailable(&mut scan.files[1], "modA is disabled.");
        unavailable(&mut scan.files[2], "modC is disabled.");

        let reports = report(&mut scan, &HashSet::new());
        assert_eq!(reports.len(), 2);
        assert!(reports[0].contains("Script merge requirements"));
        assert!(reports[0].contains("modA is disabled."));
        assert!(reports[0].contains("game/a.ws") && reports[0].contains("game/b.ws"));
        assert!(reports[1].contains("modC is disabled."));

        // Conflicts with a more specific report are left out.
        let mut excluded = HashSet::new();
        excluded.insert("game/a.ws".to_owned());
        let reports = report(&mut scan, &excluded);
        assert_eq!(reports.len(), 2);
        assert!(reports.iter().all(|text| !text.contains("game/a.ws")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn blob_names_distinct_ignoring_case() {
        let file = conflict("game/a.ws", &["modA", "moda", "modB"]);
        let names = blob_names(&file.active_sources());
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn refresh_rebuilds_groups_from_shared_blob_names() {
        let root = unique_root("refresh");
        let files = vec![
            conflict("game/a.ws", &["modA", "modB"]),
            conflict("game/b.ws", &["modB", "modC"]),
        ];
        let (mods, inventory, cache) = paths(&root);
        let mut scan = scan(
            &files,
            scan_inputs!(mods, inventory, cache),
            None,
            None,
            None,
        );
        let settings = vec![
            ModLoadSetting {
                mod_name: "modA".to_owned(),
                priority: Some(1),
                is_enabled: Some(true),
                is_external: false,
                state_known: true,
                vk: None,
                origin: None,
                mod_io_id: 0,
            },
            ModLoadSetting {
                mod_name: "modB".to_owned(),
                priority: Some(2),
                is_enabled: Some(true),
                is_external: false,
                state_known: true,
                vk: None,
                origin: None,
                mod_io_id: 0,
            },
            ModLoadSetting {
                mod_name: "modC".to_owned(),
                priority: Some(3),
                is_enabled: Some(true),
                is_external: false,
                state_known: true,
                vk: None,
                origin: None,
                mod_io_id: 0,
            },
        ];
        refresh(&mut scan, &settings, true, true);
        // Both conflicts are reachable through the shared modB group.
        assert!(scan.groups.values().any(|group| group.len() >= 2));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
