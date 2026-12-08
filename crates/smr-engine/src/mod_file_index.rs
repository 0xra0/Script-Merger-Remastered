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

use crate::blob_dependency_analysis::{
    analyze_blob_dependencies, BlobDependencyMetadata, BlobDependencySource, BlobDependencySymbol,
    BlobDependencyTypeParent,
};
use crate::enum_conflict_analysis::added_members;
use crate::mod_io_discovery::{ModIoDiscovery, ModIoInstalledMod};
use crate::official_game_content::is_official_dlc_directory_name;
use crate::rsblob_symbol_reader::RsBlobSymbolReader;
use crate::scoped_member_type_resolution::{resolve_scoped_member_types, ScopedMemberTypeSource};
use crate::script_source_selection::select_loose_script_inputs;
use crate::script_symbol_cache::{
    RsBlobSymbolCache, RsBlobSymbolCacheResult, ScriptSemanticSymbol, ScriptSymbolParseResult,
};
use crate::script_symbols::{script_symbol_key, ScriptSymbolKind};
use crate::vanilla_xml_item_definitions::{
    is_item_xml as is_item_xml_path, read_catalog_from_directory,
};
use crate::witcher_script_symbol_reader::{
    WitcherScriptFunctionSymbol, WitcherScriptSymbolReadOptions, WitcherScriptSymbolReader,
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
use wscompiler_core::ast::Item;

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
    /// The `mods.settings` path the load-order snapshot came from; the
    /// preflight records it as the merge workspace's settings identity.
    pub settings_path: Option<String>,
}

/// `ConflictScanProgress` — the phase/action pair the C# worker reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictScanProgress {
    pub phase: String,
    pub current_action: String,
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
    current_settings_path: Option<String>,

    pub blob_warnings: Vec<String>,
    pub xml_override_warnings: Vec<String>,
    pub invalid_xml_warnings: Vec<String>,
    vanilla_xml_item_keys: HashSet<String>,
    vanilla_xml_items_known: bool,
    xml_definition_source_counts: HashMap<String, usize>,
    xml_definition_order_inputs: Vec<XmlDefinitionOrderInput>,

    /// Whether the semantic `.rsblob`/loose symbol phases run. `false`
    /// mirrors the C# build without `RSBLOB_SEMANTIC_ANALYSIS`.
    pub semantic_analysis: bool,
    rsblob_symbol_cache: Option<RsBlobSymbolCache>,
    pub loose_script_symbol_count: usize,
    pub blob_symbol_count: usize,
    pub rsblob_cache_hit_count: usize,
    pub rsblob_cache_miss_count: usize,
    pub script_symbol_warnings: Vec<String>,
    dependency_sources: Vec<BlobDependencySource>,
    loose_dependency_sources: Vec<BlobDependencySource>,
    dependency_types: HashSet<String>,
    dependency_functions: HashSet<String>,
    vanilla_files_by_symbol: HashMap<String, String>,
    dependency_enums: HashMap<String, HashMap<String, i32>>,
    dependency_baseline_ready: bool,
    scoped_field_types: HashMap<String, String>,
    scoped_type_parents: HashMap<String, String>,
    vanilla_symbols_by_path: HashMap<String, Vec<WitcherScriptFunctionSymbol>>,
    enum_definitions: Vec<(
        crate::blob_dependency_analysis::BlobDependencyEnumDefinition,
        ModSource,
    )>,
    include_scoped_members: bool,
    scan_scripts_directory: Option<String>,
    current_settings: ScanSettings,
    current_game_directory: Option<String>,
    current_mods_directory: Option<String>,

    /// `MergePreflight`: the semantic merge-check scan produced after the
    /// index scan. The C# also attaches the scan to each scanned `ModFile`;
    /// the Rust port exposes it through `merge_preflight_for` instead
    /// (documented difference).
    pub merge_preflight: Option<Box<crate::blob_merge_preflight_scan::BlobMergePreflightScan>>,
    /// The previous scan passed to the next build for reuse.
    previous_preflight: Option<Box<crate::blob_merge_preflight_scan::BlobMergePreflightScan>>,
    /// `preflightCacheDirectory`.
    pub preflight_cache_directory: Option<String>,
}

impl ModFileIndex {
    pub fn new(bundle_scanner: Option<BundleScanCoordinator>) -> Self {
        let mut index = Self {
            bundle_scanner,
            semantic_analysis: true,
            ..Self::default()
        };
        index.ensure_rsblob_cache();
        index
    }

    /// `ForgetMergeChecks`.
    pub fn forget_merge_checks(&mut self) {
        if let Some(preflight) = &mut self.merge_preflight {
            preflight.invalidate();
        }
        self.merge_preflight = None;
        self.scan_completed = false;
    }

    /// The merge-check scan results for one indexed file, mirroring the C#
    /// `ModFile.MergePreflight` attachment for precompiled-script files.
    pub fn merge_preflight_for(
        &self,
        file_index: usize,
    ) -> Option<&crate::blob_merge_preflight_scan::BlobMergePreflightScan> {
        let file = self.files.get(file_index)?;
        if file.category() != CategoryId::PrecompiledScript {
            return None;
        }
        if !file
            .mods
            .iter()
            .any(|source| source.has_precompiled_script_definition())
        {
            return None;
        }
        let scan = self.merge_preflight.as_deref()?;
        if scan.files.iter().any(|scanned| {
            scanned
                .relative_path
                .eq_ignore_ascii_case(&file.relative_path)
        }) {
            Some(scan)
        } else {
            None
        }
    }

