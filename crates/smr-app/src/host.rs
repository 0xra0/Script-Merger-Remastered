//! The application's merge host: one type that feeds the ported engine
//! workflows (`FileMerger`, `MergeDeletionService`) from the app settings
//! and captures every message for the UI. The C# equivalents are
//! `ApplicationEngineHost` and the `MainForm.MergeWorkflowHost` partial.

use std::path::{Path, PathBuf};

use smr_engine::app_settings::AppSettings;
use smr_engine::game_tools;
use smr_engine::workflow_contracts::{
    EditedMergeOutputChoice, EngineHost, EngineSettings, MergePrompts, MergeWorkflowHost,
    TextMergeSource,
};

/// `RefCell`: the engine's prompt and message callbacks take `&self`; the
/// workflows run on the calling thread, so this stays single-threaded.
pub struct AppMergeHost {
    pub settings: AppSettings,
    pub messages: std::cell::RefCell<Vec<String>>,
    /// One line per engine run: sources, output and exit code.
    pub details: std::cell::RefCell<Vec<String>>,
    /// Progress reports (`phase`, `action`) from the workflows.
    pub progress: std::cell::RefCell<Vec<String>>,
}

impl AppMergeHost {
    pub fn new(settings: AppSettings) -> Self {
        Self {
            settings,
            messages: std::cell::RefCell::new(Vec::new()),
            details: std::cell::RefCell::new(Vec::new()),
            progress: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub fn merged_mod_name(&self) -> String {
        merged_mod_name_of(&self.settings)
    }

    pub fn take_messages(&self) -> Vec<String> {
        std::mem::take(&mut *self.messages.borrow_mut())
    }

    pub fn take_details(&self) -> Vec<String> {
        std::mem::take(&mut *self.details.borrow_mut())
    }

    pub fn take_progress(&self) -> Vec<String> {
        std::mem::take(&mut *self.progress.borrow_mut())
    }

    fn game_paths(&self) -> smr_engine::game_paths::GamePaths {
        let game_directory = self.settings.get("GameDirectory");
        let mods_directory = self.settings.get("ModsDirectory");
        smr_engine::game_paths::GamePaths::from_parts(
            Some(&game_directory),
            Some(&mods_directory),
            None,
        )
    }

    /// The engine run behind `EngineHost::run_text_merge` and the merge
    /// action: route through `game_tools::run`, which uses the built-in
    /// merge engine when no KDiff3 is configured.
    fn run_text_merge_inner(
        first: &TextMergeSource,
        second: &TextMergeSource,
        vanilla_file: Option<&Path>,
        output_path: &Path,
        follow_file_links: bool,
        settings: &AppSettings,
        messages: &std::cell::RefCell<Vec<String>>,
    ) -> i32 {
        let source = |origin: &TextMergeSource| smr_engine::file_merger::MergeSourceInfo {
            text_file: Some(origin.path.clone()),
            bundle: None,
            hash: None,
            name: origin.mod_name.clone(),
        };
        let mut prompts = game_tools::KDiff3Prompts {
            show_error: &mut |message: &str, _title: &str| {
                messages.borrow_mut().push(message.to_owned());
            },
            show_message: &mut |message: &str, _title: &str| {
                messages.borrow_mut().push(message.to_owned());
            },
        };
        let mut run_process = |executable: &str, arguments: &str| {
            crate::blob_merges_screen::run_kdiff3(executable, arguments)
        };
        match game_tools::run(
            &source(first),
            &source(second),
            vanilla_file,
            &output_path.to_string_lossy(),
            follow_file_links,
            settings,
            &mut prompts,
            &mut run_process,
        ) {
            Ok(code) => code,
            Err(error) => {
                messages.borrow_mut().push(error);
                1
            }
        }
    }
}

/// The merged-mod folder name from the settings, with the C# default.
pub fn merged_mod_name_of(settings: &AppSettings) -> String {
    let name = settings.get("MergedModName");
    if name.trim().is_empty() {
        "mod0000_MergedFiles".to_owned()
    } else {
        name
    }
}

impl EngineSettings for AppMergeHost {
    fn get(&self, key: &str) -> Option<String> {
        Some(self.settings.get(key))
    }
}

impl EngineHost for AppMergeHost {
    fn settings(&self) -> &dyn EngineSettings {
        &self.settings
    }

    fn merged_bundle_content_directory(&self) -> PathBuf {
        // C# `GamePaths.MergedBundleContent`, relative to the working
        // directory.
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("Merged Bundle Content")
    }

    fn show_message(&self, message: &str) {
        self.messages.borrow_mut().push(message.to_owned());
    }

    fn show_warning(&self, message: &str, _title: &str) {
        self.messages.borrow_mut().push(message.to_owned());
    }

    fn retrieve_merged_mod_name(&self) -> Option<String> {
        Some(self.merged_mod_name())
    }

    fn load_order_file_changed(&self) {
        // The C# host rebinds the load-order view; the ported app refreshes
        // the scan results after a merge instead.
    }

    fn run_text_merge(
        &self,
        first: &TextMergeSource,
        second: &TextMergeSource,
        vanilla_file: Option<&Path>,
        output_path: &Path,
        follow_file_links: bool,
    ) -> i32 {
        let vanilla_note = vanilla_file
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "(none)".to_owned());
        let result = Self::run_text_merge_inner(
            first,
            second,
            vanilla_file,
            output_path,
            follow_file_links,
            &self.settings,
            &self.messages,
        );
        self.details.borrow_mut().push(format!(
            "exit {result}: {} + {} -> {} (vanilla: {vanilla_note})",
            first.path.display(),
            second.path.display(),
            output_path.display()
        ));
        result
    }

    fn pack_bundle(&self, _source_directory: &Path, _output_directory: &Path) -> i32 {
        // Bundles pack through the blob-merge workflow, not the script path.
        1
    }

    fn generate_metadata(&self, _bundle_directory: &Path) -> i32 {
        1
    }
}

impl MergePrompts for AppMergeHost {
    fn retrieve_merged_bundle_path(&self) -> Option<String> {
        None
    }

