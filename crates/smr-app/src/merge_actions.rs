//! "Create all script merges": the conflicts-page action that drives the
//! ported `FileMerger` over every indexed script conflict (C#
//! `MainForm.CreateAllScriptMerges` and `MergeFilesAsync` with loose
//! scripts). The engine machinery is the statement-for-statement port; this
//! module is the host layer that feeds it from the app's settings and
//! captures progress for the UI.

use std::path::{Path, PathBuf};

use smr_engine::app_settings::AppSettings;
use smr_engine::file_merger::{FileMergeSelection, FileMerger};
use smr_engine::merge_inventory::InventoryFileHash;
use smr_engine::merge_inventory_store::MergeInventoryStore;
use smr_engine::merge_selection::{MergeSelection, MergeSelectionSource};
use smr_engine::mod_file_categories::CategoryId;

use crate::localization::{tr, trf};
use crate::scan_state::ScanState;

/// The result of one "Create all script merges" click: a UI-ready summary
/// plus any engine warnings worth keeping on screen.
pub struct ScriptMergeOutcome {
    pub summary: String,
    pub warnings: Vec<String>,
    /// Per-merge diagnostics: the compared sources and the engine exit
    /// code. Shown when a merge produces nothing, so failures are visible.
    pub details: Vec<String>,
}

use crate::host::{merged_mod_name_of, AppMergeHost};

/// The script conflicts of the current scan as `FileMergeSelection`s, in
/// index order. Bundle conflicts stay out: the blob-merge screen owns them.
/// Source paths go through `ModFile.GetModFile` (C# parity: the indexed
/// `SourceFilePath` is often empty for loose scripts).
fn script_merge_selections(
    scan: &ScanState,
    game: &smr_engine::game_paths::GamePaths,
) -> Vec<MergeSelection> {
    let Some(index) = scan.index.as_ref() else {
        return Vec::new();
    };

    index
        .conflicts()
        .into_iter()
        .filter_map(|file_index| {
            let file = &index.files[file_index];
            if file.bundle_name.is_some() {
                return None;
            }
            if file.category() != CategoryId::Script {
                return None;
            }

            let sources = file
                .mods
                .iter()
                .map(|entry| MergeSelectionSource {
                    name: entry.name.clone(),
                    is_selected: true,
                    file_path: file.get_mod_file(&entry.name, game).ok(),
                    hash: Some(InventoryFileHash {
                        hash: entry.hash.clone(),
                        bundle_name: entry.bundle_name.clone(),
                        source_directory: entry.source_directory.clone(),
                        source_file_path: entry.source_file_path.clone(),
                        origin: entry.origin.clone(),
                        mod_io_id: entry.mod_io_id,
                        name: entry.name.clone(),
                        is_outdated: entry.is_outdated,
                    }),
                })
                .collect();

            Some(MergeSelection {
                relative_path: file.relative_path.clone(),
                category: Some(CategoryId::Script),
                has_ordinary_merges: true,
                // C# `AddConflictFileNode`: the file node's path is the
                // vanilla file for scripts, which `MergeSelection.VanillaPath`
                // carries into `FileMerger`.
                vanilla_path: file.get_vanilla_file(game).ok(),
                sources,
                ..MergeSelection::default()
            })
        })
        .collect()
}

/// C# `CreateAllScriptMerges`: merge every script conflict of the current
/// scan through the ported `FileMerger`.
pub fn create_all_script_merges(
    scan: &mut ScanState,
    settings: Option<&AppSettings>,
) -> Option<ScriptMergeOutcome> {
    let settings = settings?;

    let mods_directory = settings.get("ModsDirectory");
    if mods_directory.trim().is_empty() {
        return None;
    }
    let merged_mod_name = merged_mod_name_of(settings);

    let game_directory = settings.get("GameDirectory");
    let game = smr_engine::game_paths::GamePaths::from_parts(
        Some(&game_directory),
        Some(&mods_directory),
        None,
    );
    let entries = script_merge_selections(scan, &game);
    if entries.is_empty() {
        return None;
    }

    let inventory_path = merge_inventory_path();
    let store = MergeInventoryStore::new(&inventory_path);
    let mods_root = PathBuf::from(&mods_directory);
    let resolve_mod_file = move |merge: &smr_engine::merge_inventory::InventoryMerge,
                                 hash: &InventoryFileHash|
          -> Option<PathBuf> {
        let direct = hash
            .source_file_path
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| {
                hash.source_directory
                    .as_deref()
                    .map(|directory| Path::new(directory).join(&merge.relative_path))
            });
        match direct {
            Some(path) if path.is_file() => Some(path),
            _ => {
                // Fall back to the merged mod folder copy the inventory
                // already recorded.
                let fallback = mods_root
                    .join(&merge.merged_mod_name)
                    .join(&merge.relative_path);
                fallback.is_file().then_some(fallback)
            }
        }
    };
    let mut inventory = store.load_and_backfill_hashes(resolve_mod_file);

    let host = AppMergeHost::new(settings.clone());
    let prompts = &host;
    let selections: Vec<&MergeSelection> = entries.iter().collect();
    let merge_entries: Vec<FileMergeSelection<'_>> = selections
        .iter()
        .map(|selection| FileMergeSelection {
            selection,
            category: CategoryId::Script,
        })
        .collect();

    {
        let mut merger = FileMerger::new(
            &mut inventory,
            &mods_directory,
            &host,
            prompts,
            None,
            None,
            None,
            None,
        );
        merger.merge(&merge_entries, &merged_mod_name);
    }

    if let Err(error) = store.save(&inventory) {
        return Some(ScriptMergeOutcome {
            summary: tr("MainForm", "The merge inventory could not be saved.")
                + " "
                + &error.to_string(),
            warnings: host.messages.into_inner(),
            details: host.details.into_inner(),
        });
    }

    // The scan results are stale: the merged mod now provides the merged
    // files, so the conflicts disappear on the next scan.
    scan.index = None;
    scan.summary = None;

    let warnings = host.take_messages();
    let details = host.take_details();
    let merged_count = inventory.merges.len();
    let output_count = inventory
        .merges
        .iter()
        .map(|merge| merge.mods.len())
        .sum::<usize>();
    let summary = trf(
        "Conflicts",
        "Script merges created: {0} ({1} outputs).",
        &[merged_count.to_string(), output_count.to_string()],
    );
    Some(ScriptMergeOutcome {
        summary,
        warnings,
        details,
    })
}

