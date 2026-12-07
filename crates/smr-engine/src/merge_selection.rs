//! Merge selection rows and merge progress reporting.
//!
//! This is the Rust counterpart of `Inventory/MergeSelection.cs` and
//! `Inventory/MergeProgressInfo.cs`. The C# record blends file-index
//! `ModFile` state with blob-conflict selection; the Rust engine models the
//! selection over the `BlobConflictFile` projection. Script categories are
//! recognized by the `.ws` output suffix, matching the inventory record kind.

use std::collections::HashSet;

use crate::blob_conflict_selection::{
    BlobConflictFile, BlobConflictSelection, LinkedBlobMergeGroup,
};
use crate::blob_merge_check_cache::BlobMergeReadiness;
use crate::merge_inventory::InventoryMerge;

/// `MergeSelectionSource`: sources include both selected and unselected rows,
/// so linked-group decisions have the complete selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeSelectionSource {
    pub name: String,
    pub is_selected: bool,
    pub file_path: Option<String>,
    /// The C# record carries the optional `FileHash` for inventory records.
    pub hash: Option<crate::merge_inventory::InventoryFileHash>,
}

/// `MergeSelection`.
#[derive(Debug, Clone, Default)]
pub struct MergeSelection {
    pub relative_path: String,
    /// The C# `MergeSelection.Category` is nullable; bundle-text selections
    /// carry `Some(CategoryId::BundleText)`.
    pub category: Option<crate::mod_file_categories::CategoryId>,
    pub conflict: Option<BlobConflictFile>,
    pub has_ordinary_merges: bool,
    pub vanilla_path: Option<String>,
    pub is_checked: bool,
    pub linked_conflicts: Option<Vec<BlobConflictFile>>,
    pub linked_group_ready: bool,
    pub sources: Vec<MergeSelectionSource>,
}

impl MergeSelection {
    /// `MergeSelection.SelectedSources`.
    pub fn selected_sources(&self) -> impl Iterator<Item = &MergeSelectionSource> {
        self.sources.iter().filter(|source| source.is_selected)
    }

    /// `MergeSelection.IsMergeable`.
    pub fn is_mergeable(
        &self,
        group: Option<&LinkedBlobMergeGroup>,
        recovery_failures: &[String],
        connected_sources: &[String],
        mut inspect: impl FnMut(&[String]) -> BlobMergeReadiness,
    ) -> bool {
        if self.linked_conflicts.is_some() {
            return self.is_checked && self.linked_group_ready;
        }

        let selected_count = self.selected_sources().count();
        if self.has_ordinary_merges {
            return selected_count > 1;
        }

        let Some(conflict) = self.conflict.as_ref() else {
            return false;
        };
        let selected_names: Vec<String> = self
            .selected_sources()
            .map(|source| source.name.clone())
            .collect();

        selected_names.iter().any(|name| {
            BlobConflictSelection::can_select(
                conflict,
                group,
                Some(name),
                recovery_failures,
                connected_sources,
                &mut inspect,
            )
        }) && BlobConflictSelection::can_select(
            &self.selected_blob_conflict(),
            group,
            None,
            recovery_failures,
            connected_sources,
            &mut inspect,
        )
    }

    /// `MergeSelection.FindUnavailableSource`: recheck ordinary sources before
    /// merging. Blob merging performs its own check when loading inputs.
    pub fn find_unavailable_source(&self, disabled_names: &HashSet<String>) -> Option<String> {
        if !self.has_ordinary_merges {
            return None;
        }

        self.selected_sources()
            .find(|source| {
                disabled_names.contains(&source.name.to_ascii_lowercase())
                    || source.file_path.as_deref().is_some_and(|path| {
                        !path.is_empty() && !std::path::Path::new(path).exists()
                    })
            })
            .map(|source| source.name.clone())
    }

