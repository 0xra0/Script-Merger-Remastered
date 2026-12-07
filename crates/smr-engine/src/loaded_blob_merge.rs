//! The loaded blob merge: the sources, snapshots and planning state shared by
//! execution and recovery.
//!
//! This is the Rust counterpart of `BlobMerging/LoadedBlobMerge.cs`.
//! `ExistingLooseMerge` marks an ordinary merged-output folder and
//! `StateKnown` handles uncertain Mod.io settings (see
//! `blob_merge_workspace::BlobMergeSource`).

use std::collections::{HashMap, HashSet};

use wscompiler_core::ast::SourceFile;

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::blob_merge_transaction::AppliedBlobMerge;
use crate::blob_merge_workspace::BlobMergeSource;
use crate::blob_merging::BlobPlanningCache;
use crate::merge_build::{MergeInputFile, DEFAULT_LOOSE_NAME};
use crate::merge_inventory::InventoryMerge;
use crate::merge_plan::MergeModule;

/// The source and hashes used for planning so execution can verify the same
/// inputs. Selection changes share the planning cache; ordinary merges taken
/// over during a run are tracked separately.
#[derive(Debug, Clone)]
pub struct LoadedBlobMerge {
    pub modules: Vec<MergeModule>,
    pub vanilla: Vec<SourceFile>,
    pub snapshot: Vec<MergeInputFile>,
    pub sources: Vec<BlobMergeSource>,
    pub settings: Vec<BlobModLoadSetting>,
    pub vanilla_directory: String,
    pub mods_directory: String,
    pub settings_path: String,
    pub settings_hash: Option<String>,
    /// By module name: the source file paths that belong to it.
    pub source_paths: HashMap<String, Vec<String>>,
    pub conventional_folders: Vec<String>,
    pub vanilla_paths: Vec<String>,
    pub planning_cache: BlobPlanningCache,

    pub loose_mod_name: String,
    pub inventory_path: Option<String>,
    pub previous: Option<AppliedBlobMerge>,
    pub state_file: Option<String>,
    pub state_hash: Option<String>,
    pub selected: HashSet<String>,
    pub guards: Vec<MergeInputFile>,
    pub previous_outputs: HashMap<String, String>,
    /// Maps an original path to the saved copy made when an earlier merge
    /// disabled it.
    pub source_reads: HashMap<String, String>,
    pub reference_modules: Vec<MergeModule>,
    /// By module name, then symbol key: enum member values.
    pub enum_references: HashMap<String, HashMap<String, HashMap<i64, String>>>,
    pub recovery_declarations: Vec<SourceFile>,
    pub recovery_types_identity: String,

    pub retained_adoptions: Vec<InventoryMerge>,
    pub retained_merge_sources: HashMap<String, String>,
    pub removed_mods: Option<Vec<String>>,
    pub excluded_source_files: HashSet<String>,
}

impl LoadedBlobMerge {
    /// `ReadPath`: redirected reads for disabled copies and retained merges.
    pub fn read_path(&self, path: &str) -> String {
        if let Some(read) = self.source_reads.get(path) {
            return read.clone();
        }
        self.retained_merge_sources
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(path))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| path.to_owned())
    }
}

impl Default for LoadedBlobMerge {
    fn default() -> Self {
        Self {
            modules: Vec::new(),
            vanilla: Vec::new(),
            snapshot: Vec::new(),
            sources: Vec::new(),
            settings: Vec::new(),
            vanilla_directory: String::new(),
            mods_directory: String::new(),
            settings_path: String::new(),
            settings_hash: None,
            source_paths: HashMap::new(),
            conventional_folders: Vec::new(),
            vanilla_paths: Vec::new(),
            planning_cache: BlobPlanningCache::default(),
            loose_mod_name: DEFAULT_LOOSE_NAME.to_owned(),
            inventory_path: None,
            previous: None,
            state_file: None,
            state_hash: None,
            selected: HashSet::new(),
            guards: Vec::new(),
            previous_outputs: HashMap::new(),
            source_reads: HashMap::new(),
            reference_modules: Vec::new(),
            enum_references: HashMap::new(),
            recovery_declarations: Vec::new(),
            recovery_types_identity: String::new(),
            retained_adoptions: Vec::new(),
            retained_merge_sources: HashMap::new(),
            removed_mods: None,
            excluded_source_files: HashSet::new(),
        }
    }
}