/// C# `GamePaths.InventoryFile`: the inventory lives in the application's
/// working directory.
fn merge_inventory_path() -> PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("MergeInventory.xml")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End-to-end: scan a sandbox game tree with two conflicting mods and
    /// create the merge through the app wiring, then check the merged mod
    /// folder and the inventory.
    #[test]
    fn create_all_script_merges_merges_the_scan_conflicts() {
        let _cwd_guard = crate::host::CWD_LOCK.lock().unwrap();
        let root = std::env::temp_dir().join(format!("smr-merge-e2e-{:?}", std::process::id()));
        let game = root.join("game");
        // Vanilla defines one function; modAlpha raises the damage and
        // modBeta adds a new function: complementary changes that the
        // three-way merge can resolve automatically.
        let vanilla = game.join("content").join("content0").join("scripts");
        std::fs::create_dir_all(&vanilla).unwrap();
        std::fs::write(
            vanilla.join("game.ws"),
            "function GetDamage(): int\r\n{\r\n\treturn 5;\r\n}\r\n",
        )
        .unwrap();
        let alpha = game
            .join("mods")
            .join("modAlpha")
            .join("content")
            .join("scripts");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::write(
            alpha.join("game.ws"),
            "function GetDamage(): int\r\n{\r\n\treturn 15;\r\n}\r\n",
        )
        .unwrap();
        let beta = game
            .join("mods")
            .join("modBeta")
            .join("content")
            .join("scripts");
        std::fs::create_dir_all(&beta).unwrap();
        std::fs::write(
            beta.join("game.ws"),
            "function GetDamage(): int\r\n{\r\n\treturn 5;\r\n}\r\n\r\nfunction GetArmor(): int\r\n{\r\n\treturn 7;\r\n}\r\n",
        )
        .unwrap();

        let game_root = game.to_string_lossy().into_owned();
        let game_paths =
            smr_engine::game_paths::GamePaths::from_parts(Some(&game_root), None, None);
        let scan_settings = smr_engine::mod_file_index::ScanSettings {
            check_scripts: true,
            check_bundles: false,
            ..Default::default()
        };
        let mut index = smr_engine::mod_file_index::ModFileIndex::default();
        index.build(&game_paths, &scan_settings, &[], None);
        assert_eq!(
            index.conflicts().len(),
            1,
            "the sandbox must scan to one conflict"
        );
        for file_index in index.conflicts() {
            let file = &index.files[file_index];
            assert!(!file.mods.is_empty());
            assert!(file
                .mods
                .iter()
                .all(|source| source.name.starts_with("mod")));
        }

        let settings_file = root.join("settings.xml");
        let mut settings =
            AppSettings::new(&settings_file.to_string_lossy()).expect("portable settings file");
        settings.set("GameDirectory", &game_root);
        settings.set("ModsDirectory", game.join("mods").to_string_lossy());
        settings.set("MergedModName", "modMerged");

        let mut scan = crate::scan_state::ScanState {
            index: Some(index),
            ..Default::default()
        };
        let previous = std::env::current_dir().unwrap();
        std::env::set_current_dir(&root).unwrap();
        let outcome = create_all_script_merges(&mut scan, Some(&settings));
        std::env::set_current_dir(previous).unwrap();

        let outcome = outcome.expect("the merge action must produce an outcome");
        for warning in &outcome.warnings {
            println!("warning: {warning}");
        }
        assert!(outcome.warnings.is_empty(), "no warnings expected");

        let merged = game
            .join("mods")
            .join("modMerged")
            .join("content")
            .join("scripts")
            .join("game.ws");
        assert!(merged.is_file(), "merged output must exist");
        let text = std::fs::read_to_string(&merged).unwrap();
        assert!(
            text.contains("return 15;"),
            "modAlpha change merged: {text}"
        );
        assert!(
            text.contains("return 7;"),
            "modBeta addition merged: {text}"
        );
        assert!(
            text.contains("GetDamage"),
            "vanilla baseline present: {text}"
        );

        std::fs::remove_dir_all(&root).unwrap();
    }
}
