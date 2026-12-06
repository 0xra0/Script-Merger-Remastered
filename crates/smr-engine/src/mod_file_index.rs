//! The scan index used by the conflict list and merge checks.
//!
//! This is the Rust counterpart of `FileIndex/ModFileIndex.cs`, scoped to the
//! scan core that runs in every build: source discovery, mod scan planning,
//! bundle coordination, file registration and the opaque `.rsblob` conflict
//! record. The semantic-analysis path (loose/blob symbol reading, dependency
//! baseline, enum additions, merge-check preparation) and the XML definition
//! comparison are later porting tasks because their dependencies
//! (`VanillaXmlItemDefinitions`, `XmlOverrideConflictAnalyzer.ReadBundle`,
//! `BlobMergeWorkspace`) are not ported yet.
//!
//! Threading: the C# `BuildAsync` drives a `BackgroundWorker` and reports
//! progress to the UI thread. The Rust port exposes one synchronous
//! [`ModFileIndex::build`] with an optional progress callback; bundle workers
//! still run in parallel inside the ported `BundleScanCoordinator`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::bundle_scan::{BundleScanCoordinator, BundleScanRequest, BundleScanResult};
use crate::file_hash::FileHash;
use crate::game_paths::{mod_script_base, GamePaths};
use crate::mod_file::LoadOrderSnapshot;
use crate::mod_file_categories::CategoryId;
use crate::mod_file_paths::is_bundle as is_bundle_path;

use crate::mod_io_discovery::{ModIoDiscovery, ModIoInstalledMod};
use crate::official_game_content::is_official_dlc_directory_name;
use crate::script_source_selection::select_loose_script_inputs;
use crate::vanilla_xml_item_definitions::{
    is_item_xml as is_item_xml_path, read_catalog_from_directory,
};
use crate::xml_definition_order_diagnostics::XmlDefinitionOrderInput;
use crate::xml_equipment_variant_analysis::{
    XmlItemCategories, XmlOverrideDefinition, XmlOverrideSource,
};
use crate::xml_override_analysis::{
    analyze_xml_override_definitions, XmlOverrideConflict, XmlOverrideConflictSource,
};
use crate::xml_override_reader::{read_bundle_best_effort, XmlOverrideReadError};
use crate::xml_override_tooltips::XmlOverrideTooltipInfo;

/// Settings captured for one scan, mirroring the `IEngineHost` queries the
/// C# implementation performs while building the index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanSettings {
    pub check_scripts: bool,
    pub check_bundles: bool,
    /// `MergedModName`: the mod that receives merged output. It never counts
    /// as an active source.
    pub merged_mod_name: Option<String>,
    /// Parsed `IgnoreModNames` setting: comma-separated, trimmed.
    pub ignore_mod_names: Vec<String>,
    /// The current load-order snapshot, if a load-order object is available.
    pub load_order: Option<LoadOrderSnapshot>,
}

/// One mod or DLC origin scanned for files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModSource {
    pub name: String,
    pub source_directory: String,
    /// Mod.io origin name, or `None` for conventional folders.
    pub origin: Option<String>,
    pub mod_io_id: i64,
    pub dlc_directories: Vec<String>,
}

/// Progress reported during a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    pub percent: i32,
    pub phase: String,
    pub detail: Option<String>,
}

struct ModScanPlan {
    source: ModSource,
    scripts: Vec<String>,
    blobs: Vec<String>,
    /// Indexes into the shared bundle request list.
    bundle_requests: Vec<usize>,
    dlc_bundle_requests: Vec<usize>,
}

/// Builds the scan index used by the conflict list and merge checks.
#[derive(Debug, Default)]
pub struct ModFileIndex {
    pub files: Vec<crate::mod_file::ModFile>,
    files_by_relative_path: HashMap<String, usize>,
    bundle_scanner: Option<BundleScanCoordinator>,
    counted_bundles: HashSet<String>,

    pub mod_count: usize,
    pub script_count: usize,
    pub xml_count: usize,
    pub xml_definition_count: usize,
    pub bundle_count: usize,
    pub blob_count: usize,
    pub bundle_cache_hit_count: usize,
    pub bundle_cache_miss_count: usize,
    pub scripts_scanned: bool,
    pub scan_completed: bool,

    /// The load-order snapshot captured for the running scan, attached to
    /// every registered file like the C# `LoadOrderSource` func.
    current_load_order: Option<LoadOrderSnapshot>,

    pub blob_warnings: Vec<String>,
    pub xml_override_warnings: Vec<String>,
    pub invalid_xml_warnings: Vec<String>,
    vanilla_xml_item_keys: HashSet<String>,
    vanilla_xml_items_known: bool,
    xml_definition_source_counts: HashMap<String, usize>,
    xml_definition_order_inputs: Vec<XmlDefinitionOrderInput>,
}

impl ModFileIndex {
    pub fn new(bundle_scanner: Option<BundleScanCoordinator>) -> Self {
        Self {
            bundle_scanner,
            ..Self::default()
        }
    }

    /// `ForgetMergeChecks`: the semantic merge-check preparation is a later
    /// porting task, so only the completion flag is cleared.
    pub fn forget_merge_checks(&mut self) {
        self.scan_completed = false;
    }

    /// `ResetIndex`.
    pub fn reset_index(&mut self) {
        self.files.clear();
        self.files_by_relative_path.clear();
        self.script_count = 0;
        self.xml_count = 0;
        self.xml_definition_count = 0;
        self.scan_completed = false;
        self.counted_bundles.clear();
        self.bundle_count = 0;
        self.blob_count = 0;
        self.bundle_cache_hit_count = 0;
        self.bundle_cache_miss_count = 0;
        self.blob_warnings.clear();
        self.xml_override_warnings.clear();
        self.invalid_xml_warnings.clear();
        self.vanilla_xml_item_keys.clear();
        self.vanilla_xml_items_known = true;
        self.xml_definition_source_counts.clear();
        self.xml_definition_order_inputs.clear();
    }

