//! `Inventory/FileMerger.cs` — merges ordinary text files through the host's
//! text-merge tool and repacks bundled outputs after the batch. Compiled
//! script merges run through the blob workflow instead.
//!
//! The C# class runs its work on a `BackgroundWorker` with progress events;
//! the Rust engine runs the same pipeline synchronously and reports progress
//! through a caller-supplied callback (a documented platform difference that
//! keeps the same observable sequence).

use std::path::{Path, PathBuf};

use crate::merge_inventory::{InventoryFileHash, InventoryMerge, MergeInventorySnapshot};
use crate::merge_output_folder::{find_unstaged_merges, merged_bundle_content_root};
use crate::merge_selection::{MergeProgressInfo, MergeSelection, MergeSelectionSource};
use crate::mod_file_categories::CategoryId;
use crate::workflow_contracts::{get_setting_value, EngineHost, MergePrompts};

/// `FileMerger.MergeSource`: one text input to a text merge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeSourceInfo {
    pub text_file: Option<PathBuf>,
    pub bundle: Option<PathBuf>,
    pub hash: Option<InventoryFileHash>,
    pub name: String,
}

impl MergeSourceInfo {
    /// `MergeSource.FromFlatFile`.
    pub fn from_flat_file(
        file: &Path,
        hash: Option<InventoryFileHash>,
        mods_directory: &str,
    ) -> Self {
        Self::create(file, hash, false, mods_directory)
    }

    /// `MergeSource.FromBundle`.
    pub fn from_bundle(file: &Path, hash: Option<InventoryFileHash>, mods_directory: &str) -> Self {
        Self::create(file, hash, true, mods_directory)
    }

    fn create(
        file: &Path,
        hash: Option<InventoryFileHash>,
        is_bundle: bool,
        mods_directory: &str,
    ) -> Self {
        let name = match &hash {
            Some(hash) => hash.name.clone(),
            None => {
                // Without a source record, derive the mod name from its
                // location inside the game's Mods folder.
                crate::mod_file_paths::get_mod_name_from_path(
                    &file.to_string_lossy(),
                    mods_directory,
                )
                .unwrap_or_default()
            }
        };
        Self {
            text_file: if is_bundle {
                None
            } else {
                Some(file.to_path_buf())
            },
            bundle: if is_bundle {
                Some(file.to_path_buf())
            } else {
                None
            },
            hash,
            name,
        }
    }

    /// The file the text merge reads. Unpacked bundle content is written
    /// into `text_file` by `get_unpacked_files`.
    fn text_file_path(&self) -> Option<&Path> {
        self.text_file.as_deref()
    }
}

type RunTextMergeFn =
    Box<dyn FnMut(&MergeSourceInfo, &MergeSourceInfo, Option<&Path>, &Path, bool) -> i32>;
type UnpackFileFn = Box<dyn FnMut(&str, &str, &str) -> Option<String>>;
type PackBundleFn = Box<dyn FnMut(&str, bool) -> Option<String>>;

/// One selection batch entry: the C# record blends the selection with the
/// file-index category; the Rust engine carries the category beside it.
pub struct FileMergeSelection<'selection> {
    pub selection: &'selection MergeSelection,
    pub category: CategoryId,
}

/// `FileMerger`.
pub struct FileMerger<'a> {
    inventory: &'a mut MergeInventorySnapshot,
    mods_directory: String,
    host: &'a dyn EngineHost,
    prompts: &'a dyn MergePrompts,
    run_text_merge: Option<RunTextMergeFn>,
    unpack_file: Option<UnpackFileFn>,
    pack_bundle: Option<PackBundleFn>,
    progress: MergeProgressInfo,
    notify: Option<Box<dyn FnMut(&MergeProgressInfo)>>,
    merged_mod_name: String,
    output_path: PathBuf,
    bundle_changed: bool,
    pending_bundle_merges: Vec<InventoryMerge>,
    /// Parity with the C# field; the bundle path works from
    /// `pending_bundle_merges` instead.
    #[allow(dead_code)]
    pending_bundle_inventory: MergeInventorySnapshot,
    vanilla_file: Option<PathBuf>,
}