    /// Attach a fresh load-order snapshot so later conflict decisions and
    /// merge checks use it, like the C# `Func<CustomLoadOrder>` reference.
    pub fn set_load_order_snapshot(&mut self, snapshot: LoadOrderSnapshot) {
        self.current_load_order = Some(snapshot);
    }

    /// `ResetIndex`.
    pub fn reset_index(&mut self) {
        self.files.clear();
        self.files_by_relative_path.clear();
        self.script_count = 0;
        self.xml_count = 0;
        self.xml_definition_count = 0;
        self.scan_completed = false;
        self.merge_preflight = None;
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
        self.dependency_sources.clear();
        self.loose_dependency_sources.clear();
        self.dependency_types.clear();
        self.dependency_functions.clear();
        self.vanilla_files_by_symbol.clear();
        self.dependency_enums.clear();
        self.dependency_baseline_ready = false;
        self.scoped_field_types.clear();
        self.scoped_type_parents.clear();
        self.vanilla_symbols_by_path.clear();
        self.enum_definitions.clear();
        self.include_scoped_members = false;
        self.loose_script_symbol_count = 0;
        self.blob_symbol_count = 0;
        self.rsblob_cache_hit_count = 0;
        self.rsblob_cache_miss_count = 0;
        self.script_symbol_warnings.clear();
        self.current_game_directory = None;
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
        self.current_settings_path = settings.settings_path.clone();
        self.current_settings = settings.clone();
        self.scan_scripts_directory = game.scripts_directory();
        self.current_game_directory = game.game_directory().map(str::to_owned);
        self.current_mods_directory = game.mods_directory();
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

        if self.semantic_analysis {
            if let Err(message) = self.resolve_scoped_member_types_pass() {
                self.script_symbol_warnings.push(message);
            }
            self.add_enum_additions();
        }

        self.xml_definition_count = xml_definitions.len();
        self.compare_xml_definitions(game, &xml_definitions);

        if self.semantic_analysis {
            report(85, "Planning precompiled script resolutions", None);
            self.prepare_merge_checks(discovered_mod_io);
        }

        self.scan_completed = true;
        report(90, "Preparing conflict results", None);
    }

