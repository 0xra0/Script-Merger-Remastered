//! Blob merges screen: readiness for every precompiled-script conflict the
//! scan registered, through the ported preflight-scan module.

use eframe::egui;
use smr_engine::app_settings::AppSettings;
use smr_engine::blob_merge_preflight_scan as preflight;
use smr_engine::game_tools;
use smr_engine::mod_file_index::ModFileIndex;

pub struct BlobMergesScreen {
    selected: Option<usize>,
    message: Option<String>,
    error: Option<String>,
    progress_message: Option<String>,
}

impl Default for BlobMergesScreen {
    fn default() -> Self {
        Self {
            selected: None,
            message: None,
            error: None,
            progress_message: None,
        }
    }
}

/// Settings stand-in for a missing portable file: every key is absent, which
/// makes KDiff3 fall back to its configured default behavior.
struct NoSettings;

impl smr_engine::workflow_contracts::EngineSettings for NoSettings {
    fn get(&self, _key: &str) -> Option<String> {
        None
    }
}

impl BlobMergesScreen {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        scan: &mut crate::scan_state::ScanState,
        settings: Option<&AppSettings>,
    ) {
        ui.heading("Script blob merges");
        let Some(index) = scan.index.as_mut() else {
            ui.label(
                "No scan results yet. Open \"Mods and load order\" and run a scan; \
                 blob-merge readiness is evaluated over the scanned conflicts.",
            );
            return;
        };

        if index.merge_preflight.is_none() {
            if ui.button("Prepare merge checks").clicked() {
                index.prepare_merge_checks(&[]);
                self.message = Some("Merge checks prepared.".to_owned());
            }
        }

        let Some(preflight_scan) = index.merge_preflight.as_deref_mut() else {
            ui.label(
                "No compiled-script conflicts were found, so there is nothing \
                 to merge on the blob side.",
            );
            if let Some(message) = &self.message {
                ui.label(egui::RichText::new(message).weak());
            }
            return;
        };

        ui.group(|ui| {
            ui.label(format!(
                "Merge plans evaluated: {} (reused from cache: {})",
                preflight_scan.plan_count(),
                if preflight_scan.reused() { "yes" } else { "no" }
            ));
            ui.label(format!(
                "Conflict candidates: {}, recovery candidates: {}",
                preflight_scan.conflict_candidate_count(),
                preflight_scan.recovery_candidate_count()
            ));
            ui.label(format!(
                "Preparation took {:.2}s.",
                preflight_scan.preparation_seconds()
            ));
        });

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "Readiness per precompiled-script conflict (single conflicts \
                 and connected groups are evaluated the same way the C# \
                 preflight does):",
            )
            .weak(),
        );

        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                let files = preflight_scan.files.clone();
                for position in 0..files.len() {
                    let readiness = preflight::inspect_file(preflight_scan, &files[position]);
                    let marker = if readiness.available { "✔" } else { "✖" };
                    let label = format!("{marker} {}", files[position].relative_path);
                    if ui
                        .selectable_label(self.selected == Some(position), label)
                        .clicked()
                    {
                        self.selected = Some(position);
                    }
                }
            });

        if let Some(selected) = self.selected {
            if let Some(file) = preflight_scan.files.get(selected).cloned() {
                let readiness = preflight::inspect_file(preflight_scan, &file);
                ui.add_space(8.0);
                ui.group(|ui| {
                    ui.label(egui::RichText::new(&file.relative_path).strong());
                    ui.label(format!(
                        "Merge available: {}",
                        if readiness.available { "yes" } else { "no" }
                    ));
                    if let Some(failure) = &readiness.failure {
                        ui.colored_label(egui::Color32::LIGHT_RED, failure.text.clone());
                    }
                    if let Some(blocking) = &readiness.blocking_enum {
                        ui.label(format!("Blocking enum: {blocking}"));
                    }
                    if let Some(inputs) = &readiness.merge_inputs {
                        ui.label(format!("Merge inputs: {}", inputs.join(", ")));
                    }
                    if let Some(inputs) = &readiness.blob_inputs {
                        ui.label(format!("Blob inputs: {}", inputs.join(", ")));
                    }
                    ui.label("Source mods:");
                    for source in file.active_sources() {
                        ui.label(format!("    - {}", source.name));
                    }
                    if readiness.available && ui.button("Create merge").clicked() {
                        self.execute_merge(scan, settings);
                    }
                });
            }
        }

        if let Some(message) = &self.progress_message {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(message).weak());
        }
        if let Some(message) = &self.message {
            ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_GREEN));
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }
}