    fn confirm_overwrite(&self, _output_path: &Path) -> bool {
        // Re-running a merge replaces its own output, the C# default flow.
        true
    }

    fn confirm_continue_after_canceled_merge(&self, _message: &str, _has_remaining: bool) -> bool {
        false
    }

    fn show_unpack_error(&self, message: &str) {
        self.messages.borrow_mut().push(message.to_owned());
    }

    fn show_cleanup_warning(&self, message: &str) {
        self.messages.borrow_mut().push(message.to_owned());
    }

    fn show_merge_report(
        &self,
        merge_num: usize,
        merge_total: usize,
        file1: &str,
        file2: &str,
        output_file: &str,
        mod_name1: &str,
        mod_name2: &str,
    ) {
        self.messages.borrow_mut().push(crate::localization::trf(
            "FileMerger",
            "Merging {0}/{1}: {2} and {3} from {4} and {5} into {6}.",
            &[
                merge_num.to_string(),
                merge_total.to_string(),
                file1.to_owned(),
                file2.to_owned(),
                mod_name1.to_owned(),
                mod_name2.to_owned(),
                output_file.to_owned(),
            ],
        ));
    }

    fn show_pack_report(&self, _bundle_path: &Path) {}
}

impl MergeWorkflowHost for AppMergeHost {
    fn settings(&self) -> &dyn EngineSettings {
        &self.settings
    }

    fn show_message(&self, message: &str) {
        self.messages.borrow_mut().push(message.to_owned());
    }

    fn show_error(&self, message: &str) {
        self.messages.borrow_mut().push(message.to_owned());
    }

    fn validate_scripts_directory(&self) -> bool {
        let Some(scripts) = self.game_paths().scripts_directory() else {
            return false;
        };
        smr_engine::app_paths::validate_scripts_directory(&scripts, &mut |message| {
            self.messages.borrow_mut().push(message.to_owned());
        })
    }

    fn retrieve_merged_mod_name(&self) -> Option<String> {
        Some(self.merged_mod_name())
    }

    fn confirm_remove_selected_merges(&self) -> bool {
        crate::localization::confirm_dialog(
            crate::localization::tr(
                "BlobMerge",
                "Remove the selected merges and associated script files? Unrelated merges will be kept.",
            ),
            crate::localization::tr("MainForm", "Delete Selected Merges"),
        )
    }

    fn confirm_edited_merge_outputs(
        &self,
        _paths: &[String],
        _backup_directory: &Path,
    ) -> EditedMergeOutputChoice {
        // The C# shows a dedicated form with a backup option; without it the
        // safe choice is to cancel rather than discard edited files.
        EditedMergeOutputChoice::Cancel
    }

    fn create_progress_reporter(&self) -> Box<dyn FnMut(&str, &str) + '_> {
        let progress = &self.progress;
        Box::new(move |phase: &str, action: &str| {
            progress.borrow_mut().push(format!("{phase}: {action}"));
        })
    }

    fn run_blob_removal(&self, removal: &mut dyn FnMut()) -> bool {
        // The C# runs the removal on a worker with a progress screen; the
        // port runs it inline on the caller's thread.
        removal();
        true
    }

    fn repack_bundle(&self, bundle_path: &Path) {
        // C# `MainForm.RepackBundle`: a fresh FileMerger over the inventory
        // the deletion service has just saved.
        let game_paths = self.game_paths();
        let mut session = smr_engine::workflow_contracts::MergeSession::for_game(game_paths);
        let inventory = session.load_inventory();
        let mut inventory = inventory;
        let mods_directory = self.settings.get("ModsDirectory");
        let mut merger = smr_engine::file_merger::FileMerger::new(
            &mut inventory,
            &mods_directory,
            self,
            self,
            None,
            None,
            None,
            None,
        );
        merger.repack_bundle(&bundle_path.to_string_lossy());
        session.set_inventory(Some(inventory));
        let _ = session.save_inventory();
    }

    fn refresh_trees(&self) {
        // The screens reload their state after the workflow returns.
    }
}

#[cfg(test)]
/// Tests that change the process working directory (the inventory lives
/// there) must hold this lock: the working directory is process-global.
pub(crate) static CWD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