    /// `PrepareMergeChecks`: run the semantic preflight scan when a
    /// precompiled-script conflict exists, otherwise prune recovered scripts
    /// against the applied inventory.
    pub fn prepare_merge_checks(&mut self, discovered_mod_io: &[ModIoInstalledMod]) {
        let has_compiled_conflict = self.files.iter().any(|file| {
            file.category() == CategoryId::PrecompiledScript
                && file.mods.len() > 1
                && file
                    .mods
                    .iter()
                    .any(|source| source.has_precompiled_script_definition())
        });

        let store = crate::blob_merge_store::BlobMergeStore::for_application();
        let inventory_path = store.inventory_path().to_owned();

        if !has_compiled_conflict {
            crate::recovered_script_store::prune_for_inventory(&inventory_path, &HashMap::new());
            return;
        }

        let order = self.current_load_order.clone();
        let settings: Vec<crate::load_order::ModLoadSetting> = order
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .mods
                    .iter()
                    .map(|setting| crate::load_order::ModLoadSetting {
                        mod_name: setting.mod_name.clone(),
                        vk: None,
                        is_enabled: setting.is_enabled,
                        priority: setting.priority,
                        is_external: setting.is_external,
                        state_known: setting.state_known,
                        mod_io_id: 0,
                        origin: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let merged = self
            .current_settings
            .merged_mod_name
            .clone()
            .unwrap_or_default();

        let active_mod_io: Vec<ModIoInstalledMod> =
            Self::select_active_mod_io_mods(discovered_mod_io)
                .into_iter()
                .cloned()
                .collect();
        let sources = crate::blob_merge_workspace::discover(
            self.current_mods_directory.as_deref().unwrap_or_default(),
            &settings
                .iter()
                .map(crate::blob_dependency_analysis::BlobModLoadSetting::from_canonical)
                .collect::<Vec<_>>(),
            &active_mod_io,
            Some(&merged),
        )
        .unwrap_or_default();

        let scan_inputs = crate::blob_merge_preflight_scan::ScanInputs {
            mods: self.current_mods_directory.as_deref().unwrap_or_default(),
            vanilla: self.scan_scripts_directory.as_deref().unwrap_or_default(),
            sources: &sources,
            settings: &settings,
            order_known: order.as_ref().is_some_and(|snapshot| snapshot.is_valid),
            inventory_path: &inventory_path,
            settings_path: self.current_settings_path.as_deref().unwrap_or_default(),
            loose_mod: &merged,
            cache_directory: self.preflight_cache_directory.as_deref(),
        };
        let files = self.conflict_files_for_preflight();
        let previous = self.previous_preflight.take().map(|boxed| *boxed);

        self.merge_preflight = Some(crate::blob_merge_preflight_scan::scan(
            &files,
            scan_inputs,
            previous,
            None,
            None,
        ));
    }

    /// The `BlobConflictFile` projection of the indexed precompiled-script
    /// conflicts, matching the C# `ModFile` subset the preflight scan reads.
    fn conflict_files_for_preflight(
        &self,
    ) -> Vec<crate::blob_conflict_selection::BlobConflictFile> {
        self.files
            .iter()
            .filter(|file| file.category() == CategoryId::PrecompiledScript)
            .map(|file| crate::blob_conflict_selection::BlobConflictFile {
                relative_path: file.relative_path.clone(),
                category: crate::blob_conflict_selection::BlobConflictCategory::PrecompiledScript,
                has_conflict: file.has_conflict().unwrap_or_default(),
                sources: file
                    .mods
                    .iter()
                    .map(
                        |source| crate::blob_conflict_selection::BlobConflictSource {
                            name: source.name.clone(),
                            is_external: source.is_external(),
                            origin: source.origin.clone(),
                            mod_io_id: source.mod_io_id,
                            has_precompiled_script_definition: source
                                .has_precompiled_script_definition(),
                            has_precompiled_priority_conflict_definition: source
                                .has_precompiled_priority_conflict_definition(),
                            source_file_path: source.source_file_path.clone(),
                        },
                    )
                    .collect(),
                enabled_sources: file.mods.iter().map(|source| source.name.clone()).collect(),
                scan_identity: None,
                readiness: None,
                vanilla_script_file: file.vanilla_script_file.clone(),
                vanilla_directory: None,
            })
            .collect()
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

        if self.semantic_analysis {
            self.include_scoped_members = mod_plans.iter().any(|plan| !plan.blobs.is_empty());
            if settings.check_scripts && self.include_scoped_members {
                self.read_dependency_baseline();
            }
        }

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

        if self.semantic_analysis {
            for script_path in &plan.scripts {
                self.read_loose_script_symbols(script_path, &plan.source);
            }

            for blob_path in &plan.blobs {
                self.read_blob_symbols(blob_path, &plan.source);
            }
        } else {
            self.add_opaque_rs_blobs(&plan.blobs, &plan.source);
        }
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
                    .is_some()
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
                    .is_some()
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
                .is_some()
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
                    .is_some()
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
        pub base: PathBuf,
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
            settings_path: None,
        };

        let mut index = ModFileIndex::default();
        index.semantic_analysis = false;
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

impl ModFileIndex {
    /// `ResolveScopedMemberTypes`.
    fn resolve_scoped_member_types_pass(&mut self) -> Result<(), String> {
        let mut positions: Vec<(usize, usize)> = Vec::new();
        let mut sources: Vec<ScopedMemberTypeSource> = Vec::new();

        for (file_index, file) in self.files.iter().enumerate() {
            for (mod_position, indexed) in file.mods.iter().enumerate() {
                if let Some(member) = &indexed.scoped_member {
                    if member.is_default {
                        positions.push((file_index, mod_position));
                        sources.push(ScopedMemberTypeSource::new(
                            indexed.name.clone(),
                            member.clone(),
                        ));
                    }
                }
            }
        }

        let parents: Vec<(String, String)> = self
            .scoped_type_parents
            .iter()
            .map(|(name, parent)| (name.clone(), parent.clone()))
            .collect();

        resolve_scoped_member_types(
            &mut sources,
            &self.scoped_field_types,
            &parents,
            &self.dependency_sources,
            &self.loose_dependency_sources,
        )
        .map_err(|error| error.to_string())?;

        for ((file_index, mod_position), source) in positions.into_iter().zip(sources) {
            self.files[file_index].mods[mod_position].scoped_member_type = source.resolved_type;
        }

        Ok(())
    }

    /// `ReadLooseScriptSymbols`.
    fn read_loose_script_symbols(&mut self, script_path: &str, source: &ModSource) {
        let options = WitcherScriptSymbolReadOptions {
            include_members: self.include_scoped_members,
            collect_declared_types: true,
            collect_type_parents: self.include_scoped_members,
        };

        let read = match WitcherScriptSymbolReader::read(Path::new(script_path), options) {
            Ok(read) => read,
            Err(error) => {
                self.script_symbol_warnings.push(format!(
                    "{}: {} was skipped ({error})",
                    source.name,
                    path_file_name(script_path)
                ));
                return;
            }
        };

        self.script_symbol_warnings
            .extend(read.member_warnings.iter().cloned());

        let metadata = BlobDependencyMetadata {
            types: read.declared_types.clone(),
            requirements: Vec::new(),
            enums: Vec::new(),
            type_parents: read
                .type_parents
                .iter()
                .map(|(name, parent)| BlobDependencyTypeParent {
                    name: name.clone(),
                    parent: parent.clone(),
                })
                .collect(),
        };
        let dependency_symbols = read
            .symbols
            .iter()
            .map(|symbol| BlobDependencySymbol {
                key: symbol.key.clone(),
                kind: symbol.kind,
            })
            .collect();

        self.loose_dependency_sources.push(BlobDependencySource {
            name: source.name.clone(),
            is_external: source.origin.is_some(),
            metadata,
            symbols: dependency_symbols,
        });

        if self.include_scoped_members {
            for (name, parent) in &read.type_parents {
                self.scoped_type_parents
                    .insert(fold_key(name), parent.clone());
            }
        }

        let vanilla_symbols = self.read_vanilla_symbols(script_path, source);
        let marked = match WitcherScriptSymbolReader::mark_vanilla_equivalent(
            &read.symbols,
            &vanilla_symbols,
        ) {
            Ok(marked) => marked,
            Err(error) => {
                self.script_symbol_warnings.push(format!(
                    "{}: {} was skipped ({error})",
                    source.name,
                    path_file_name(script_path)
                ));
                return;
            }
        };

        self.loose_script_symbol_count += marked.len();
        self.add_loose_script_symbols(&marked, script_path, source);
    }

    /// `ReadVanillaSymbols`.
    fn read_vanilla_symbols(
        &mut self,
        script_path: &str,
        source: &ModSource,
    ) -> Vec<WitcherScriptFunctionSymbol> {
        let Some(scripts_directory) = self.scan_scripts_directory.clone() else {
            return Vec::new();
        };

        let source_scripts_root = PathBuf::from(&source.source_directory).join(mod_script_base());
        let full_script = Self::canonical_text(Path::new(script_path));
        let Ok(relative) = Path::new(&full_script).strip_prefix(&source_scripts_root) else {
            return Vec::new();
        };

        let relative_text = relative.to_string_lossy().into_owned();
        if relative_text == ".."
            || relative_text.starts_with("../")
            || relative_text.starts_with("..\\")
        {
            return Vec::new();
        }

        let vanilla_path = Path::new(&scripts_directory).join(relative);
        if !vanilla_path.is_file() {
            return Vec::new();
        }

        let cache_key = Self::canonical_text(&vanilla_path);
        if let Some(symbols) = self.vanilla_symbols_by_path.get(&cache_key) {
            return symbols.clone();
        }

        let options = WitcherScriptSymbolReadOptions {
            include_members: self.include_scoped_members,
            ..WitcherScriptSymbolReadOptions::default()
        };
        let symbols = match WitcherScriptSymbolReader::read(&vanilla_path, options) {
            Ok(read) => read.symbols,
            Err(_) => return Vec::new(),
        };

        self.vanilla_symbols_by_path
            .insert(cache_key, symbols.clone());
        symbols
    }

    /// `AddLooseScriptSymbols`.
    fn add_loose_script_symbols(
        &mut self,
        symbols: &[WitcherScriptFunctionSymbol],
        script_path: &str,
        source: &ModSource,
    ) {
        for symbol in symbols {
            let (file_index, mod_position) = self.get_or_add_semantic_source(&symbol.key, source);
            let indexed = &mut self.files[file_index].mods[mod_position];
            let already_had_loose_definition = indexed.has_loose_script_definition();

            if !indexed.has_precompiled_script_definition()
                && indexed
                    .source_file_path
                    .as_deref()
                    .is_none_or(|value| value.trim().is_empty())
            {
                indexed.source_file_path = Some(script_path.to_owned());
            }

            indexed.loose_script_kinds =
                ScriptSymbolKind::from_bits(indexed.loose_script_kinds.bits() | symbol.kind.bits());
            indexed.scoped_member = symbol.member.clone();
            indexed.is_loose_script_vanilla_equivalent = if already_had_loose_definition {
                indexed.is_loose_script_vanilla_equivalent && symbol.is_vanilla_equivalent
            } else {
                symbol.is_vanilla_equivalent
            };
        }
    }

    /// `ReadBlobSymbols`.
    fn read_blob_symbols(&mut self, blob_path: &str, source: &ModSource) {
        let read = match RsBlobSymbolReader::read(Path::new(blob_path)) {
            Ok(index) => index,
            Err(error) => {
                self.blob_warnings.push(format!(
                    "{}: {} was skipped ({error})",
                    source.name,
                    path_file_name(blob_path)
                ));
                return;
            }
        };

        let parse_result = ScriptSymbolParseResult {
            symbols: read
                .symbols
                .iter()
                .map(|symbol| ScriptSemanticSymbol {
                    key: symbol.key.clone(),
                    kind: symbol.kind,
                    member: symbol.member.clone(),
                })
                .collect(),
            dependencies: read.dependencies.clone(),
        };

        let result = match &self.rsblob_symbol_cache {
            Some(cache) => {
                let blob_path = blob_path.to_owned();
                match cache.get_or_create_index(&blob_path, || Ok(parse_result.clone())) {
                    Ok(result) => result,
                    Err(error) => {
                        self.blob_warnings.push(format!(
                            "{}: {} was skipped ({error})",
                            source.name,
                            path_file_name(&blob_path)
                        ));
                        return;
                    }
                }
            }
            None => RsBlobSymbolCacheResult {
                symbols: parse_result.symbols,
                cache_hit: false,
                source_sha256: String::new(),
                dependencies: parse_result.dependencies,
            },
        };

        self.dependency_sources.push(BlobDependencySource {
            name: source.name.clone(),
            is_external: source.origin.is_some(),
            metadata: result.dependencies.clone(),
            symbols: result
                .symbols
                .iter()
                .map(|symbol| BlobDependencySymbol {
                    key: symbol.key.clone(),
                    kind: symbol.kind,
                })
                .collect(),
        });

        if result.cache_hit {
            self.rsblob_cache_hit_count += 1;
        } else {
            self.rsblob_cache_miss_count += 1;
        }

        self.blob_symbol_count += result.symbols.len();

        for symbol in &result.symbols {
            let (file_index, mod_position) = self.get_or_add_semantic_source(&symbol.key, source);
            let indexed = &mut self.files[file_index].mods[mod_position];
            indexed.source_file_path = Some(blob_path.to_owned());
            indexed.precompiled_script_kinds = ScriptSymbolKind::from_bits(
                indexed.precompiled_script_kinds.bits() | symbol.kind.bits(),
            );
            indexed.scoped_member = symbol.member.clone();
        }

        for definition in &result.dependencies.enums {
            self.enum_definitions
                .push((definition.clone(), source.clone()));
        }
    }

    fn ensure_rsblob_cache(&mut self) {
        if self.rsblob_symbol_cache.is_none() {
            if let Ok(directory) = RsBlobSymbolCache::default_cache_directory() {
                self.rsblob_symbol_cache = RsBlobSymbolCache::new(directory).ok();
            }
        }
    }

    fn canonical_text(path: &Path) -> String {
        std::fs::canonicalize(path)
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_string_lossy().into_owned())
    }

    /// `GetOrAddSemanticSource`: returns the file index and the provider
    /// position within its mods collection.
    fn get_or_add_semantic_source(&mut self, key: &str, source: &ModSource) -> (usize, usize) {
        let file_index = self.get_or_create_file(key, None);
        self.files[file_index].set_indexed_category_override(Some(CategoryId::PrecompiledScript));
        let vanilla = self.vanilla_files_by_symbol.get(&fold_key(key)).cloned();
        self.files[file_index].vanilla_script_file = vanilla;

        let position = self.files[file_index]
            .mods
            .iter()
            .position(|indexed| indexed.name.eq_ignore_ascii_case(&source.name));

        let position = match position {
            Some(position) => position,
            None => {
                self.files[file_index].mods.push(FileHash {
                    name: source.name.clone(),
                    source_directory: source
                        .origin
                        .is_some()
                        .then(|| source.source_directory.clone()),
                    origin: source.origin.clone(),
                    mod_io_id: source.mod_io_id,
                    ..FileHash::default()
                });
                self.files[file_index].mods.len() - 1
            }
        };

        (file_index, position)
    }

    /// `AddEnumAdditions`.
    fn add_enum_additions(&mut self) {
        let mut groups: Vec<(
            String,
            Vec<(
                crate::blob_dependency_analysis::BlobDependencyEnumDefinition,
                ModSource,
            )>,
        )> = Vec::new();

        for (definition, source) in &self.enum_definitions {
            match groups.iter_mut().find(|(name, _)| *name == definition.name) {
                Some((_, group)) => group.push((definition.clone(), source.clone())),
                None => groups.push((
                    definition.name.clone(),
                    vec![(definition.clone(), source.clone())],
                )),
            }
        }

        for (name, group) in groups {
            let baseline: HashMap<String, i32> = match self.dependency_enums.get(&name) {
                Some(existing) => existing.clone(),
                None => {
                    // When vanilla has no definition, infer the enum base only
                    // if the active mods agree on its numbered members.
                    let mut anchors: HashMap<String, i32> = HashMap::new();
                    let mut conflicted = false;

                    for (definition, source) in &group {
                        if !self.counts_as_active_source(&self.current_settings, &source.name) {
                            continue;
                        }

                        for member in &definition.members {
                            if member.value == i32::MAX {
                                continue;
                            }

                            match anchors.get(&member.name) {
                                Some(existing) if *existing != member.value => {
                                    conflicted = true;
                                }
                                Some(_) => {}
                                None => {
                                    anchors.insert(member.name.clone(), member.value);
                                }
                            }
                        }
                    }

                    if anchors.is_empty() || conflicted {
                        continue;
                    }

                    anchors
                }
            };

            for (definition, source) in &group {
                let Ok(key) = script_symbol_key(&["Enums", &name]) else {
                    continue;
                };
                let (file_index, mod_position) = self.get_or_add_semantic_source(&key, source);
                let additions = added_members(definition, &baseline).unwrap_or_default();
                self.files[file_index].mods[mod_position].enum_additions = Some(additions);
            }
        }
    }

    /// `ReadDependencyBaseline`.
    fn read_dependency_baseline(&mut self) {
        if let Err(message) = self.read_dependency_baseline_inner() {
            self.script_symbol_warnings
                .push(format!("Blob dependency checks were skipped: {message}"));
        }
    }

    fn read_dependency_baseline_inner(&mut self) -> Result<(), String> {
        let mut script_roots: Vec<String> = Vec::new();
        if let Some(scripts) = self.scan_scripts_directory.clone() {
            script_roots.push(scripts);
        }

        if let Some(game_directory) = self.current_game_directory.clone() {
            for (parent, official) in [
                (
                    Path::new(&game_directory).join("content"),
                    crate::official_game_content::is_official_content_directory_name
                        as fn(&str) -> bool,
                ),
                (
                    Path::new(&game_directory).join("DLC"),
                    crate::official_game_content::is_official_dlc_directory_name
                        as fn(&str) -> bool,
                ),
            ] {
                if !parent.is_dir() {
                    continue;
                }

                if let Ok(entries) = std::fs::read_dir(&parent) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if !path.is_dir() {
                            continue;
                        }
                        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                            continue;
                        };
                        if !official(name) {
                            continue;
                        }
                        script_roots.push(path.join("scripts").to_string_lossy().into_owned());
                        script_roots.push(
                            path.join("content")
                                .join("scripts")
                                .to_string_lossy()
                                .into_owned(),
                        );
                    }
                }
            }
        }