    /// `DiscoverConventionalDlcDirectories`: custom DLC folders only, ordered
    /// case-insensitively by folder name.
    pub fn discover_conventional_dlc_directories(dlc_directory: Option<&str>) -> Vec<String> {
        let Some(dlc_directory) = dlc_directory else {
            return Vec::new();
        };

        if dlc_directory.trim().is_empty() || !Path::new(dlc_directory).is_dir() {
            return Vec::new();
        }

        let mut directories: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dlc_directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                if !is_official_dlc_directory_name(name) {
                    directories.push(path.to_string_lossy().into_owned());
                }
            }
        }

        directories.sort_by(|left, right| {
            let left_name = Path::new(left)
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let right_name = Path::new(right)
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            left_name
                .to_ascii_lowercase()
                .cmp(&right_name.to_ascii_lowercase())
        });

        directories
    }

    /// `SelectBundledTextBundlePaths`: every `.bundle` file that is not a
    /// DLC-owned bundle.
    pub fn select_bundled_text_bundle_paths(
        all_files: &[String],
        dlc_bundle_paths: &[String],
    ) -> Vec<String> {
        let dlc_bundles: HashSet<String> = dlc_bundle_paths
            .iter()
            .map(|path| path.to_ascii_lowercase())
            .collect();

        all_files
            .iter()
            .filter(|path| is_bundle_path(path))
            .filter(|path| !dlc_bundles.contains(&path.to_ascii_lowercase()))
            .cloned()
            .collect()
    }

    /// `SelectActiveModIoMods`.
    pub fn select_active_mod_io_mods(mods: &[ModIoInstalledMod]) -> Vec<&ModIoInstalledMod> {
        mods.iter()
            .filter(|mod_file| {
                mod_file.is_enabled == Some(true)
                    && mod_file.priority.is_some()
                    && Path::new(&mod_file.source_directory).is_dir()
            })
            .collect()
    }

    /// `CountXmlResources`.
    pub fn count_xml_resources(paths: &[String]) -> usize {
        let mut distinct: HashSet<String> = HashSet::new();
        paths
            .iter()
            .filter(|path| path.to_ascii_lowercase().ends_with(".xml"))
            .for_each(|path| {
                distinct.insert(path.to_ascii_lowercase());
            });
        distinct.len()
    }

    /// `GetDlcBundleResourceIndexKey`.
    pub fn get_dlc_bundle_resource_index_key(resource_path: &str) -> String {
        format!("DLC Bundle Resource\0{resource_path}")
    }

    /// Build the index for the discovered sources. This is the synchronous
    /// counterpart of `BuildAsync` plus `RunScan` without the semantic
    /// analysis phases.
    pub fn build(
        &mut self,
        game: &GamePaths,
        settings: &ScanSettings,
        discovered_mod_io: &[ModIoInstalledMod],
        progress: Option<&(dyn Fn(ScanProgress) + Sync)>,
    ) {
        self.current_load_order = settings.load_order.clone();
        let report = |percent: i32, phase: &str, detail: Option<String>| {
            if let Some(progress) = progress {
                progress(ScanProgress {
                    percent,
                    phase: phase.to_owned(),
                    detail,
                });
            }
        };

        let _ = game.ensure_mods_directory();
        let ignored: HashSet<String> = settings
            .ignore_mod_names
            .iter()
            .filter(|name| !name.trim().is_empty())
            .map(|name| name.trim().to_owned())
            .collect();

        let mut mod_sources = self.conventional_mod_sources(game, &ignored);
        Self::add_mod_io_sources(
            &mut mod_sources,
            &Self::select_active_mod_io_mods(discovered_mod_io),
            &ignored,
        );
        self.mod_count = mod_sources.len();

        self.reset_index();
        self.scripts_scanned = settings.check_scripts;

        let mut bundle_requests: Vec<BundleScanRequest> = Vec::new();
        let plans =
            self.plan_mod_scans(game, settings, &mod_sources, &mut bundle_requests, &report);
        let bundle_results = self.scan_bundles(settings, &bundle_requests, &report);
        let mut xml_definitions: Vec<XmlOverrideDefinition> = Vec::new();
        self.read_mod_content(
            settings,
            &plans,
            &bundle_results,
            &mut xml_definitions,
            &report,
        );

        self.xml_definition_count = xml_definitions.len();
        self.compare_xml_definitions(game, &xml_definitions);

        self.scan_completed = true;
        report(90, "Preparing conflict results", None);
    }

    /// `Conflicts`: indexed files that currently have a conflict.
    pub fn conflicts(&self) -> Vec<usize> {
        self.files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.has_conflict().unwrap_or_default())
            .map(|(index, _)| index)
            .collect()
    }

    /// `HasConflict`.
    pub fn has_conflict(&self) -> bool {
        !self.conflicts().is_empty()
    }

    /// `ConventionalModSources`: `mod*` folders plus custom DLC folders.
    fn conventional_mod_sources(
        &self,
        game: &GamePaths,
        ignored: &HashSet<String>,
    ) -> Vec<ModSource> {
        let mut sources = Vec::new();

        let Some(mods_directory) = game.mods_directory() else {
            return sources;
        };

        if let Ok(entries) = std::fs::read_dir(&mods_directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                if !name.to_ascii_lowercase().starts_with("mod") {
                    continue;
                }
                if ignored.contains(name) {
                    continue;
                }
                sources.push(ModSource {
                    name: name.to_owned(),
                    source_directory: path.to_string_lossy().into_owned(),
                    origin: None,
                    mod_io_id: 0,
                    dlc_directories: Vec::new(),
                });
            }
        }

        // Filesystem enumeration order is unspecified; sort for determinism.
        sources.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
        });

        for dlc_directory in
            Self::discover_conventional_dlc_directories(game.dlc_directory().as_deref())
        {
            let dlc_name = Path::new(&dlc_directory)
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();

            if !ignored.contains(&dlc_name) {
                sources.push(ModSource {
                    name: dlc_name,
                    source_directory: dlc_directory.clone(),
                    origin: None,
                    mod_io_id: 0,
                    dlc_directories: vec![dlc_directory],
                });
            }
        }

        sources
    }

    /// `AddModIoSources`. Ignore rules can use either the Mod.io folder name
    /// or its display name.
    fn add_mod_io_sources(
        sources: &mut Vec<ModSource>,
        discovered: &[&ModIoInstalledMod],
        ignored: &HashSet<String>,
    ) {
        for mod_file in discovered {
            if ignored.contains(&mod_file.folder_name) || ignored.contains(&mod_file.display_name())
            {
                continue;
            }

            sources.push(ModSource {
                name: mod_file.display_name(),
                source_directory: mod_file.source_directory.clone(),
                origin: Some(crate::mod_io_discovery::ORIGIN_NAME.to_owned()),
                mod_io_id: mod_file.mod_id,
                dlc_directories: mod_file.dlc_directories.clone(),
            });
        }
    }

    /// `CountsAsActiveSource`.
    fn counts_as_active_source(&self, settings: &ScanSettings, name: &str) -> bool {
        let is_merged = settings
            .merged_mod_name
            .as_deref()
            .is_some_and(|merged| merged.eq_ignore_ascii_case(name));
        if is_merged {
            return false;
        }

        let disabled = settings.load_order.as_ref().is_some_and(|order| {
            order.mods.iter().any(|setting| {
                setting.mod_name.eq_ignore_ascii_case(name) && setting.is_enabled == Some(false)
            })
        });
        !disabled
    }

    /// `PlanModScans`: collect bundle requests first so the following step
    /// can read them together.
    fn plan_mod_scans(
        &mut self,
        game: &GamePaths,
        settings: &ScanSettings,
        mod_sources: &[ModSource],
        bundle_requests: &mut Vec<BundleScanRequest>,
        report: &(dyn Fn(i32, &str, Option<String>) + Sync),
    ) -> Vec<ModScanPlan> {
        let mut plans = Vec::new();

        for source in mod_sources {
            let all_files = walk_files(Path::new(&source.source_directory));

            let inputs = select_loose_script_inputs(&all_files).unwrap_or_else(|_| {
                crate::script_source_selection::LooseScriptInputs {
                    scripts: Vec::new(),
                    blobs: Vec::new(),
                }
            });
            let (scripts, blobs) = (inputs.scripts, inputs.blobs);

            let mut dlc_bundles: Vec<String> = Vec::new();
            for dlc_directory in &source.dlc_directories {
                if !Path::new(dlc_directory).is_dir() {
                    continue;
                }
                for path in walk_files(Path::new(dlc_directory)) {
                    if is_bundle_path(&path) {
                        dlc_bundles.push(path);
                    }
                }
            }

            let bundles = Self::select_bundled_text_bundle_paths(&all_files, &dlc_bundles);

            let mut mod_bundle_requests = Vec::new();
            let mut dlc_bundle_requests = Vec::new();

            if self.counts_as_active_source(settings, &source.name) && settings.check_scripts {
                self.script_count += scripts.len();
                self.blob_count += blobs.len();
            }

            if settings.check_bundles {
                Self::add_bundle_requests(
                    &source.name,
                    &bundles,
                    &dlc_bundles,
                    bundle_requests,
                    &mut mod_bundle_requests,
                    &mut dlc_bundle_requests,
                );
            }

            plans.push(ModScanPlan {
                source: source.clone(),
                scripts,
                blobs,
                bundle_requests: mod_bundle_requests,
                dlc_bundle_requests,
            });

            let percent = (plans.len() as f32 / mod_sources.len().max(1) as f32 * 10.0) as i32;
            report(
                percent,
                "Finding installed files",
                Some(source.name.clone()),
            );
        }

        plans
    }

    /// `AddBundleRequests`. A DLC bundle may also appear in the text-bundle
    /// list; its request is reused to avoid reading it twice.
    fn add_bundle_requests(
        mod_name: &str,
        bundles: &[String],
        dlc_bundles: &[String],
        all_requests: &mut Vec<BundleScanRequest>,
        mod_requests: &mut Vec<usize>,
        dlc_requests: &mut Vec<usize>,
    ) {
        let mut requests_by_path: HashMap<String, usize> = HashMap::new();

        for bundle_path in bundles {
            let index = all_requests.len();
            all_requests.push(BundleScanRequest {
                order: index as i32,
                mod_name: mod_name.to_owned(),
                bundle_path: bundle_path.clone(),
            });
            requests_by_path.insert(bundle_path.to_ascii_lowercase(), index);
            mod_requests.push(index);
        }

        for bundle_path in dlc_bundles {
            if let Some(&index) = requests_by_path.get(&bundle_path.to_ascii_lowercase()) {
                dlc_requests.push(index);
                continue;
            }

            let index = all_requests.len();
            all_requests.push(BundleScanRequest {
                order: index as i32,
                mod_name: mod_name.to_owned(),
                bundle_path: bundle_path.clone(),
            });
            requests_by_path.insert(bundle_path.to_ascii_lowercase(), index);
            dlc_requests.push(index);
        }
    }

    /// `ScanBundles`.
    fn scan_bundles(
        &mut self,
        settings: &ScanSettings,
        bundle_requests: &[BundleScanRequest],
        report: &(dyn Fn(i32, &str, Option<String>) + Sync),
    ) -> Vec<BundleScanResult> {
        if bundle_requests.is_empty() {
            return Vec::new();
        }

        let scanner = self
            .bundle_scanner
            .take()
            .unwrap_or_else(Self::create_default_bundle_scanner);
        let total = bundle_requests.len() as f32;
        let progress = |completed: usize, request: &BundleScanRequest| {
            let bundle_progress = 10 + (completed as f32 / total * 30.0) as i32;
            report(
                bundle_progress.min(40),
                "Reading bundle indexes",
                Some(request.mod_name.clone()),
            );
        };

        let results = match scanner.scan(
            bundle_requests,
            |path| crate::bundle_file::list_paths(path).map_err(|error| error.to_string()),
            Some(&progress),
        ) {
            Ok(results) => results,
            Err(error) => {
                self.blob_warnings
                    .push(format!("Bundle indexes could not be read: {error}"));
                return Vec::new();
            }
        };

        self.bundle_cache_hit_count = results.iter().filter(|result| result.cache_hit).count();
        self.bundle_cache_miss_count = results.len() - self.bundle_cache_hit_count;

        for result in &results {
            if self.counts_as_active_source(settings, &result.request.mod_name)
                && self
                    .counted_bundles
                    .insert(result.request.bundle_path.to_ascii_lowercase())
            {
                self.bundle_count += 1;
                self.xml_count += Self::count_xml_resources(&result.paths);
            }
        }

        results
    }

    /// `CreateDefaultBundleScanner`: a listing cache under the application
    /// base directory. Without an application base the cache is disabled.
    fn create_default_bundle_scanner() -> BundleScanCoordinator {
        BundleScanCoordinator::new(None)
    }

    /// `ReadModContent`.
    fn read_mod_content(
        &mut self,
        settings: &ScanSettings,
        mod_plans: &[ModScanPlan],
        bundle_results: &[BundleScanResult],
        xml_definitions: &mut Vec<XmlOverrideDefinition>,
        report: &(dyn Fn(i32, &str, Option<String>) + Sync),
    ) {
        let start_progress = if bundle_results.is_empty() { 10 } else { 40 };
        let phase = "Reading script and XML definitions";
        report(start_progress, phase, None);

        let total = mod_plans.len().max(1) as f32;
        for (mod_number, plan) in mod_plans.iter().enumerate() {
            let progress_value = start_progress
                + ((mod_number as f32 / total) * (80 - start_progress) as f32) as i32;
            report(progress_value, phase, Some(plan.source.name.clone()));

            if settings.check_scripts {
                self.read_script_files(plan);
            }

            for request_index in &plan.bundle_requests {
                let result = &bundle_results[*request_index];
                self.add_mod_files_from_paths(
                    &result.paths,
                    CategoryId::BundleText,
                    &plan.source,
                    Some(&result.request.bundle_path),
                );
            }

            for request_index in &plan.dlc_bundle_requests {
                let result = &bundle_results[*request_index];
                self.add_dlc_bundle_resources(
                    &result.paths,
                    &plan.source,
                    &result.request.bundle_path,
                );
                self.read_dlc_bundle_definitions(result, &plan.source, xml_definitions);
            }
        }
    }

    /// `ReadScriptFiles` (non-semantic path).
    fn read_script_files(&mut self, plan: &ModScanPlan) {
        self.add_mod_files_from_paths(&plan.scripts, CategoryId::Script, &plan.source, None);
        self.add_opaque_rs_blobs(&plan.blobs, &plan.source);
    }

    /// `AddOpaqueRsBlobs`: builds without symbol analysis can only report
    /// blob conflicts at file level.
    fn add_opaque_rs_blobs(&mut self, blob_paths: &[String], source: &ModSource) {
        let Some(blob_path) = blob_paths.first() else {
            return;
        };

        if blob_path.trim().is_empty() {
            return;
        }

        const CONFLICT_KEY: &str = "precompiled.rsblob";
        let conflict_index = self.get_or_create_file(CONFLICT_KEY, None);
        let file = &mut self.files[conflict_index];
        file.set_indexed_category_override(Some(CategoryId::PrecompiledScript));
        file.load_order = self.current_load_order.clone();

        if !file.contains_mod(&source.name) {
            file.mods.push(FileHash {
                name: source.name.clone(),
                source_directory: source
                    .origin
                    .is_none()
                    .then(|| source.source_directory.clone()),
                source_file_path: Some(blob_path.clone()),
                origin: source.origin.clone(),
                mod_io_id: source.mod_io_id,
                ..FileHash::default()
            });
        }
    }

    /// `AddDlcBundleResources`. Two sources can share a display name, so the
    /// origin is included when recording who supplies a resource.
    fn add_dlc_bundle_resources(
        &mut self,
        resource_paths: &[String],
        source: &ModSource,
        bundle_path: &str,
    ) {
        for resource_path in resource_paths {
            let index_key = Self::get_dlc_bundle_resource_index_key(resource_path);
            let file_index = self.get_or_create_file(&index_key, Some(bundle_path));
            let file = &mut self.files[file_index];
            file.set_indexed_category_override(Some(CategoryId::DlcBundleResource));
            file.load_order = self.current_load_order.clone();

            let already_recorded = file.mods.iter().any(|indexed| {
                indexed.name.eq_ignore_ascii_case(&source.name)
                    && indexed.mod_io_id == source.mod_io_id
                    && match (&indexed.origin, &source.origin) {
                        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
                        (None, None) => true,
                        _ => false,
                    }
            });

            if already_recorded {
                continue;
            }

            file.mods.push(FileHash {
                name: source.name.clone(),
                bundle_name: Some(path_file_name(bundle_path)),
                source_directory: source
                    .origin
                    .is_none()
                    .then(|| source.source_directory.clone()),
                source_file_path: Some(bundle_path.to_owned()),
                origin: source.origin.clone(),
                mod_io_id: source.mod_io_id,
                runtime_order_name: Some(source.name.clone()),
                ..FileHash::default()
            });
        }
    }

    /// `ReadDlcBundle`: keep the resource list when XML analysis fails; other
    /// bundle conflicts can still be found.
    fn read_dlc_bundle_definitions(
        &mut self,
        result: &BundleScanResult,
        source: &ModSource,
        xml_definitions: &mut Vec<XmlOverrideDefinition>,
    ) {
        let bundle_path = &result.request.bundle_path;
        let template = XmlOverrideSource {
            mod_name: source.name.clone(),
            bundle_path: bundle_path.clone(),
            resource_path: String::new(),
            dlc_name: String::new(),
            source_directory: source
                .origin
                .is_none()
                .then(|| source.source_directory.clone()),
            origin: source.origin.clone(),
            mod_io_id: source.mod_io_id,
        };

        let batch = match read_bundle_best_effort(bundle_path, result.paths.iter(), &template) {
            Ok(batch) => batch,
            Err(error) => {
                self.xml_override_warnings.push(format!(
                    "{}: {} XML overrides were skipped ({error})",
                    source.name,
                    path_file_name(bundle_path)
                ));
                return;
            }
        };

        for issue in &batch.issues {
            let formatted = format_resource_issue(&issue.source, &issue.error);
            self.xml_override_warnings.push(formatted.clone());
            self.invalid_xml_warnings.push(formatted);
        }

        xml_definitions.extend(batch.definitions);
    }

    /// `CompareXmlDefinitions`.
    fn compare_xml_definitions(&mut self, game: &GamePaths, definitions: &[XmlOverrideDefinition]) {
        let vanilla = self.read_vanilla_items(game, definitions);

        let (vanilla_keys, categories) = match &vanilla {
            Some(catalog) => (
                Some(catalog.folded_keys().cloned().collect::<Vec<_>>()),
                Some(XmlItemCategories::from(catalog)),
            ),
            None => (None, None),
        };
        let vanilla_known = vanilla.is_some();
        self.set_xml_definition_declarations(definitions, vanilla_keys.as_deref(), vanilla_known);
        let conflicts = analyze_xml_override_definitions(definitions, categories.as_ref());
        self.add_xml_override_conflicts(&conflicts);
    }

    /// `ReadVanillaItems`.
    fn read_vanilla_items(
        &mut self,
        game: &GamePaths,
        definitions: &[XmlOverrideDefinition],
    ) -> Option<crate::vanilla_xml_item_definitions::XmlItemCatalog> {
        let needs_catalog = definitions.iter().any(|definition| {
            definition.key.definition_type.eq_ignore_ascii_case("item")
                || definition.equipment_variants.is_some()
        });
        if !needs_catalog {
            return None;
        }

        let game_directory = game.game_directory()?;
        match read_catalog_from_directory(game_directory) {
            Ok(catalog) => catalog,
            Err(error) => {
                self.xml_override_warnings
                    .push(format!("XML item definition lookup was skipped: {error}"));
                None
            }
        }
    }

    /// `SetXmlDefinitionDeclarations`.
    pub fn set_xml_definition_declarations(
        &mut self,
        definitions: &[XmlOverrideDefinition],
        vanilla_keys: Option<&[String]>,
        vanilla_known: bool,
    ) {
        self.vanilla_xml_item_keys = vanilla_keys
            .map(|keys| keys.iter().map(|key| fold_key(key)).collect())
            .unwrap_or_default();
        self.vanilla_xml_items_known = vanilla_known;

        let mut source_counts: HashMap<String, HashSet<String>> = HashMap::new();
        for definition in definitions {
            let folded = fold_key(&definition.key.comparison_key());
            source_counts
                .entry(folded)
                .or_default()
                .insert(definition.source.mod_name.to_ascii_lowercase());
        }
        self.xml_definition_source_counts = source_counts
            .into_iter()
            .map(|(key, mods)| (key, mods.len()))
            .collect();

        self.xml_definition_order_inputs =
            crate::xml_definition_order_diagnostics::create_xml_definition_order_inputs(
                definitions,
            );

        let context_updates: Vec<(Option<bool>, usize)> = self
            .xml_definition_order_inputs
            .iter()
            .flat_map(|input| {
                input.mods.iter().map(|source| {
                    let key = source.xml_override_info.key.comparison_key();
                    (
                        self.add_xml_definition_context_known(&key),
                        self.xml_definition_source_count(&key),
                    )
                })
            })
            .collect();

        for (input, updates) in self
            .xml_definition_order_inputs
            .iter_mut()
            .zip(context_updates)
        {
            for source in &mut input.mods {
                source.xml_override_info.has_vanilla_definition = updates.0;
                source.xml_override_info.definition_source_count = updates.1;
            }
        }
    }

    /// `AddXmlDefinitionContext.HasVanillaDefinition`.
    fn add_xml_definition_context_known(&self, comparison_key: &str) -> Option<bool> {
        if !self.vanilla_xml_items_known {
            return None;
        }
        Some(
            self.vanilla_xml_item_keys
                .contains(&fold_key(comparison_key)),
        )
    }

    fn xml_definition_source_count(&self, comparison_key: &str) -> usize {
        self.xml_definition_source_counts
            .get(&fold_key(comparison_key))
            .copied()
            .unwrap_or_default()
    }

    /// `AddXmlOverrideConflicts`.
    pub fn add_xml_override_conflicts(&mut self, conflicts: &[XmlOverrideConflict]) {
        for conflict in conflicts {
            let Some(first_source) = conflict.sources.first() else {
                continue;
            };

            let mut file = crate::mod_file::ModFile::new(
                conflict.display_path(),
                Some(&first_source.source.bundle_path),
            );
            file.set_indexed_category_override(Some(CategoryId::XmlDefinitionOverride));
            file.load_order = self.current_load_order.clone();

            for source in &conflict.sources {
                let value_description = if conflict.is_whole_definition_replacement {
                    format!(
                        "on_conflict={}; whole definition participates",
                        source.conflict_mode
                    )
                } else {
                    format!(
                        "{} = {}",
                        conflict.parameter.trim_start_matches('@'),
                        source.value
                    )
                };

                let runtime_order_name = if source.source.origin.is_none()
                    && !source.source.dlc_name.trim().is_empty()
                {
                    source.source.dlc_name.clone()
                } else {
                    source.source.mod_name.clone()
                };

                let info = XmlOverrideTooltipInfo {
                    key: conflict.key.clone(),
                    parameter: conflict.parameter.clone(),
                    value: source.value.clone(),
                    is_whole_definition_conflict: conflict.is_whole_definition_replacement,
                    policies: if source.conflict_modes.is_empty() {
                        vec![source.conflict_mode.clone()]
                    } else {
                        source.conflict_modes.clone()
                    },
                    equipment_variants: source.equipment_variants.clone(),
                    declaration_count: source.declaration_count,
                    has_vanilla_definition: self
                        .add_xml_definition_context_known(&conflict.key.comparison_key()),
                    definition_source_count: self
                        .xml_definition_source_count(&conflict.key.comparison_key()),
                    variant_competitions: conflict.variant_competitions.clone(),
                    variant_definition_type: source.variant_definition_type.clone(),
                };

                file.mods.push(FileHash {
                    name: source.source.mod_name.clone(),
                    bundle_name: Some(path_file_name(&source.source.bundle_path)),
                    source_directory: source.source.source_directory.clone(),
                    source_file_path: Some(source.source.bundle_path.clone()),
                    origin: source.source.origin.clone(),
                    mod_io_id: source.source.mod_io_id,
                    runtime_order_name: Some(runtime_order_name),
                    conflict_detail: Some(format!(
                        "{}\n{}",
                        value_description,
                        source.resource_paths.join("\n")
                    )),
                    xml_override_info: Some(info),
                    ..FileHash::default()
                });
            }

            let folded = file.relative_path.to_ascii_lowercase();
            self.files.push(file);
            let index = self.files.len() - 1;
            self.files_by_relative_path.insert(folded, index);
        }
    }

    /// `GetOrAddSemanticSource` file creation half: creates (or finds) the
    /// indexed record for a key and returns its index.
    fn get_or_create_file(&mut self, key: &str, bundle_path: Option<&str>) -> usize {
        let folded = key.to_ascii_lowercase();
        if let Some(&index) = self.files_by_relative_path.get(&folded) {
            return index;
        }

        let file = crate::mod_file::ModFile::new(key, bundle_path);
        self.files.push(file);
        let index = self.files.len() - 1;
        self.files_by_relative_path.insert(folded, index);
        index
    }

    /// `AddModFilesFromPaths`.
    fn add_mod_files_from_paths(
        &mut self,
        file_paths: &[String],
        category: CategoryId,
        source: &ModSource,
        bundle_path: Option<&str>,
    ) {
        for file_path in file_paths {
            let relative_path = match category {
                CategoryId::Script => relative_mod_script_path(&source.source_directory, file_path),
                CategoryId::BundleText => file_path.clone(),
                _ => continue,
            };

            let folded = relative_path.to_ascii_lowercase();
            let file_index = match self.files_by_relative_path.get(&folded) {
                Some(&index) => index,
                None => {
                    let mut file = crate::mod_file::ModFile::new(&relative_path, bundle_path);
                    file.load_order = self.current_load_order.clone();
                    self.files.push(file);
                    let index = self.files.len() - 1;
                    self.files_by_relative_path.insert(folded, index);
                    index
                }
            };

            let file = &mut self.files[file_index];
            file.mods.push(FileHash {
                name: source.name.clone(),
                bundle_name: bundle_path.map(path_file_name),
                source_directory: source
                    .origin
                    .is_none()
                    .then(|| source.source_directory.clone()),
                origin: source.origin.clone(),
                mod_io_id: source.mod_io_id,
                ..FileHash::default()
            });
        }
    }
}

