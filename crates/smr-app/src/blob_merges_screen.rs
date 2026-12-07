//! Blob merges screen: readiness for every precompiled-script conflict the
//! scan registered, through the ported preflight-scan module.

use eframe::egui;
use smr_engine::blob_merge_preflight_scan as preflight;
use smr_engine::mod_file_index::ModFileIndex;

pub struct BlobMergesScreen {
    selected: Option<usize>,
    message: Option<String>,
}

impl Default for BlobMergesScreen {
    fn default() -> Self {
        Self {
            selected: None,
            message: None,
        }
    }
}

impl BlobMergesScreen {
    pub fn show(&mut self, ui: &mut egui::Ui, scan: &mut crate::scan_state::ScanState) {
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
                    ui.label(format!("Source mods:"));
                    for source in file.active_sources() {
                        ui.label(format!("    - {}", source.name));
                    }
                });
            }
        }
    }
}