        let mut paths: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for root in &script_roots {
            if !Path::new(root).is_dir() {
                continue;
            }
            for file in walk_files(Path::new(root)) {
                if file.to_ascii_lowercase().ends_with(".ws")
                    && seen.insert(file.to_ascii_lowercase())
                {
                    paths.push(file);
                }
            }
        }

        if paths.is_empty() {
            return Err("Vanilla script declarations are unavailable.".to_owned());
        }

        for path in &paths {
            let options = WitcherScriptSymbolReadOptions {
                include_members: true,
                collect_declared_types: true,
                collect_type_parents: true,
            };
            let read = WitcherScriptSymbolReader::read(Path::new(path), options)
                .map_err(|error| error.to_string())?;

            for (name, parent) in &read.type_parents {
                self.scoped_type_parents
                    .insert(fold_key(name), parent.clone());
            }

            self.dependency_types
                .extend(read.declared_types.iter().map(|value| fold_key(value)));
            self.dependency_functions
                .extend(read.symbols.iter().map(|symbol| fold_key(&symbol.key)));

            for symbol in &read.symbols {
                self.vanilla_files_by_symbol
                    .entry(fold_key(&symbol.key))
                    .or_insert_with(|| path.clone());

                if let Some(member) = &symbol.member {
                    if !member.is_default {
                        if let Ok(member_key) = member.key() {
                            self.scoped_field_types
                                .entry(fold_key(&member_key))
                                .or_insert_with(|| member.type_name.clone());
                        }
                    }
                }
            }

            for type_name in &read.declared_types {
                if let Ok(key) = script_symbol_key(&["Types", type_name]) {
                    self.vanilla_files_by_symbol
                        .entry(fold_key(&key))
                        .or_insert_with(|| path.clone());
                }
            }

            // Standalone enum declarations extend the dependency baseline.
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(items) = wscompiler_core::parser::Parser::parse_source(&text, true) {
                    for item in items {
                        if let Item::EnumItem(declaration) = item {
                            if let Ok(key) = script_symbol_key(&["Enums", &declaration.name]) {
                                self.vanilla_files_by_symbol
                                    .entry(fold_key(&key))
                                    .or_insert_with(|| path.clone());
                            }

                            let mut next: i32 = 0;
                            let mut members: HashMap<String, i32> = HashMap::new();
                            for (member_name, value) in declaration.members {
                                let number = match value {
                                    Some(value) => value as i32,
                                    None => next,
                                };
                                members.insert(member_name.clone(), number);
                                next = number.wrapping_add(1);
                            }
                            self.dependency_enums
                                .insert(declaration.name.clone(), members);
                        }
                    }
                }
            }
        }

        if let Ok(rtti) = wscompiler_core::rtti::Rtti::load_built_in() {
            for definition in &rtti.enums {
                let members: HashMap<String, i32> = definition
                    .options
                    .iter()
                    .map(|(name, value)| (name.clone(), *value))
                    .collect();
                self.dependency_enums
                    .entry(definition.name.clone())
                    .or_insert(members);
            }
        }

        self.dependency_baseline_ready = true;
        Ok(())
    }

    /// Whether the vanilla dependency baseline was read successfully.
    pub fn dependency_baseline_ready(&self) -> bool {
        self.dependency_baseline_ready
    }

    /// `DependencyWarnings` for the completed scan.
    pub fn dependency_warnings(&self) -> Vec<String> {
        if !self.scan_completed
            || !self.dependency_baseline_ready
            || self
                .current_settings
                .load_order
                .as_ref()
                .is_none_or(|order| !order.is_valid)
        {
            return Vec::new();
        }

        let order = self
            .current_settings
            .load_order
            .as_ref()
            .map(|order| order.mods.clone())
            .unwrap_or_default();
        let available_types: Vec<String> = self.dependency_types.iter().cloned().collect();
        let available_functions: Vec<String> = self.dependency_functions.iter().cloned().collect();
        let analysis = analyze_blob_dependencies(
            &self.dependency_sources,
            &order,
            &available_types,
            &available_functions,
            &self.loose_dependency_sources,
        );

        crate::blob_dependency_analysis::format_blob_dependency_report(&analysis.issues)
    }
}

