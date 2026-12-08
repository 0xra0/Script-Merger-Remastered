//! The "Conflicts" screen: lists the conflicting files of the scanned
//! `ModFileIndex` and searches them through the ported
//! `conflict_search` helpers (`FindModMatches`/`FindFileMatches`).

use eframe::egui;
use smr_engine::conflict_search;
use smr_engine::mod_file::ModFile;

use crate::localization::{tr, trf};
use crate::scan_state::ScanState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Mods,
    Files,
}

pub struct ConflictsScreen {
    query: String,
    pub mode: SearchMode,
    selected: Option<usize>,
    /// Set by the `SearchMods`/`SearchFiles` shortcuts: the query field
    /// takes keyboard focus on the next frame.
    pub focus_query: bool,
}

impl Default for ConflictsScreen {
    fn default() -> Self {
        Self {
            query: String::new(),
            mode: SearchMode::Mods,
            selected: None,
            focus_query: false,
        }
    }
}

impl ConflictsScreen {
    /// The visible conflict list: the query filters through the ported
    /// search helpers; an empty query shows every conflict in index order.
    fn visible(&self, scan: &ScanState) -> Vec<usize> {
        let conflicts = scan.conflict_files();
        let Some(index) = scan.index.as_ref() else {
            return Vec::new();
        };
        if self.query.trim().is_empty() {
            return conflicts;
        }

        let items: Vec<ModFile> = conflicts
            .iter()
            .filter_map(|index_position| index.files.get(*index_position).cloned())
            .collect();
        let matches = match self.mode {
            SearchMode::Mods => conflict_search::find_mod_matches(&items, &self.query),
            SearchMode::Files => conflict_search::find_file_matches(&items, &self.query),
        };
        matches
            .into_iter()
            .map(|position| conflicts[position])
            .collect()
    }

    pub fn show(&mut self, ui: &mut egui::Ui, scan: &ScanState) {
        ui.heading(tr("Conflicts", "Conflict analysis"));
        let Some(index) = scan.index.as_ref() else {
            ui.label(tr(
                "Conflicts",
                "No scan results yet. Open \"Mods and load order\" and run a scan; this screen lists the conflicts the scan registered.",
            ));
            return;
        };

        let conflicts = scan.conflict_files();
        ui.label(trf(
            "Conflicts",
            "{0} conflicting files out of {1} indexed files.",
            &[conflicts.len().to_string(), index.files.len().to_string()],
        ));
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.add_sized(
                [360.0, 24.0],
                egui::TextEdit::singleline(&mut self.query).hint_text(tr(
                    "Conflicts",
                    "Search by mod or file — wildcards like * are supported",
                )),
            );
            if ui
                .selectable_label(self.mode == SearchMode::Mods, tr("Conflicts", "Mods"))
                .clicked()
            {
                self.mode = SearchMode::Mods;
                self.selected = None;
            }
            if ui
                .selectable_label(self.mode == SearchMode::Files, tr("Conflicts", "Files"))
                .clicked()
            {
                self.mode = SearchMode::Files;
                self.selected = None;
            }
        });

        ui.add_space(6.0);
        let visible = self.visible(scan);
        if self.query.trim().is_empty() {
            ui.label(
                egui::RichText::new(trf(
                    "Conflicts",
                    "Showing {0} conflicts.",
                    &[visible.len().to_string()],
                ))
                .weak(),
            );
        } else {
            ui.label(
                egui::RichText::new(trf(
                    "Conflicts",
                    "{0} matches for the query.",
                    &[visible.len().to_string()],
                ))
                .weak(),
            );
        }

        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("conflicts_scroll")
            .max_height(240.0)
            .show(ui, |ui| {
                for position in &visible {
                    let file = &index.files[*position];
                    let sources = conflict_search::ConflictSearchItem::display_source_names(file);
                    let label = if sources.is_empty() {
                        file.relative_path.clone()
                    } else {
                        format!("{} — {}", file.relative_path, sources.join(", "))
                    };
                    if ui
                        .selectable_label(self.selected == Some(*position), label)
                        .clicked()
                    {
                        self.selected = Some(*position);
                    }
                }
            });

        if let Some(selected) = self.selected {
            if let Some(file) = index.files.get(selected) {
                ui.add_space(10.0);
                ui.group(|ui| show_details(ui, file));
            }
        }
    }
}

fn show_details(ui: &mut egui::Ui, file: &ModFile) {
    ui.label(egui::RichText::new(&file.relative_path).strong());
    ui.label(trf(
        "Conflicts",
        "Category: {0}",
        &[file.category_definition().display_name().to_owned()],
    ));
    if let Some(bundle) = &file.bundle_name {
        ui.label(trf(
            "Conflicts",
            "Bundle: {0}",
            std::slice::from_ref(bundle),
        ));
    }

    ui.add_space(4.0);
    ui.label(tr("Conflicts", "Source mods:"));
    let sources = conflict_search::ConflictSearchItem::display_source_names(file);
    if sources.is_empty() {
        ui.label(egui::RichText::new(tr("Conflicts", "(none)")).weak());
    } else {
        for source in sources {
            ui.label(format!("    - {source}"));
        }
    }

    match file.conflict_analysis() {
        Ok(analysis) => {
            let flags = [
                (analysis.has_conflict, "conflict"),
                (
                    analysis.has_precompiled_priority_conflict,
                    "precompiled priority",
                ),
                (analysis.has_blob_loose_conflict, "blob/loose"),
                (analysis.has_wrapper_conflict, "wrapper"),
                (analysis.is_scoped_member, "scoped member"),
            ];
            let active: Vec<&str> = flags
                .iter()
                .filter(|(set, _)| *set)
                .map(|(_, name)| *name)
                .collect();
            if active.is_empty() {
                ui.label(
                    egui::RichText::new(tr("Conflicts", "No conflict flags recorded.")).weak(),
                );
            } else {
                ui.label(trf(
                    "Conflicts",
                    "Conflict kinds: {0}",
                    &[active.join(", ")],
                ));
            }
        }
        Err(error) => {
            ui.add_space(4.0);
            ui.colored_label(egui::Color32::LIGHT_RED, error.to_string());
        }
    }
}