fn walk_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                files.push(path.to_string_lossy().into_owned());
            }
        }
    }

    files.sort();
    files
}

/// `Path.GetRelativePath(source.SourceDirectory + ModScriptBase, filePath)`.
fn relative_mod_script_path(source_directory: &str, file_path: &str) -> String {
    let scripts_root = PathBuf::from(source_directory).join(mod_script_base());
    let Ok(relative) = Path::new(file_path).strip_prefix(&scripts_root) else {
        return file_path.to_owned();
    };
    relative.to_string_lossy().into_owned()
}

fn path_file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_io_discovery::ModIoDiscovery;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-index-{tag}-{}-{id}", std::process::id()))
    }

    pub struct GameFixture {
        base: PathBuf,
    }

    impl GameFixture {
        pub fn new(tag: &str) -> Self {
            let base = unique_root(tag);
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("game/Mods")).unwrap();
            std::fs::create_dir_all(base.join("game/DLC")).unwrap();
            Self { base }
        }

        pub fn game(&self) -> GamePaths {
            GamePaths::for_folders(
                Some(self.base.join("game").to_str().unwrap()),
                self.base.join("game/Mods").to_str().unwrap(),
                self.base.join("vanilla").to_str().unwrap(),
            )
        }
    }

    impl Drop for GameFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn conventional_sources_skip_ignored_names_and_official_dlc() {
        let fixture = GameFixture::new("sources");
        let mods = fixture.base.join("game/Mods");
        for name in ["modA", "MODB", "scripts", "ModC"] {
            std::fs::create_dir_all(mods.join(name)).unwrap();
        }
        // A custom DLC folder and an official one.
        std::fs::create_dir_all(fixture.base.join("game/DLC/DLCcustom")).unwrap();
        std::fs::create_dir_all(fixture.base.join("game/DLC/ep1")).unwrap();
        let game = fixture.game();

        let index = ModFileIndex::default();
        let mut ignored = HashSet::new();
        ignored.insert("ModC".to_owned());

        let sources = index.conventional_mod_sources(&game, &ignored);
        let names: Vec<String> = sources.iter().map(|source| source.name.clone()).collect();
        assert_eq!(names, vec!["modA", "MODB", "DLCcustom"]);
        assert_eq!(
            sources
                .iter()
                .find(|source| source.name == "DLCcustom")
                .unwrap()
                .dlc_directories
                .len(),
            1
        );
    }

    #[test]
    fn bundled_text_paths_exclude_dlc_bundles_case_insensitively() {
        let all = vec![
            r"m\content\bundles\a.BUNDLE".to_owned(),
            r"m\dlc\b.bundle".to_owned(),
            r"m\content\scripts\x.ws".to_owned(),
        ];
        let dlc = vec![r"M\DLC\B.BUNDLE".to_owned()];
        let selected = ModFileIndex::select_bundled_text_bundle_paths(&all, &dlc);
        assert_eq!(selected, vec![r"m\content\bundles\a.BUNDLE"]);
    }

    #[test]
    fn bundle_requests_reuse_deduplicated_paths() {
        let mut all = Vec::new();
        let mut mod_requests = Vec::new();
        let mut dlc_requests = Vec::new();
        ModFileIndex::add_bundle_requests(
            "modA",
            &[r"m\content\bundles\shared.bundle".to_owned()],
            &[r"M\CONTENT\BUNDLES\SHARED.BUNDLE".to_owned()],
            &mut all,
            &mut mod_requests,
            &mut dlc_requests,
        );

        // The DLC list reuses the text-bundle request.
        assert_eq!(all.len(), 1);
        assert_eq!(mod_requests, vec![0]);
        assert_eq!(dlc_requests, vec![0]);
        assert_eq!(all[0].order, 0);
        assert_eq!(all[0].mod_name, "modA");
    }

    #[test]
    fn mod_io_sources_honor_enabled_state_and_ignore_rules() {
        let base = unique_root("modio");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("active/content")).unwrap();
        std::fs::create_dir_all(base.join("no-priority/content")).unwrap();
        std::fs::create_dir_all(base.join("disabled/content")).unwrap();

        let installed = vec![
            ModIoInstalledMod {
                mod_id: 11,
                folder_name: "active".to_owned(),
                source_directory: base.join("active").to_string_lossy().into_owned(),
                is_enabled: Some(true),
                priority: Some(2),
                ..ModIoInstalledMod::default()
            },
            ModIoInstalledMod {
                mod_id: 12,
                folder_name: "no-priority".to_owned(),
                source_directory: base.join("no-priority").to_string_lossy().into_owned(),
                is_enabled: Some(true),
                ..ModIoInstalledMod::default()
            },
            ModIoInstalledMod {
                mod_id: 13,
                folder_name: "disabled".to_owned(),
                source_directory: base.join("disabled").to_string_lossy().into_owned(),
                is_enabled: Some(false),
                priority: Some(1),
                ..ModIoInstalledMod::default()
            },
        ];

        let active = ModFileIndex::select_active_mod_io_mods(&installed);
        assert_eq!(active.len(), 1);

        let mut sources = Vec::new();
        let mut ignored = HashSet::new();
        ignored.insert("active [Mod.io #11]".to_owned());
        ModFileIndex::add_mod_io_sources(&mut sources, &active, &ignored);
        assert!(sources.is_empty());

        let mut sources = Vec::new();
        ModFileIndex::add_mod_io_sources(&mut sources, &active, &HashSet::new());
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].origin.as_deref(), Some("Mod.io"));
        assert_eq!(sources[0].mod_io_id, 11);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn build_registers_scripts_bundles_and_dlc_resources() {
        let fixture = GameFixture::new("build");
        let mods = fixture.base.join("game/Mods");
        let mod_a = mods.join("modA");
        let mod_b = mods.join("modB");
        std::fs::create_dir_all(mod_a.join("content/scripts")).unwrap();
        std::fs::create_dir_all(mod_b.join("content/scripts")).unwrap();
        std::fs::create_dir_all(mod_a.join("content/bundles")).unwrap();
        std::fs::create_dir_all(mod_a.join("dlc/dlcX/content")).unwrap();

        std::fs::write(mod_a.join("content/scripts/player.ws"), b"").unwrap();
        std::fs::write(mod_b.join("content/scripts/player.ws"), b"").unwrap();
        std::fs::write(mod_a.join("content/scripts/unique.ws"), b"").unwrap();
        std::fs::write(mod_a.join("content/bundles/base.rsblob"), b"").unwrap();
        std::fs::write(mod_a.join("dlc/dlcX/resource.file"), b"").unwrap();

        let game = fixture.game();
        let settings = ScanSettings {
            check_scripts: true,
            check_bundles: false,
            merged_mod_name: None,
            ignore_mod_names: Vec::new(),
            load_order: None,
        };

        let mut index = ModFileIndex::default();
        index.build(&game, &settings, &[], None);

        assert_eq!(index.mod_count, 2);
        assert_eq!(index.script_count, 3);
        assert_eq!(index.blob_count, 1);
        assert!(index.scan_completed);

        // Two mods provide the same loose script.
        let player = index
            .files
            .iter()
            .find(|file| file.relative_path == "player.ws")
            .expect("player.ws registered");
        assert_eq!(player.category(), CategoryId::Script);
        assert!(player.has_conflict().unwrap());
        assert_eq!(index.conflicts().len(), 1);

        // The unique script has no conflict.
        let unique = index
            .files
            .iter()
            .find(|file| file.relative_path == "unique.ws")
            .unwrap();
        assert!(!unique.has_conflict().unwrap());

        // The opaque rsblob record is registered once at the file level.
        let blob = index
            .files
            .iter()
            .find(|file| file.relative_path == "precompiled.rsblob")
            .expect("opaque rsblob record");
        assert_eq!(blob.category(), CategoryId::PrecompiledScript);
        assert_eq!(blob.mods.len(), 1);

        // Reset clears everything.
        index.reset_index();
        assert!(index.files.is_empty());
        assert!(!index.scan_completed);
    }

    #[test]
    fn merged_mod_name_never_counts_as_active() {
        let fixture = GameFixture::new("merged");
        let mods = fixture.base.join("game/Mods");
        let merged = mods.join("mod0000_MergedCompiled");
        std::fs::create_dir_all(merged.join("content/scripts")).unwrap();
        std::fs::write(merged.join("content/scripts/x.ws"), b"").unwrap();

        let game = fixture.game();
        let settings = ScanSettings {
            check_scripts: true,
            merged_mod_name: Some("mod0000_mergedcompiled".to_owned()),
            ..ScanSettings::default()
        };

        let mut index = ModFileIndex::default();
        index.build(&game, &settings, &[], None);

        assert_eq!(index.mod_count, 1);
        // The merged mod's files are registered but never count as active.
        assert_eq!(index.script_count, 0);
        assert_eq!(index.files.len(), 1);
        assert_eq!(index.files[0].mods.len(), 1);
    }

    #[test]
    fn dlc_bundle_resources_index_by_key_and_record_origins() {
        // Registration is driven through build with a real bundle; without
        // bundles only the key format is exercised here.
        assert_eq!(
            ModFileIndex::get_dlc_bundle_resource_index_key(r"content\item.csv"),
            "DLC Bundle Resource\0content\\item.csv"
        );
        assert_eq!(
            ModFileIndex::count_xml_resources(&[
                r"a\one.xml".to_owned(),
                r"A\ONE.XML".to_owned(),
                r"b\two.txt".to_owned(),
            ]),
            1
        );
    }

    #[test]
    fn mod_io_discovery_feeds_the_index() {
        let fixture = GameFixture::new("modio-build");
        let storage = fixture.base.join("modio-storage");
        let game_storage = storage.join("8254");
        std::fs::create_dir_all(game_storage.join("metadata")).unwrap();
        std::fs::create_dir_all(game_storage.join("metadata")).unwrap();

        let package = fixture.base.join("modio-package");
        std::fs::create_dir_all(package.join("mods/payload/content/scripts")).unwrap();
        std::fs::write(package.join("mods/payload/content/scripts/p.ws"), b"").unwrap();

        std::fs::write(
            game_storage.join("metadata/state.json"),
            format!(
                r#"{{"Mods":[{{"ID":77,"PathOnDisk":"{}","Profile":{{"name":"Modio Title"}}}}]}}"#,
                package.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();

        let config = fixture.base.join("modioModsConfig.json");
        std::fs::write(
            &config,
            r#"{"mod":{"modID":77,"isEnabled":true,"priority":1}}"#,
        )
        .unwrap();

        let discovery = ModIoDiscovery::new(storage.to_str(), config.to_str().unwrap());
        let discovered = discovery.discover();
        assert_eq!(discovered.len(), 1);

        let game = fixture.game();
        let settings = ScanSettings {
            check_scripts: true,
            ..ScanSettings::default()
        };
        let mut index = ModFileIndex::default();
        index.build(&game, &settings, &discovered, None);

        assert_eq!(index.mod_count, 1);
        assert_eq!(index.script_count, 1);
        assert_eq!(index.files.len(), 1);
        assert_eq!(index.files[0].mods[0].name, "payload [Mod.io #77]");
        assert_eq!(index.files[0].mods[0].origin.as_deref(), Some("Mod.io"));
    }
}

fn fold_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut uppercase = character.to_uppercase();
            let first = uppercase.next().unwrap_or(character);
            if uppercase.next().is_none() {
                first
            } else {
                character
            }
        })
        .collect()
}