impl Default for ModFileIndex {
    fn default() -> Self {
        // The reference build defines RSBLOB_SEMANTIC_ANALYSIS, so the
        // semantic phases run unless a caller opts out.
        Self {
            semantic_analysis: true,
            merge_preflight: None,
            previous_preflight: None,
            preflight_cache_directory: None,
            current_mods_directory: None,
            files: Vec::new(),
            files_by_relative_path: HashMap::new(),
            bundle_scanner: None,
            counted_bundles: HashSet::new(),
            mod_count: 0,
            script_count: 0,
            xml_count: 0,
            xml_definition_count: 0,
            bundle_count: 0,
            blob_count: 0,
            bundle_cache_hit_count: 0,
            bundle_cache_miss_count: 0,
            scripts_scanned: false,
            scan_completed: false,
            current_load_order: None,
            current_settings_path: None,
            blob_warnings: Vec::new(),
            xml_override_warnings: Vec::new(),
            invalid_xml_warnings: Vec::new(),
            vanilla_xml_item_keys: HashSet::new(),
            vanilla_xml_items_known: true,
            xml_definition_source_counts: HashMap::new(),
            xml_definition_order_inputs: Vec::new(),
            rsblob_symbol_cache: None,
            loose_script_symbol_count: 0,
            blob_symbol_count: 0,
            rsblob_cache_hit_count: 0,
            rsblob_cache_miss_count: 0,
            script_symbol_warnings: Vec::new(),
            dependency_sources: Vec::new(),
            loose_dependency_sources: Vec::new(),
            dependency_types: HashSet::new(),
            dependency_functions: HashSet::new(),
            vanilla_files_by_symbol: HashMap::new(),
            dependency_enums: HashMap::new(),
            dependency_baseline_ready: false,
            scoped_field_types: HashMap::new(),
            scoped_type_parents: HashMap::new(),
            vanilla_symbols_by_path: HashMap::new(),
            enum_definitions: Vec::new(),
            include_scoped_members: false,
            scan_scripts_directory: None,
            current_settings: ScanSettings::default(),
            current_game_directory: None,
        }
    }
}