    /// `MergeSelection.SelectedBlobConflict`.
    pub fn selected_blob_conflict(&self) -> BlobConflictFile {
        let names: Vec<String> = self
            .selected_sources()
            .map(|source| source.name.clone())
            .collect();
        match self.conflict.as_ref() {
            Some(file) => BlobConflictSelection::subset(file, &names, None),
            None => BlobConflictFile {
                relative_path: String::new(),
                category: crate::blob_conflict_selection::BlobConflictCategory::Other,
                has_conflict: false,
                sources: Vec::new(),
                enabled_sources: Vec::new(),
                scan_identity: None,
                readiness: None,
                vanilla_script_file: None,
                vanilla_directory: None,
            },
        }
    }

    /// `MergeSelection.SelectedBlobConflicts`.
    pub fn selected_blob_conflicts(&self) -> Vec<BlobConflictFile> {
        match &self.linked_conflicts {
            Some(linked) => {
                if self.is_checked {
                    linked.clone()
                } else {
                    Vec::new()
                }
            }
            None => {
                if self.conflict.is_none() {
                    Vec::new()
                } else {
                    vec![self.selected_blob_conflict()]
                }
            }
        }
    }

    /// `MergeSelection.IsScriptCandidate`.
    pub fn is_script_candidate(&self, merges: &[InventoryMerge]) -> bool {
        self.conflict
            .as_ref()
            .is_some_and(|file| is_script_relative_path(&file.relative_path))
            && !is_managed_script(
                self.conflict
                    .as_ref()
                    .map(|file| file.relative_path.as_str()),
                merges,
            )
    }

    /// `MergeSelection.RemainsOrdinary`: blob merging may have consumed these
    /// sources or taken over their output; recheck before an ordinary merge
    /// runs.
    pub fn remains_ordinary(
        &self,
        managed_scripts: &HashSet<String>,
        consumed_inputs: &HashSet<String>,
    ) -> bool {
        let path = self
            .conflict
            .as_ref()
            .map(|file| file.relative_path.as_str())
            .unwrap_or(&self.relative_path);
        let is_script = self
            .conflict
            .as_ref()
            .map(|file| is_script_relative_path(&file.relative_path))
            .unwrap_or(is_script_relative_path(&self.relative_path));
        let is_precompiled = self.conflict.as_ref().is_some_and(|file| {
            file.category == crate::blob_conflict_selection::BlobConflictCategory::PrecompiledScript
        });

        self.linked_conflicts.is_none()
            && !is_precompiled
            && !(is_script
                && managed_scripts.contains(&path.replace('\\', "/").to_ascii_lowercase()))
            && !self.sources.iter().any(|source| {
                source
                    .file_path
                    .as_deref()
                    .map(|path| consumed_inputs.contains(path))
                    .unwrap_or(false)
            })
    }
}

fn is_script_relative_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".ws")
}

/// `MergeSelection.IsManagedScript`.
pub fn is_managed_script(relative_path: Option<&str>, merges: &[InventoryMerge]) -> bool {
    let Some(script) = relative_path.map(|path| path.replace('\\', "/")) else {
        return false;
    };
    if !is_script_relative_path(&script) {
        return false;
    }
    merges.iter().any(|merge| {
        merge.is_blob_merge()
            && merge.kind() == crate::merge_inventory::InventoryMergeKind::Script
            && merge
                .relative_path
                .replace('\\', "/")
                .eq_ignore_ascii_case(&script)
    })
}

/// `MergeSelection.ManagedScriptPaths`.
pub fn managed_script_paths(merges: &[InventoryMerge]) -> HashSet<String> {
    merges
        .iter()
        .filter(|merge| {
            merge.is_blob_merge()
                && merge.kind() == crate::merge_inventory::InventoryMergeKind::Script
        })
        .map(|merge| merge.relative_path.replace('\\', "/").to_ascii_lowercase())
        .collect()
}