/// `XmlOverrideConflictAnalyzer.FormatResourceIssue` counterpart.
///
/// The mismatched-tag explanation parsing of the original reads .NET XML
/// exception text; quick-xml errors carry their own message, which is used
/// verbatim here.
pub fn format_resource_issue(source: &XmlOverrideSource, error: &XmlOverrideReadError) -> String {
    match error {
        XmlOverrideReadError::InvalidXml {
            message,
            line,
            column,
        } => format!(
            "Invalid XML — {}\n{}\nline {}, column {}\n{}",
            source.mod_name, source.resource_path, line, column, message
        ),
        other => format!(
            "Invalid XML — {}\n{}\n{}",
            source.mod_name, source.resource_path, other
        ),
    }
}

#[cfg(test)]
mod xml_compare_tests {
    use super::*;
    use crate::xml_equipment_variant_analysis::XmlOverrideDefinitionKey;
    use tests::GameFixture;

    fn item_definition(mod_name: &str, identity: &str, policy: &str) -> XmlOverrideDefinition {
        let mut definition = XmlOverrideDefinition::new(
            XmlOverrideDefinitionKey {
                context: "Normal".to_owned(),
                container: "items".to_owned(),
                definition_type: "item".to_owned(),
                identity: identity.to_owned(),
            },
            policy,
            crate::xml_equipment_variant_analysis::XmlParameterMap::default(),
        );
        definition.source = XmlOverrideSource {
            mod_name: mod_name.to_owned(),
            bundle_path: r"modX\content\bundles\base.bundle".to_owned(),
            resource_path: r"content\xml\items.xml".to_owned(),
            dlc_name: String::new(),
            source_directory: None,
            origin: None,
            mod_io_id: 0,
        };
        definition
    }