impl std::fmt::Debug for ModFileIndex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ModFileIndex")
            .field("files", &self.files.len())
            .field("mod_count", &self.mod_count)
            .field("script_count", &self.script_count)
            .field("xml_count", &self.xml_count)
            .field("bundle_count", &self.bundle_count)
            .field("scan_completed", &self.scan_completed)
            .finish()
    }
}

#[cfg(test)]
mod semantic_tests {
    use super::*;
    use crate::mod_io_discovery::ModIoInstalledMod;
    use tests::GameFixture;

    #[test]
    fn dependency_baseline_reads_vanilla_declarations() {
        let fixture = GameFixture::new("baseline");
        // The fixture's explicit scripts directory is the vanilla root.
        std::fs::create_dir_all(fixture.base.join("vanilla")).unwrap();
        std::fs::write(
            fixture.base.join("vanilla/armor.ws"),
            "enum EArmor { Light, Heavy }\nclass CActor extends CObject { var health: int; }",
        )
        .unwrap();

        // A mod with a compiled blob triggers the baseline read.
        let mods = fixture.base.join("game/Mods");
        let mod_a = mods.join("modA");
        std::fs::create_dir_all(mod_a.join("content/scripts")).unwrap();
        std::fs::write(mod_a.join("content/scripts/modded.ws"), "class X {}").unwrap();

        let scripts = fixture.base.join("modproject");
        let vanilla = fixture.base.join("vanillaenv");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(&vanilla).unwrap();
        std::fs::write(scripts.join("project.ws"), "function BlobMain() {}").unwrap();
        std::fs::write(vanilla.join("base.ws"), "enum EBase { One }").unwrap();
        let compiled =
            wscompiler_core::compiler::Compiler::compile_directory(&scripts, &vanilla, &[], None);
        let blob = compiled.blob.expect("compile must succeed");
        std::fs::write(mod_a.join("content/scripts/compiled.rsblob"), &blob).unwrap();

        let game = fixture.game();
        let settings = ScanSettings {
            check_scripts: true,
            ..ScanSettings::default()
        };

        let mut index = ModFileIndex::default();
        index.build(&game, &settings, &[], None);

        assert!(index.dependency_baseline_ready());
        assert!(index.dependency_warnings().is_empty()); // no consumers, so no issues

        // The vanilla enum and class facts are indexed.
        let enum_key = script_symbol_key(&["Enums", "EArmor"]).unwrap();
        assert!(index
            .vanilla_files_by_symbol
            .contains_key(&fold_key(&enum_key)));
        let type_key = script_symbol_key(&["Types", "CActor"]).unwrap();
        assert!(index
            .vanilla_files_by_symbol
            .contains_key(&fold_key(&type_key)));
        let field_key = script_symbol_key(&["Fields", "CActor", "health"]).unwrap();
        assert_eq!(
            index.scoped_field_types.get(&fold_key(&field_key)),
            Some(&"int".to_owned())
        );

        // Blob symbols registered precompiled definitions.
        assert!(index.blob_symbol_count > 0);
        assert!(index.files.iter().any(|file| file
            .mods
            .iter()
            .any(|provider| { provider.has_precompiled_script_definition() })));
    }