/// `MergeProgressInfo`: the C# class raises `PropertyChanged`; the Rust
/// struct reports phase updates through a caller-supplied callback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeProgressInfo {
    pub current_action: String,
    pub current_phase: String,
    pub current_merge_num: usize,
    pub total_merge_count: usize,
    pub current_file_name: String,
    pub current_file_num: usize,
    pub total_file_count: usize,
}

impl MergeProgressInfo {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply a field update and refresh the phase text, mirroring the C#
    /// property setters.
    pub fn set(
        &mut self,
        update: MergeProgressUpdate,
        notify: Option<&mut dyn FnMut(&MergeProgressInfo)>,
    ) {
        match update {
            MergeProgressUpdate::CurrentAction(value) => self.current_action = value,
            MergeProgressUpdate::CurrentMergeNum(value) => self.current_merge_num = value,
            MergeProgressUpdate::TotalMergeCount(value) => self.total_merge_count = value,
            MergeProgressUpdate::CurrentFileName(value) => self.current_file_name = value,
            MergeProgressUpdate::CurrentFileNum(value) => self.current_file_num = value,
            MergeProgressUpdate::TotalFileCount(value) => self.total_file_count = value,
        }
        self.update_phase();
        if let Some(notify) = notify {
            notify(self);
        }
    }

    /// `MergeProgressInfo.UpdatePhase`.
    pub fn update_phase(&mut self) {
        let merge_part = if self.total_merge_count > 1 {
            format!(" {} of {}", self.current_merge_num, self.total_merge_count)
        } else {
            String::new()
        };
        let file_part =
            if self.total_file_count > 1 && self.total_file_count != self.total_merge_count {
                format!(" {} of {}", self.current_file_num, self.total_file_count)
            } else {
                String::new()
            };
        self.current_phase = format!(
            "Resolving mod conflict{}\nFile{}: {}",
            merge_part, file_part, self.current_file_name
        );
    }
}