    #[test]
    fn conflicts_register_xml_override_records_with_context() {
        let mut index = ModFileIndex::default();
        index.set_xml_definition_declarations(
            &[
                item_definition("modA", "sword", "default"),
                item_definition("modB", "sword", "extend"),
            ],
            Some(&["Normal\u{1f}items\u{1f}item\u{1f}sword".to_owned()]),
            true,
        );
        assert_eq!(
            index.xml_definition_source_count("Normal\u{1f}items\u{1f}item\u{1f}sword"),
            2
        );
        assert_eq!(
            index.add_xml_definition_context_known("Normal\u{1f}items\u{1f}item\u{1f}sword"),
            Some(true)
        );
        assert_eq!(
            index.add_xml_definition_context_known("Normal\u{1f}items\u{1f}item\u{1f}other"),
            Some(false)
        );

        // A whole-definition replacement conflicts without shared parameters.
        let conflicts = analyze_xml_override_definitions(
            &[
                item_definition("modA", "sword", "replace"),
                item_definition("modB", "sword", "default"),
            ],
            None,
        );
        assert!(!conflicts.is_empty());
        assert!(conflicts[0].is_whole_definition_replacement);

        index.add_xml_override_conflicts(&conflicts);
        assert_eq!(index.files.len(), conflicts.len());

        let record = &index.files[0];
        assert_eq!(record.category(), CategoryId::XmlDefinitionOverride);
        assert!(record.mods.len() >= 2);
        assert!(record.mods[0]
            .conflict_detail
            .as_deref()
            .is_some_and(|detail| detail.contains('\n')));
        assert_eq!(
            record.mods[0]
                .xml_override_info
                .as_ref()
                .unwrap()
                .has_vanilla_definition,
            Some(true)
        );
    }