    #[test]
    fn loose_scripts_compare_with_vanilla_and_register_conflicts() {
        let fixture = GameFixture::new("loose");
        let game_dir = fixture.base.join("game");
        std::fs::create_dir_all(game_dir.join("content/content0/scripts")).unwrap();
        std::fs::write(
            game_dir.join("content/content0/scripts/player.ws"),
            "function PlayerMain() { return 1; }",
        )
        .unwrap();

        let mods = fixture.base.join("game/Mods");
        for name in ["modA", "modB"] {
            let root = mods.join(name);
            std::fs::create_dir_all(root.join("content/scripts")).unwrap();
            std::fs::write(
                root.join("content/scripts/player.ws"),
                "function PlayerMain() { return 2; }",
            )
            .unwrap();

            // Each mod also ships a compiled blob providing the same function,
            // which creates the precompiled priority conflict.
            let project = fixture
                .base
                .join(format!("project-{name}"))
                .to_string_lossy()
                .into_owned();
            let vanilla_env = game_dir.join("content/content0/scripts");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::write(
                std::path::Path::new(&project).join("blob.ws"),
                "function PlayerMain() {}",
            )
            .unwrap();
            let compiled = wscompiler_core::compiler::Compiler::compile_directory(
                &project,
                &vanilla_env,
                &[],
                None,
            );
            let blob = compiled.blob.unwrap_or_else(|| {
                panic!(
                    "blob compile failed: {:?}",
                    compiled
                        .diagnostics
                        .iter()
                        .map(|diagnostic| diagnostic.message.clone())
                        .collect::<Vec<_>>()
                );
            });
            std::fs::write(root.join("content/scripts/compiled.rsblob"), &blob).unwrap();
        }

        let game = fixture.game();
        let settings = ScanSettings {
            check_scripts: true,
            ..ScanSettings::default()
        };

        let mut index = ModFileIndex::default();
        index.build(&game, &settings, &[], None);

        assert_eq!(index.loose_script_symbol_count, 2);
        // Both providers register the global function symbol.
        let function_key = script_symbol_key(&["Functions", "Global", "PlayerMain"]).unwrap();
        let record = index
            .files
            .iter()
            .find(|file| file.relative_path == function_key)
            .expect("semantic function record");
        assert_eq!(record.category(), CategoryId::PrecompiledScript);
        assert_eq!(record.mods.len(), 2);
        // Two compiled providers of the same function conflict on priority.
        assert!(record.has_conflict().unwrap());
        assert!(!record.get_conflict_display_sources().unwrap().is_empty());
    }