/// One `MergeProgressInfo` property update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeProgressUpdate {
    CurrentAction(String),
    CurrentMergeNum(usize),
    TotalMergeCount(usize),
    CurrentFileName(String),
    CurrentFileNum(usize),
    TotalFileCount(usize),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_conflict_selection::BlobConflictSource;
    use crate::blob_merge_check_cache::BlobMergeReadiness;

    fn source(name: &str, is_selected: bool, file_path: Option<&str>) -> MergeSelectionSource {
        MergeSelectionSource {
            name: name.to_owned(),
            is_selected,
            file_path: file_path.map(str::to_owned),
            hash: None,
        }
    }

    fn conflict(path: &str, names: &[&str]) -> BlobConflictFile {
        BlobConflictFile {
            relative_path: path.to_owned(),
            category: crate::blob_conflict_selection::BlobConflictCategory::Other,
            has_conflict: true,
            sources: names
                .iter()
                .map(|name| BlobConflictSource {
                    name: name.to_string(),
                    is_external: false,
                    origin: None,
                    mod_io_id: 0,
                    has_precompiled_script_definition: false,
                    has_precompiled_priority_conflict_definition: false,
                    source_file_path: None,
                })
                .collect(),
            enabled_sources: names.iter().map(|name| name.to_string()).collect(),
            scan_identity: None,
            readiness: None,
            vanilla_script_file: None,
            vanilla_directory: None,
        }
    }

    fn ready_inspect(names: &[String]) -> BlobMergeReadiness {
        BlobMergeReadiness {
            available: true,
            failure: None,
            blocking_enum: None,
            merge_inputs: Some(names.to_vec()),
            blob_inputs: Some(names.to_vec()),
            source_files: None,
            output_paths: Some(vec!["out.ws".to_owned()]),
            needs_compilation: false,
            symbol_outputs: None,
        }
    }

    #[test]
    fn ordinary_merges_need_two_selected_sources() {
        let mut selection = MergeSelection {
            relative_path: "game/a.ws".to_owned(),
            conflict: Some(conflict("game/a.ws", &["modA", "modB"])),
            has_ordinary_merges: true,
            sources: vec![source("modA", true, None), source("modB", true, None)],
            ..Default::default()
        };
        assert!(selection.is_mergeable(None, &[], &[], ready_inspect));

        selection.sources[1].is_selected = false;
        assert!(!selection.is_mergeable(None, &[], &[], ready_inspect));
    }

    #[test]
    fn unavailable_sources_report_missing_files_and_disabled_mods() {
        let selection = MergeSelection {
            relative_path: "game/a.ws".to_owned(),
            has_ordinary_merges: true,
            sources: vec![
                source("modA", true, Some("/definitely/missing/a.ws")),
                source("modB", true, None),
            ],
            ..Default::default()
        };

        let mut disabled = HashSet::new();
        disabled.insert("modb".to_owned());
        assert_eq!(
            selection.find_unavailable_source(&disabled),
            Some("modA".to_owned())
        );
        // The missing file is reported even with no disabled mod names.
        assert_eq!(
            selection.find_unavailable_source(&HashSet::new()),
            Some("modA".to_owned())
        );
    }

    #[test]
    fn managed_scripts_are_recognized_from_blob_merges() {
        let mut merge = InventoryMerge {
            relative_path: "game/a.ws".to_owned(),
            bundle_name: None,
            merged_mod_name: "mod0000_MergedScripts".to_owned(),
            blob_merge_id: Some("id".to_owned()),
            mods: Vec::new(),
        };
        let merges = vec![merge.clone()];
        assert!(is_managed_script(Some("game/a.ws"), &merges));
        assert!(is_managed_script(Some("game\\a.ws"), &merges));
        assert!(!is_managed_script(Some("game/b.ws"), &merges));

        merge.blob_merge_id = None;
        assert!(!is_managed_script(Some("game/a.ws"), &[merge]));

        let paths = managed_script_paths(&merges);
        assert!(paths.contains("game/a.ws"));
    }

    #[test]
    fn ordinary_state_survives_unrelated_consumed_inputs() {
        let selection = MergeSelection {
            relative_path: "game/a.ws".to_owned(),
            sources: vec![source("modA", true, Some("/mods/modA/game/a.ws"))],
            ..Default::default()
        };
        let consumed: HashSet<String> = ["/mods/modB/other.ws".to_owned()].into_iter().collect();
        assert!(selection.remains_ordinary(&HashSet::new(), &consumed));

        let consumed_self: HashSet<String> =
            ["/mods/modA/game/a.ws".to_owned()].into_iter().collect();
        assert!(!selection.remains_ordinary(&HashSet::new(), &consumed_self));
    }

    #[test]
    fn progress_phase_tracks_counts_and_files() {
        let mut progress = MergeProgressInfo::new();
        progress.set(MergeProgressUpdate::TotalMergeCount(3), None);
        progress.set(MergeProgressUpdate::CurrentMergeNum(2), None);
        progress.set(MergeProgressUpdate::TotalFileCount(5), None);
        progress.set(MergeProgressUpdate::CurrentFileNum(4), None);
        progress.set(
            MergeProgressUpdate::CurrentFileName("game/a.ws".to_owned()),
            None,
        );

        assert_eq!(
            progress.current_phase,
            "Resolving mod conflict 2 of 3\nFile 4 of 5: game/a.ws"
        );

        progress.set(MergeProgressUpdate::TotalFileCount(3), None);
        assert_eq!(
            progress.current_phase,
            "Resolving mod conflict 2 of 3\nFile: game/a.ws"
        );

        progress.set(MergeProgressUpdate::TotalMergeCount(1), None);
        progress.set(MergeProgressUpdate::TotalFileCount(1), None);
        assert_eq!(
            progress.current_phase,
            "Resolving mod conflict\nFile: game/a.ws"
        );
    }
}