impl BlobMergesScreen {
    /// `BlobMergePreflight.PrepareExecution` plus `BlobMergeWorkflow.Run` for
    /// the selected conflict: the required sources of the conflict become the
    /// selection, the text merges run through the configured KDiff3 and the
    /// applied merge lands in the merge inventory beside the scan's state.
    fn execute_merge(
        &mut self,
        scan: &mut crate::scan_state::ScanState,
        settings: Option<&AppSettings>,
    ) {
        self.error = None;
        self.message = None;
        let Some(index) = scan.index.as_mut() else {
            return;
        };
        let Some(merge_scan) = index.merge_preflight.as_deref_mut() else {
            self.error = Some("Prepare the merge checks before creating a merge.".to_owned());
            return;
        };
        let Some(selected) = self.selected else {
            return;
        };
        let Some(file) = merge_scan.files.get(selected).cloned() else {
            return;
        };

        let names =
            smr_engine::blob_conflict_selection::BlobConflictSelection::required_blob_sources(
                file.active_sources(),
            );
        if names.is_empty() {
            self.error =
                Some("The conflict has no conventional compiled sources to merge.".to_owned());
            return;
        }

        let sources = merge_scan.sources().to_vec();
        let current = merge_scan.current_settings().to_vec();
        let inventory_path = merge_scan.inventory_path().to_owned();
        let Some(mut loaded) = preflight::prepare_execution(merge_scan, &names, &sources, &current)
            .filter(|loaded| !loaded.selected.is_empty())
        else {
            self.error =
                Some("The merge cannot be prepared. Refresh conflicts and try again.".to_owned());
            return;
        };

        let selected_names = loaded.selected.clone();
        let work = smr_engine::blob_merge_store::BlobMergeStore::new_merge_work_directory();
        let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let stage_messages = messages.clone();
        let merge_errors = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        let settings_for_merge: Box<dyn smr_engine::workflow_contracts::EngineSettings> =
            match settings {
                Some(settings) => Box::new(settings.clone()),
                None => Box::new(NoSettings),
            };
        let text_merge_errors = merge_errors.clone();
        let mut text_merge = move |first: &smr_engine::workflow_contracts::TextMergeSource,
                                   second: &smr_engine::workflow_contracts::TextMergeSource,
                                   vanilla: Option<&std::path::Path>,
                                   output: &std::path::Path,
                                   follow_links: bool|
              -> i32 {
            let source = |origin: &smr_engine::workflow_contracts::TextMergeSource| {
                smr_engine::file_merger::MergeSourceInfo {
                    text_file: Some(origin.path.clone()),
                    bundle: None,
                    hash: None,
                    name: origin.mod_name.clone(),
                }
            };
            let captured = text_merge_errors.clone();
            let mut prompts = smr_engine::game_tools::KDiff3Prompts {
                show_error: &mut |message: &str, _title: &str| {
                    captured.lock().unwrap().push(message.to_owned());
                },
                show_message: &mut |message: &str, _title: &str| {
                    captured.lock().unwrap().push(message.to_owned());
                },
            };
            match game_tools::run(
                &source(first),
                &source(second),
                vanilla,
                &output.to_string_lossy(),
                follow_links,
                settings_for_merge.as_ref(),
                &mut prompts,
                &mut |executable: &str, arguments: &str| run_kdiff3(executable, arguments),
            ) {
                Ok(code) => code,
                Err(error) => {
                    captured.lock().unwrap().push(error);
                    1
                }
            }
        };

        let progress_messages = messages.clone();
        let mut plan_cache =
            smr_engine::merge_plan_persistence::PersistentExecutionPlanCache::for_application_storage(
                std::path::Path::new(&inventory_path)
                    .parent()
                    .unwrap_or(std::path::Path::new(".")),
            );

        let applied = smr_engine::blob_merge_workflow::run(
            &mut loaded,
            &selected_names,
            &work,
            &inventory_path,
            &mut text_merge,
            Some(&|message: &str| {
                progress_messages.lock().unwrap().push(message.to_owned());
            }),
            None,
            Some(&|phase: &str, action: &str| {
                stage_messages
                    .lock()
                    .unwrap()
                    .push(format!("{phase}: {action}"));
            }),
            &[],
            None,
            &mut plan_cache,
        );

        match applied {
            Ok(Some(applied)) => {
                self.message = Some(format!(
                    "Merge {} applied ({} inputs, {} outputs).",
                    applied.manifest.id,
                    applied.manifest.inputs.len(),
                    applied.manifest.outputs.len()
                ));
            }
            Ok(None) => {
                self.message = Some("The merge was canceled.".to_owned());
            }
            Err(error) => self.error = Some(error.0),
        }

        let merge_failure_text = {
            let errors = merge_errors.lock().unwrap();
            if errors.is_empty() {
                None
            } else {
                Some(errors.join("\n"))
            }
        };
        if let Some(failures) = merge_failure_text {
            self.error = Some(failures);
        }
        self.progress_message = messages.lock().unwrap().last().cloned();
        // The inventory changed; refresh the scan results on the next visit.
        scan.index = None;
        scan.summary = None;
        // Keep the app from re-showing stale conflicts after the merge.
        self.selected = None;
    }
}

/// The C# passes the KDiff3 command line to `Process.Start` as one string;
/// split it quote-aware for the direct spawn.
fn run_kdiff3(executable: &str, arguments: &str) -> i32 {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for character in arguments.chars() {
        match character {
            '"' => in_quotes = !in_quotes,
            ' ' if !in_quotes => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }

    match std::process::Command::new(executable).args(&parts).status() {
        Ok(status) => status.code().unwrap_or(-1),
        Err(error) => {
            eprintln!("KDiff3 could not be started: {error}");
            1
        }
    }
}