    #[test]
    fn non_semantic_mode_falls_back_to_the_opaque_record() {
        let fixture = GameFixture::new("opaque");
        let mods = fixture.base.join("game/Mods");
        let mod_a = mods.join("modA");
        std::fs::create_dir_all(mod_a.join("content/scripts")).unwrap();
        std::fs::write(mod_a.join("content/scripts/x.ws"), "class X {}").unwrap();
        std::fs::write(mod_a.join("content/scripts/extra.rsblob"), b"blob").unwrap();

        let game = fixture.game();
        let mut index = ModFileIndex::default();
        index.semantic_analysis = false;
        index.build(
            &game,
            &ScanSettings {
                check_scripts: true,
                ..ScanSettings::default()
            },
            &[] as &[ModIoInstalledMod],
            None,
        );

        assert!(index
            .files
            .iter()
            .any(|file| file.relative_path == "precompiled.rsblob"));
        assert_eq!(
            index
                .files
                .iter()
                .filter(|file| file.relative_path != "precompiled.rsblob"
                    && file.category() == CategoryId::PrecompiledScript)
                .count(),
            0
        );
    }
}

#[cfg(test)]
mod merge_check_tests {
    use super::*;
    use crate::blob_conflict_selection::{BlobConflictCategory, BlobConflictFile};
    use crate::file_hash::FileHash;
    use crate::mod_file::ModFile;
    use crate::script_symbols::ScriptSymbolKind;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-merge-checks-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn precompiled_file(path: &str, mods: &[&str]) -> ModFile {
        let mut file = ModFile::new(path, None);
        file.set_indexed_category_override(Some(CategoryId::PrecompiledScript));
        file.mods = mods
            .iter()
            .map(|name| {
                let mut source = FileHash::new(*name);
                source.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
                source
            })
            .collect();
        file
    }

    fn plain_file(path: &str) -> ModFile {
        let mut file = ModFile::new(path, None);
        file.mods = vec![FileHash::new("modA"), FileHash::new("modB")];
        file
    }

    #[test]
    fn index_without_compiled_conflict_skips_the_scan() {
        let mut index = ModFileIndex::new(None);
        index.files.push(plain_file("scripts\\thing.ws"));

        index.prepare_merge_checks(&[]);

        assert!(index.merge_preflight.is_none());
        assert!(index.merge_preflight_for(0).is_none());
    }

    #[test]
    fn compiled_conflict_runs_the_preflight_scan() {
        let root = unique_root("scan");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let mut index = ModFileIndex::new(None);
        index.preflight_cache_directory = Some(cache.to_string_lossy().into_owned());
        index.current_mods_directory = Some(root.join("Mods").to_string_lossy().into_owned());
        index.scan_scripts_directory = Some(
            root.join("content\\content0\\scripts")
                .to_string_lossy()
                .into_owned(),
        );
        index.current_settings.merged_mod_name = Some("MergedMod".to_owned());
        index.files.push(precompiled_file(
            "content\\precompiled.rsblob",
            &["modA", "modB"],
        ));
        index.files.push(plain_file("scripts\\other.ws"));
        index.scan_completed = true;

        index.prepare_merge_checks(&[]);

        let scan = index.merge_preflight.as_ref().expect("preflight scan");
        // Only the precompiled conflict file enters the scan.
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].relative_path, "content\\precompiled.rsblob");
        assert_eq!(
            scan.files[0].category,
            BlobConflictCategory::PrecompiledScript
        );
        assert_eq!(scan.files[0].sources.len(), 2);
        assert!(scan.files[0]
            .sources
            .iter()
            .all(|source| source.has_precompiled_script_definition));

        // The per-file attachment resolves through the scan.
        assert!(index.merge_preflight_for(0).is_some());
        assert!(index.merge_preflight_for(1).is_none());
        assert!(index.scan_completed);

        // Forgetting the checks invalidates and clears the scan.
        index.forget_merge_checks();
        assert!(index.merge_preflight.is_none());
        assert!(!index.scan_completed);
        assert!(index.merge_preflight_for(0).is_none());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_projection_carries_every_participating_source() {
        let root = unique_root("enabled");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let mut index = ModFileIndex::new(None);
        index.preflight_cache_directory = Some(cache.to_string_lossy().into_owned());
        index.current_mods_directory = Some(root.join("Mods").to_string_lossy().into_owned());
        index.scan_scripts_directory = Some(root.join("scripts").to_string_lossy().into_owned());
        index.current_load_order = Some(LoadOrderSnapshot {
            is_valid: true,
            mods: vec![crate::blob_dependency_analysis::BlobModLoadSetting::new(
                "modA",
            )],
        });
        index.files.push(precompiled_file(
            "content\\precompiled.rsblob",
            &["modA", "modB"],
        ));

        index.prepare_merge_checks(&[]);

        // The load-order snapshot feeds the scan settings; the projection
        // itself carries every participating source.
        let scan = index.merge_preflight.as_ref().expect("preflight scan");
        let file = scan.files.first().expect("scan file");
        assert_eq!(
            file.enabled_sources,
            vec!["modA".to_owned(), "modB".to_owned()]
        );
        // The load-order snapshot feeds the scan settings through the
        // inputs identity, which the scan records internally.
        assert_eq!(scan.files.len(), 1);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_projection_matches_the_csharp_source_shape() {
        // Direct check of the ModFile -> BlobConflictFile conversion.
        let file = precompiled_file("content\\precompiled.rsblob", &["modA", "modB"]);
        let projection: BlobConflictFile = {
            let index = ModFileIndex::new(None);
            let mut with_file = index;
            with_file.files.push(file);
            with_file.conflict_files_for_preflight().remove(0)
        };
        assert_eq!(projection.relative_path, "content\\precompiled.rsblob");
        assert_eq!(projection.category, BlobConflictCategory::PrecompiledScript);
        assert!(projection.has_conflict);
        assert_eq!(projection.sources[0].name, "modA");
        assert_eq!(projection.sources[1].name, "modB");
        assert!(projection.vanilla_script_file.is_none());
    }
}