impl<'a> FileMerger<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        inventory: &'a mut MergeInventorySnapshot,
        mods_directory: &str,
        host: &'a dyn EngineHost,
        prompts: &'a dyn MergePrompts,
        notify: Option<Box<dyn FnMut(&MergeProgressInfo)>>,
        run_text_merge: Option<RunTextMergeFn>,
        unpack_file: Option<UnpackFileFn>,
        pack_bundle: Option<PackBundleFn>,
    ) -> Self {
        Self {
            inventory,
            mods_directory: mods_directory.to_owned(),
            host,
            prompts,
            run_text_merge,
            unpack_file,
            pack_bundle,
            progress: MergeProgressInfo::new(),
            notify,
            merged_mod_name: String::new(),
            output_path: PathBuf::new(),
            bundle_changed: false,
            pending_bundle_merges: Vec::new(),
            pending_bundle_inventory: MergeInventorySnapshot::default(),
            vanilla_file: None,
        }
    }

    pub fn progress_info(&self) -> &MergeProgressInfo {
        &self.progress
    }

    fn set_progress(&mut self, update: impl FnOnce(&mut MergeProgressInfo)) {
        update(&mut self.progress);
        self.progress.update_phase();
        if let Some(notify) = self.notify.as_mut() {
            notify(&self.progress);
        }
    }

    /// `FileMerger.MergeAsync` without the background worker: the same
    /// pipeline runs synchronously.
    pub fn merge(&mut self, entries: &[FileMergeSelection<'_>], merged_mod_name: &str) {
        self.merge_selections(entries, merged_mod_name);
    }

    fn merge_selections(&mut self, entries: &[FileMergeSelection<'_>], merged_mod_name: &str) {
        self.merged_mod_name = merged_mod_name.to_owned();
        if let Err(error) = self.refuse_incomplete_bundle_selections(entries) {
            self.prompts.show_cleanup_warning(&error);
            return;
        }

        let selected_sources: Vec<Vec<MergeSelectionSource>> = entries
            .iter()
            .map(|entry| {
                entry
                    .selection
                    .sources
                    .iter()
                    .filter(|source| source.is_selected)
                    .cloned()
                    .collect()
            })
            .collect();

        let total_merges: usize = selected_sources
            .iter()
            .map(|sources| sources.len().saturating_sub(1))
            .sum();
        self.set_progress(|progress| {
            progress.total_merge_count = total_merges;
            progress.total_file_count = entries.len();
        });

        for (num, entry) in entries.iter().enumerate() {
            self.merge_one_selection(entry, &selected_sources[num], num + 1);
        }

        if self.bundle_changed {
            self.pack_bundle_merges();
        }

        self.clean_up_temp_files();
        self.clean_up_empty_directories();
    }

    /// `FileMerger.RefuseIncompleteBundle`: repacking replaces the whole
    /// bundle, so check for missing merge text before starting any work.
    fn refuse_incomplete_bundle_selections(
        &self,
        entries: &[FileMergeSelection<'_>],
    ) -> Result<(), String> {
        if !entries
            .iter()
            .any(|entry| entry.category == CategoryId::BundleText)
        {
            return Ok(());
        }

        let replaced: Vec<InventoryMerge> = self
            .inventory
            .merges
            .iter()
            .filter(|merge| {
                entries.iter().any(|entry| {
                    entry
                        .selection
                        .relative_path
                        .eq_ignore_ascii_case(&merge.relative_path)
                })
            })
            .cloned()
            .collect();

        let bundle_path = self.prompts.retrieve_merged_bundle_path();
        self.refuse_incomplete_bundle(bundle_path.as_deref(), &replaced)
    }

    fn refuse_incomplete_bundle(
        &self,
        bundle_path: Option<&str>,
        leaving: &[InventoryMerge],
    ) -> Result<(), String> {
        let unstaged = match bundle_path {
            Some(bundle_path) => {
                find_unstaged_merges(self.inventory, bundle_path, &self.mods_directory, leaving)
            }
            None => Vec::new(),
        };

        if !unstaged.is_empty() {
            return Err(describe_lost_merges_text(&unstaged));
        }

        Ok(())
    }

    /// `FileMerger.PackBundle`: every pack replaces the installed bundle, so
    /// all callers need the same completeness check.
    fn pack_bundle(&mut self, bundle_path: &str, is_repack: bool) -> Option<String> {
        if let Err(error) = self.refuse_incomplete_bundle(Some(bundle_path), &[]) {
            self.prompts.show_cleanup_warning(&error);
            return None;
        }

        match self.pack_bundle.as_mut() {
            Some(pack) => pack(bundle_path, is_repack),
            None => self.pack_new_bundle(bundle_path, is_repack),
        }
    }

    fn merge_one_selection(
        &mut self,
        entry: &FileMergeSelection<'_>,
        sources: &[MergeSelectionSource],
        file_number: usize,
    ) {
        let selection = entry.selection;
        self.set_progress(|progress| {
            progress.current_file_name = Path::new(&selection.relative_path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            progress.current_file_num = file_number;
            progress.current_action = "Starting merge".to_owned();
        });

        let existing_index = self.inventory.merges.iter().position(|merge| {
            merge
                .relative_path
                .eq_ignore_ascii_case(&selection.relative_path)
        });

        if let Some(index) = existing_index {
            if self.inventory.merges[index].is_blob_merge() {
                self.prompts.show_cleanup_warning(
                    "This script belongs to a compiled merge. Refresh conflicts and use Create Selected Merges to update it.",
                );
                return;
            }
        }

        let is_new = existing_index.is_none();
        let mut merge = match existing_index {
            Some(index) => self.inventory.merges[index].clone(),
            None => InventoryMerge {
                relative_path: selection.relative_path.clone(),
                bundle_name: None,
                merged_mod_name: self.merged_mod_name.clone(),
                blob_merge_id: None,
                mods: Vec::new(),
            },
        };

        if entry.category == CategoryId::BundleText {
            let bundle_path = self
                .prompts
                .retrieve_merged_bundle_path()
                .unwrap_or_default();
            merge.bundle_name = Some(
                Path::new(&bundle_path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
            self.merge_bundle_selection(selection, sources, &mut merge);
        } else {
            let is_script = entry.category == CategoryId::Script;
            self.merge_flat_selection(selection, sources, &mut merge, is_new, is_script);
        }
    }

    /// `FileMerger.PackBundleMerges`: record bundled merges only after
    /// packing succeeds.
    fn pack_bundle_merges(&mut self) {
        let bundle_path = match self.prompts.retrieve_merged_bundle_path() {
            Some(path) => path,
            None => return,
        };
        let _text = match self.pack_bundle(&bundle_path, false) {
            Some(text) => text,
            None => return,
        };

        self.set_progress(|progress| {
            progress.current_action = "Adding bundle merge to inventory".to_owned();
        });

        for current in &self.pending_bundle_merges {
            let existing = self.inventory.merges.iter().position(|merge| {
                merge
                    .relative_path
                    .eq_ignore_ascii_case(&current.relative_path)
            });

            match existing {
                Some(index) => self.inventory.merges[index] = current.clone(),
                None => self.inventory.add_merge(current.clone()),
            }
        }

        if get_setting_value(self.host.settings(), "ReportAfterPack").unwrap_or(false) {
            self.set_progress(|progress| {
                progress.current_action = "Showing pack report".to_owned();
            });
            self.prompts.show_pack_report(Path::new(&bundle_path));
        }
    }

    /// `FileMerger.MergeFlatSelection`.
    fn merge_flat_selection(
        &mut self,
        selection: &MergeSelection,
        sources: &[MergeSelectionSource],
        merge: &mut InventoryMerge,
        is_new: bool,
        is_script: bool,
    ) {
        let first_path = sources[0].file_path.clone().unwrap_or_default();
        let mut source1 = MergeSourceInfo::from_flat_file(
            Path::new(&first_path),
            sources[0].hash.clone(),
            &self.mods_directory,
        );

        // The C# checks `sources[0].Conflict.Category == Categories.Script`;
        // the Rust selection carries the category beside the projection.
        let rel_path = if is_script {
            Path::new(crate::game_paths::mod_script_base().as_str()).join(&selection.relative_path)
        } else {
            PathBuf::from(&selection.relative_path)
        };

        self.output_path = Path::new(&self.mods_directory)
            .join(&self.merged_mod_name)
            .join(&rel_path);

        if self.output_path.is_file() && !self.confirm_output_overwrite(&self.output_path) {
            return;
        }

        let vanilla_file = selection.vanilla_path.clone().map(PathBuf::from);

        for i in 1..sources.len() {
            let next_merge_num = self.progress.current_merge_num + 1;
            self.set_progress(|progress| {
                progress.current_merge_num = next_merge_num;
            });

            let source_path = sources[i].file_path.clone().unwrap_or_default();
            let source2 = MergeSourceInfo::from_flat_file(
                Path::new(&source_path),
                sources[i].hash.clone(),
                &self.mods_directory,
            );
            let merged_file =
                self.merge_text(merge, &source1, &source2, false, vanilla_file.as_deref());

            match merged_file {
                Some(merged_path) => {
                    source1 =
                        MergeSourceInfo::from_flat_file(&merged_path, None, &self.mods_directory);
                }
                None => {
                    if !self.continue_after_canceled_merge(sources.len() - i - 1, merge) {
                        break;
                    }
                }
            }
        }

        if is_new && merge.mods.len() > 1 {
            self.set_progress(|progress| {
                progress.current_action = "Adding script merge to inventory".to_owned();
            });
            self.inventory.add_merge(merge.clone());
        }
    }

    /// `FileMerger.MergeBundleSelection`.
    fn merge_bundle_selection(
        &mut self,
        selection: &MergeSelection,
        sources: &[MergeSelectionSource],
        merge: &mut InventoryMerge,
    ) {
        self.output_path =
            merged_bundle_content_root(&self.mods_directory).join(&selection.relative_path);

        if self.output_path.is_file() && !self.confirm_output_overwrite(&self.output_path) {
            return;
        }

        let first_path = sources[0].file_path.clone().unwrap_or_default();
        let mut source1 = MergeSourceInfo::from_bundle(
            Path::new(&first_path),
            sources[0].hash.clone(),
            &self.mods_directory,
        );

        for i in 1..sources.len() {
            let next_merge_num = self.progress.current_merge_num + 1;
            self.set_progress(|progress| {
                progress.current_merge_num = next_merge_num;
            });

            let source_path = sources[i].file_path.clone().unwrap_or_default();
            let source2 = MergeSourceInfo::from_bundle(
                Path::new(&source_path),
                sources[i].hash.clone(),
                &self.mods_directory,
            );

            let unpacked2 =
                self.get_unpacked_files(&selection.relative_path, &mut source1, &source2);
            let mut source2 = source2;
            match unpacked2 {
                Some(path) => source2.text_file = Some(PathBuf::from(path)),
                None => {
                    if !self.continue_after_canceled_merge(sources.len() - i - 1, merge) {
                        break;
                    }
                    continue;
                }
            }

            let merged_file = self.merge_text(merge, &source1, &source2, true, None);

            match merged_file {
                Some(merged_path) => {
                    source1 =
                        MergeSourceInfo::from_flat_file(&merged_path, None, &self.mods_directory);
                    self.bundle_changed = true;

                    if !self.pending_bundle_merges.iter().any(|pending| {
                        pending
                            .relative_path
                            .eq_ignore_ascii_case(&merge.relative_path)
                    }) {
                        self.pending_bundle_merges.push(merge.clone());
                    }
                }
                None => {
                    if !self.continue_after_canceled_merge(sources.len() - i - 1, merge) {
                        break;
                    }
                }
            }
        }
    }

    /// `FileMerger.MergeText`.
    fn merge_text(
        &mut self,
        merge: &mut InventoryMerge,
        source1: &MergeSourceInfo,
        source2: &MergeSourceInfo,
        is_bundled: bool,
        vanilla_file: Option<&Path>,
    ) -> Option<PathBuf> {
        self.set_progress(|progress| {
            progress.current_action = format!(
                "Merging {0} && {1} — waiting for KDiff3 to close",
                source1.name, source2.name
            );
        });

        let output_path = self.output_path.clone();
        let result = match self.run_text_merge.as_mut() {
            Some(run) => run(source1, source2, vanilla_file, &output_path, !is_bundled),
            None => self.host.run_text_merge(
                &text_merge_source(source1),
                &text_merge_source(source2),
                vanilla_file,
                &output_path,
                !is_bundled,
            ),
        };

        if result != 0 {
            return None;
        }

        let bundle_content = self.host.merged_bundle_content_directory();

        // A source that is neither the output itself nor staged bundle
        // content contributes a hash record. Bundled merges record into the
        // pending state that only lands in the inventory after packing.
        let source1_text = source1.text_file.clone();
        let source2_text = source2.text_file.clone();
        if let Some(path) = &source1_text {
            if !starts_with_ignore_case_path(path, &output_path)
                && !starts_with_ignore_case_path(path, &bundle_content)
            {
                record_merge_source(source1, merge, &output_path);
            }
        }
        if let Some(path) = &source2_text {
            if !starts_with_ignore_case_path(path, &output_path)
                && !starts_with_ignore_case_path(path, &bundle_content)
            {
                record_merge_source(source2, merge, &output_path);
            }
        }

        if get_setting_value(self.host.settings(), "ReportAfterMerge").unwrap_or(false) {
            self.set_progress(|progress| {
                progress.current_action = "Showing merge report".to_owned();
            });
            self.prompts.show_merge_report(
                self.progress.current_merge_num,
                self.progress.total_merge_count,
                source1_text
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .as_str(),
                source2_text
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .as_str(),
                &output_path.to_string_lossy(),
                &source1.name,
                &source2.name,
            );
        }

        Some(output_path)
    }

    /// `FileMerger.ConfirmOutputOverwrite`.
    fn confirm_output_overwrite(&self, output_path: &Path) -> bool {
        get_setting_value(self.host.settings(), "AutoOverwriteOldMerges").unwrap_or(false)
            || self.prompts.confirm_overwrite(output_path)
    }

    /// `FileMerger.ContinueAfterCanceledMerge`.
    fn continue_after_canceled_merge(
        &mut self,
        remaining_merges_for_file: usize,
        merge: &InventoryMerge,
    ) -> bool {
        let mut msg = format!(
            "Merge {0} of {1} was canceled.",
            self.progress.current_merge_num, self.progress.total_merge_count
        );

        if remaining_merges_for_file > 0 {
            let file_name = Path::new(&merge.relative_path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            msg += if remaining_merges_for_file == 1 {
                format!(
                    "\n\nContinue with {0} remaining merge for file {1}?",
                    remaining_merges_for_file, file_name
                )
            } else {
                format!(
                    "\n\nContinue with {0} remaining merges for file {1}?",
                    remaining_merges_for_file, file_name
                )
            }
            .as_str();
        }

        if !self
            .prompts
            .confirm_continue_after_canceled_merge(&msg, remaining_merges_for_file > 0)
        {
            let skipped = self.progress.current_merge_num + remaining_merges_for_file;
            self.set_progress(|progress| {
                progress.current_merge_num = skipped;
            });
            return false;
        }

        true
    }

    /// `FileMerger.GetUnpackedFiles`.
    fn get_unpacked_files(
        &mut self,
        content_relative_path: &str,
        source1: &mut MergeSourceInfo,
        source2: &MergeSourceInfo,
    ) -> Option<String> {
        // The vanilla bundle lookup caches one unpacked file per merge run.
        if self.vanilla_file.is_none() {
            self.set_progress(|progress| {
                progress.current_action = "Searching for corresponding vanilla bundle".to_owned();
            });

            let groups =
                crate::official_game_content::discover_bundle_groups(&self.game_directory());
            'groups: for group in groups.iter().rev() {
                for bundle in group {
                    if crate::bundle_file::list_paths(Path::new(bundle))
                        .map(|paths| {
                            paths
                                .iter()
                                .any(|path| path.eq_ignore_ascii_case(content_relative_path))
                        })
                        .unwrap_or(false)
                    {
                        self.set_progress(|progress| {
                            progress.current_action =
                                "Unpacking vanilla bundle content file".to_owned();
                        });
                        match self.unpack_file(bundle, content_relative_path, "Vanilla") {
                            Some(vanilla_content_path) => {
                                self.vanilla_file = Some(PathBuf::from(vanilla_content_path));
                                break 'groups;
                            }
                            None => continue 'groups,
                        }
                    }
                }
            }
        }

        if source1.text_file.is_none() {
            self.set_progress(|progress| {
                progress.current_action =
                    format!("Unpacking bundle content file for {0}", source1.name);
            });

            let bundle = source1
                .bundle
                .clone()
                .map(|bundle| bundle.to_string_lossy().into_owned())
                .unwrap_or_default();
            let unpacked = self.unpack_file(&bundle, content_relative_path, &source1.name);
            match unpacked {
                Some(path) => source1.text_file = Some(PathBuf::from(path)),
                None => return None,
            }
        }

        self.set_progress(|progress| {
            progress.current_action =
                format!("Unpacking bundle content file for {0}", source2.name);
        });

        let bundle2 = source2
            .bundle
            .clone()
            .map(|bundle| bundle.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.unpack_file(&bundle2, content_relative_path, &source2.name)
    }

    /// `FileMerger.UnpackFile` default implementation.
    fn unpack_file(
        &mut self,
        bundle_path: &str,
        content_relative_path: &str,
        output_dir_name: &str,
    ) -> Option<String> {
        if let Some(unpack) = self.unpack_file.as_mut() {
            return unpack(bundle_path, content_relative_path, output_dir_name);
        }

        let output_dir = Path::new("tempbundlecontent").join(output_dir_name);
        match crate::bundle_file::extract_resource(
            Path::new(bundle_path),
            content_relative_path,
            &output_dir,
        ) {
            Ok(path) => Some(path.to_string_lossy().into_owned()),
            Err(error) => {
                self.prompts.show_unpack_error(&format!(
                    "Error unpacking Remastered bundle content.\n\n{0}",
                    error.to_string()
                ));
                None
            }
        }
    }

    /// `FileMerger.RepackBundleAsync` without the background worker.
    pub fn repack_bundle(&mut self, bundle_path: &str) {
        if self.pack_bundle(bundle_path, true).is_some()
            && get_setting_value(self.host.settings(), "ReportAfterPack").unwrap_or(false)
        {
            self.prompts.show_pack_report(Path::new(bundle_path));
        }
    }

    /// `FileMerger.PackNewBundle`.
    fn pack_new_bundle(&mut self, bundle_path: &str, is_repack: bool) -> Option<String> {
        self.set_progress(|progress| {
            progress.current_phase = if !is_repack {
                "Packing Bundle".to_owned()
            } else {
                "Repacking Bundle".to_owned()
            };
            progress.current_action =
                "Packing merged bundle content into new blob0.bundle".to_owned();
        });

        let output_dir = Path::new(bundle_path)
            .parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_default();

        if self
            .host
            .pack_bundle(&self.host.merged_bundle_content_directory(), &output_dir)
            != 0
        {
            return None;
        }

        self.set_progress(|progress| {
            progress.current_action = "Generating metadata.store for new blob0.bundle".to_owned();
        });

        if self.host.generate_metadata(&output_dir) == 0 {
            return Some(bundle_path.to_owned());
        }

        None
    }

    /// `FileMerger.CleanUpTempFiles`: the merge has finished, so a cleanup
    /// failure should warn without reporting that the merge failed.
    fn clean_up_temp_files(&mut self) {
        if !Path::new("tempbundlecontent").is_dir() {
            return;
        }

        self.set_progress(|progress| {
            progress.current_action = "Deleting temporary unpacked bundle content".to_owned();
        });
        if let Err(error) = delete_directory(Path::new("tempbundlecontent")) {
            self.prompts.show_cleanup_warning(&format!(
                "Non-critical error: Failed to delete temporary unpacked bundle content.\n\n{0}",
                error
            ));
        }
    }

    fn clean_up_empty_directories(&mut self) {
        let root = merged_bundle_content_root(&self.mods_directory);
        if !root.is_dir() {
            return;
        }

        self.set_progress(|progress| {
            progress.current_action = "Deleting empty Merged Bundle Content directories".to_owned();
        });
        if let Err(error) = delete_empty_directories(&root) {
            self.prompts.show_cleanup_warning(&format!(
                "Non-critical error: Failed to delete empty Merged Bundle Content directories.\n\n{0}",
                error
            ));
        }
    }

    fn game_directory(&self) -> String {
        Path::new(&self.mods_directory)
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// `FileMerger.MergeSource` text file for the host merge tool.
fn text_merge_source(source: &MergeSourceInfo) -> crate::workflow_contracts::TextMergeSource {
    crate::workflow_contracts::TextMergeSource {
        path: source
            .text_file
            .clone()
            .or_else(|| source.bundle.clone())
            .unwrap_or_default(),
        mod_name: source.name.clone(),
    }
}

/// `FileMerger.MergeText` inventory recording: a source that is neither the
/// output itself nor staged bundle content contributes a hash record.
fn record_merge_source(source: &MergeSourceInfo, merge: &mut InventoryMerge, output_path: &Path) {
    let Some(text_file) = source.text_file_path() else {
        return;
    };
    if text_file == output_path {
        return;
    }

    let hash = crate::merge_build::hash_file(text_file).ok();
    if let Some(existing) = merge
        .mods
        .iter_mut()
        .find(|mod_file| mod_file.name.eq_ignore_ascii_case(&source.name))
    {
        existing.hash = hash;
        existing.bundle_name = source
            .hash
            .as_ref()
            .and_then(|hash| hash.bundle_name.clone());
        existing.source_directory = source
            .hash
            .as_ref()
            .and_then(|hash| hash.source_directory.clone());
        existing.origin = source.hash.as_ref().and_then(|hash| hash.origin.clone());
        existing.mod_io_id = source.hash.as_ref().map(|hash| hash.mod_io_id).unwrap_or(0);
    } else {
        merge.mods.push(InventoryFileHash {
            hash,
            bundle_name: source
                .hash
                .as_ref()
                .and_then(|hash| hash.bundle_name.clone()),
            source_directory: source
                .hash
                .as_ref()
                .and_then(|hash| hash.source_directory.clone()),
            source_file_path: None,
            origin: source.hash.as_ref().and_then(|hash| hash.origin.clone()),
            mod_io_id: source.hash.as_ref().map(|hash| hash.mod_io_id).unwrap_or(0),
            name: source.name.clone(),
            is_outdated: source.hash.as_ref().is_some_and(|hash| hash.is_outdated),
        });
    }
}

fn starts_with_ignore_case_path(path: &Path, prefix: &Path) -> bool {
    path.to_string_lossy()
        .to_ascii_lowercase()
        .starts_with(&prefix.to_string_lossy().to_ascii_lowercase())
}

/// `FileMerger.DescribeLostMerges` (also exposed by `merge_output_folder` for
/// the deletion service).
pub fn describe_lost_merges_text(unstaged: &[InventoryMerge]) -> String {
    let paths: Vec<String> = unstaged
        .iter()
        .map(|merge| merge.relative_path.clone())
        .collect();
    format!(
        "A merged bundle was left as it is, because packing it again would lose these merges, which have no staged text:\n\n{0}\n\nDelete these merges and create them again, or delete every merge in the bundle together.",
        paths.join("\n")
    )
}

/// `FileMerger.DeleteDirectory`: retries folder deletion while recently
/// exited tools may still hold files open.
pub fn delete_directory(path: &Path) -> Result<(), String> {
    let mut directories: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.filter_map(|entry| entry.ok()) {
            if entry.path().is_dir() {
                directories.push(entry.path());
            }
        }
    }

    for subdirectory in &directories {
        std::thread::sleep(std::time::Duration::from_millis(1));
        delete_directory(subdirectory)?;
    }

    std::thread::sleep(std::time::Duration::from_millis(1));
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::thread::sleep(std::time::Duration::from_millis(1));
            std::fs::remove_dir_all(path).map_err(|error| error.to_string())
        }
    }
}

/// `FileMerger.DeleteEmptyDirectories`: remove children first so their
/// parents can become empty too.
pub fn delete_empty_directories(root_path: &Path) -> Result<(), String> {
    let mut directories: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root_path) {
        for entry in entries.filter_map(|entry| entry.ok()) {
            if entry.path().is_dir() {
                directories.push(entry.path());
            }
        }
    }

    for directory in &directories {
        std::thread::sleep(std::time::Duration::from_millis(1));
        delete_empty_directories(directory)?;
    }

    let has_files = std::fs::read_dir(root_path)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .any(|entry| entry.path().is_file())
        })
        .unwrap_or(true);
    // Re-check after the children were pruned: removing them can make this
    // directory empty too.
    let has_directories = std::fs::read_dir(root_path)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .any(|entry| entry.path().is_dir())
        })
        .unwrap_or(true);
    if has_files || has_directories {
        return Ok(());
    }

    std::thread::sleep(std::time::Duration::from_millis(1));
    delete_directory(root_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory::InventoryFileHash;
    use crate::workflow_contracts::{EngineSettings, TextMergeSource};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-file-merger-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    struct StubSettings {
        values: std::collections::HashMap<String, String>,
    }

    impl EngineSettings for StubSettings {
        fn get(&self, key: &str) -> Option<String> {
            self.values.get(key).cloned()
        }
    }

    struct StubHost {
        settings: StubSettings,
        merge_results: std::sync::Mutex<Vec<i32>>,
        merges_run: AtomicUsize,
    }

    impl StubHost {
        fn new() -> Self {
            let mut values = std::collections::HashMap::new();
            values.insert("AutoOverwriteOldMerges".to_owned(), "true".to_owned());
            values.insert("ReportAfterMerge".to_owned(), "false".to_owned());
            values.insert("ReportAfterPack".to_owned(), "false".to_owned());
            Self {
                settings: StubSettings { values },
                merge_results: std::sync::Mutex::new(Vec::new()),
                merges_run: AtomicUsize::new(0),
            }
        }
    }

    impl EngineHost for StubHost {
        fn settings(&self) -> &dyn EngineSettings {
            &self.settings
        }

        fn merged_bundle_content_directory(&self) -> PathBuf {
            PathBuf::from("Merged Bundle Content")
        }

        fn show_message(&self, _message: &str) {}
        fn show_warning(&self, _message: &str, _title: &str) {}
        fn retrieve_merged_mod_name(&self) -> Option<String> {
            Some("mod0000_MergedFiles".to_owned())
        }
        fn load_order_file_changed(&self) {}

        fn run_text_merge(
            &self,
            first: &TextMergeSource,
            second: &TextMergeSource,
            _vanilla_file: Option<&Path>,
            output_path: &Path,
            _follow_file_links: bool,
        ) -> i32 {
            self.merges_run.fetch_add(1, Ordering::SeqCst);
            let results = self.merge_results.lock().unwrap();
            if let Some(&result) = results.get(self.merges_run.load(Ordering::SeqCst) - 1) {
                if result != 0 {
                    return result;
                }
            }
            // Concatenate both inputs so the merged output exists.
            let first_text = std::fs::read_to_string(&first.path).unwrap_or_default();
            let second_text = std::fs::read_to_string(&second.path).unwrap_or_default();
            std::fs::create_dir_all(output_path.parent().unwrap()).unwrap();
            std::fs::write(output_path, format!("{first_text}{second_text}")).unwrap();
            0
        }

        fn pack_bundle(&self, _source_directory: &Path, _output_directory: &Path) -> i32 {
            0
        }

        fn generate_metadata(&self, _bundle_directory: &Path) -> i32 {
            0
        }
    }

    struct StubPrompts {
        bundle_path: Option<String>,
        confirm_overwrite: bool,
        confirm_continue: bool,
        warnings: std::sync::Mutex<Vec<String>>,
    }

    impl StubPrompts {
        fn new() -> Self {
            Self {
                bundle_path: None,
                confirm_overwrite: true,
                confirm_continue: true,
                warnings: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl MergePrompts for StubPrompts {
        fn retrieve_merged_bundle_path(&self) -> Option<String> {
            self.bundle_path.clone()
        }

        fn confirm_overwrite(&self, _output_path: &Path) -> bool {
            self.confirm_overwrite
        }

        fn confirm_continue_after_canceled_merge(
            &self,
            _message: &str,
            _has_remaining_merges: bool,
        ) -> bool {
            self.confirm_continue
        }

        fn show_unpack_error(&self, _message: &str) {}

        fn show_cleanup_warning(&self, message: &str) {
            self.warnings.lock().unwrap().push(message.to_owned());
        }

        fn show_merge_report(
            &self,
            _merge_num: usize,
            _merge_total: usize,
            _file1: &str,
            _file2: &str,
            _output_file: &str,
            _mod1: &str,
            _mod2: &str,
        ) {
        }

        fn show_pack_report(&self, _bundle_path: &Path) {}
    }

    fn selection_source(
        name: &str,
        file: &Path,
        hash: Option<InventoryFileHash>,
    ) -> MergeSelectionSource {
        MergeSelectionSource {
            name: name.to_owned(),
            is_selected: true,
            file_path: Some(file.to_string_lossy().into_owned()),
            hash,
        }
    }

    fn hash_for(path: &Path, name: &str) -> InventoryFileHash {
        InventoryFileHash {
            hash: crate::merge_build::hash_file(path).ok(),
            bundle_name: None,
            source_directory: None,
            source_file_path: None,
            origin: None,
            mod_io_id: 0,
            name: name.to_owned(),
            is_outdated: false,
        }
    }

    #[test]
    fn flat_merge_creates_an_inventory_record_with_hashes() {
        let root = unique_root("flat");
        let mods = root.join("Mods");
        let source_a = mods
            .join("modA")
            .join("content")
            .join("scripts")
            .join("game")
            .join("a.ws");
        let source_b = mods
            .join("modB")
            .join("content")
            .join("scripts")
            .join("game")
            .join("a.ws");
        std::fs::create_dir_all(source_a.parent().unwrap()).unwrap();
        std::fs::create_dir_all(source_b.parent().unwrap()).unwrap();
        std::fs::write(&source_a, b"alpha").unwrap();
        std::fs::write(&source_b, b"beta").unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        let host = StubHost::new();
        let prompts = StubPrompts::new();
        let selection = MergeSelection {
            relative_path: "game/a.ws".to_owned(),
            category: Some(CategoryId::Script),
            has_ordinary_merges: true,
            sources: vec![
                selection_source("modA", &source_a, Some(hash_for(&source_a, "modA"))),
                selection_source("modB", &source_b, Some(hash_for(&source_b, "modB"))),
            ],
            ..Default::default()
        };
        let entries = [FileMergeSelection {
            selection: &selection,
            category: CategoryId::Script,
        }];

        {
            let mut merger = FileMerger::new(
                &mut inventory,
                &mods.to_string_lossy(),
                &host,
                &prompts,
                None,
                None,
                None,
                None,
            );
            merger.merge(&entries, "mod0000_MergedFiles");
        }

        assert_eq!(inventory.merges.len(), 1);
        let merge = &inventory.merges[0];
        assert_eq!(merge.merged_mod_name, "mod0000_MergedFiles");
        assert_eq!(merge.mods.len(), 2);
        assert!(merge
            .mods
            .iter()
            .any(|mod_file| mod_file.name == "modA" && mod_file.hash.is_some()));
        assert!(mods
            .join("mod0000_MergedFiles")
            .join("content")
            .join("scripts")
            .join("game")
            .join("a.ws")
            .is_file());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn canceled_merge_skips_remaining_and_advances_progress() {
        let root = unique_root("cancel");
        let mods = root.join("Mods");
        let source_a = mods
            .join("modA")
            .join("content")
            .join("scripts")
            .join("game")
            .join("a.ws");
        let source_b = mods
            .join("modB")
            .join("content")
            .join("scripts")
            .join("game")
            .join("a.ws");
        let source_c = mods
            .join("modC")
            .join("content")
            .join("scripts")
            .join("game")
            .join("a.ws");
        for path in [&source_a, &source_b, &source_c] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"text").unwrap();
        }

        let mut inventory = MergeInventorySnapshot::default();
        let mut host = StubHost::new();
        host.merge_results = std::sync::Mutex::new(vec![1, 0, 0]);
        let mut prompts = StubPrompts::new();
        prompts.confirm_continue = false;
        let selection = MergeSelection {
            relative_path: "game/a.ws".to_owned(),
            category: Some(CategoryId::Script),
            has_ordinary_merges: true,
            sources: vec![
                selection_source("modA", &source_a, None),
                selection_source("modB", &source_b, None),
                selection_source("modC", &source_c, None),
            ],
            ..Default::default()
        };
        let entries = [FileMergeSelection {
            selection: &selection,
            category: CategoryId::Script,
        }];

        {
            let mut merger = FileMerger::new(
                &mut inventory,
                &mods.to_string_lossy(),
                &host,
                &prompts,
                None,
                None,
                None,
                None,
            );
            merger.merge(&entries, "mod0000_MergedFiles");
        }

        // One merge ran, the cancellation advanced past the remaining one and
        // no record was created for a single-source merge.
        assert_eq!(host.merges_run.load(Ordering::SeqCst), 1);
        assert!(inventory.merges.is_empty());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn incomplete_bundle_selections_are_refused_with_the_lost_merges_text() {
        let root = unique_root("refuse");
        let mods = root.join("Mods");
        std::fs::create_dir_all(&mods).unwrap();

        let mut inventory = MergeInventorySnapshot::default();
        // A bundle-content merge being replaced, plus one that stays behind
        // with no staged text in the repack folder.
        for (relative, name) in [
            (r"community\q310\lost.ws", "modA"),
            (r"community\q310\kept.ws", "modB"),
        ] {
            inventory.merges.push(InventoryMerge {
                relative_path: relative.to_owned(),
                bundle_name: Some("blob0.bundle".to_owned()),
                merged_mod_name: "mod0000_MergedFiles".to_owned(),
                blob_merge_id: None,
                mods: vec![InventoryFileHash {
                    hash: Some("hash".to_owned()),
                    bundle_name: Some("blob0.bundle".to_owned()),
                    source_directory: None,
                    source_file_path: None,
                    origin: None,
                    mod_io_id: 0,
                    name: name.to_owned(),
                    is_outdated: false,
                }],
            });
        }

        let host = StubHost::new();
        let mut prompts = StubPrompts::new();
        prompts.bundle_path = Some(
            mods.join("mod0000_MergedFiles")
                .join("content")
                .join("blob0.bundle")
                .to_string_lossy()
                .into_owned(),
        );
        let selection = MergeSelection {
            relative_path: r"community\q310\lost.ws".to_owned(),
            category: Some(CategoryId::BundleText),
            sources: vec![selection_source("modA", Path::new("missing.ws"), None)],
            ..Default::default()
        };
        let entries = [FileMergeSelection {
            selection: &selection,
            category: CategoryId::BundleText,
        }];

        {
            let mut merger = FileMerger::new(
                &mut inventory,
                &mods.to_string_lossy(),
                &host,
                &prompts,
                None,
                None,
                None,
                None,
            );
            merger.merge(&entries, "mod0000_MergedFiles");
        }

        let warnings = prompts.warnings.lock().unwrap();
        assert!(warnings
            .iter()
            .any(|text| text.contains("would lose these merges")));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn empty_directories_are_pruned_bottom_up() {
        let root = unique_root("cleanup");
        let empty = root.join("a").join("b").join("c");
        std::fs::create_dir_all(&empty).unwrap();
        let kept = root.join("a").join("data");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("file.txt"), b"x").unwrap();

        delete_empty_directories(&root).unwrap();
        assert!(!root.join("a").join("b").exists());
        assert!(kept.is_dir());
    }

    #[test]
    fn merge_sources_derive_names_from_the_mods_layout() {
        let root = unique_root("source");
        let file = root
            .join("Mods")
            .join("modZeta")
            .join("content")
            .join("x.ws");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();

        let without_record =
            MergeSourceInfo::from_flat_file(&file, None, &root.join("Mods").to_string_lossy());
        assert_eq!(without_record.name, "modZeta");
        assert!(without_record.text_file.is_some());
        assert!(without_record.bundle.is_none());

        let bundle =
            MergeSourceInfo::from_bundle(&file, None, &root.join("Mods").to_string_lossy());
        assert!(bundle.text_file.is_none());
        assert!(bundle.bundle.is_some());
    }
}