    #[test]
    fn unknown_vanilla_state_leaves_the_context_unknown() {
        let mut index = ModFileIndex::default();
        index.set_xml_definition_declarations(
            &[item_definition("modA", "sword", "default")],
            None,
            false,
        );
        assert_eq!(
            index.add_xml_definition_context_known("Normal\u{1f}items\u{1f}item\u{1f}sword"),
            None
        );
        assert_eq!(
            index.xml_definition_source_count("Normal\u{1f}items\u{1f}item\u{1f}sword"),
            1
        );
    }

    #[test]
    fn vanilla_catalog_is_only_read_for_item_or_variant_definitions() {
        let fixture = GameFixture::new("vanilla-gate");
        let game = fixture.game();
        let mut index = ModFileIndex::default();

        // A non-item definition never triggers the vanilla lookup.
        let ability = item_definition("modA", "sword", "default");
        let mut ability = ability;
        ability.key.definition_type = "ability".to_owned();
        assert!(index.read_vanilla_items(&game, &[ability]).is_none());

        // With no bundles in the game directory the lookup yields nothing.
        assert!(index
            .read_vanilla_items(&game, &[item_definition("modA", "sword", "default")])
            .is_none());
        assert!(index.xml_override_warnings.is_empty());
    }

    #[test]
    fn resource_issues_are_formatted_like_the_csharp_shape() {
        let source = XmlOverrideSource {
            mod_name: "modA".to_owned(),
            resource_path: r"content\items.xml".to_owned(),
            ..XmlOverrideSource::default()
        };
        let error = XmlOverrideReadError::InvalidXml {
            message: "mismatched tag".to_owned(),
            line: 3,
            column: 7,
        };
        let formatted = format_resource_issue(&source, &error);
        assert!(formatted.starts_with("Invalid XML — modA\ncontent\\items.xml\nline 3, column 7\n"));
    }
}
