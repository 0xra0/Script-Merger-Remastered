//! End-to-end blob-merge validation against a real game installation,
//! without writing to it: the read-only scan runs over the installed Mods
//! folder, and the merge execution runs in a sandbox that copies only the
//! conflicting mods and redirects every write into a temporary directory.
//!
//! Usage:
//!   cargo run -p smr-engine --example end_to_end_real -- <remastered-game-root> <redkit-scripts>
//!
//! Stages:
//!   1. scan the real installation (read-only)
//!   2. prepare the merge checks and report per-conflict readiness
//!   3. sandbox: copy the first mergeable conflict's mods, re-scan and
//!      run `prepare_execution` + `blob_merge_workflow::run` with the
//!      text merges set to cancel

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use smr_engine::blob_merge_preflight_scan as preflight;
use smr_engine::game_paths::GamePaths;
use smr_engine::mod_file::LoadOrderSnapshot;
use smr_engine::mod_file_index::{ModFileIndex, ScanSettings};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: end_to_end_real <remastered-game-root> <redkit-scripts>");
        std::process::exit(2);
    }
    let game_root = args.remove(0);
    let vanilla_scripts = args.remove(0);
    // Proton prefixes can carry an empty uppercase `Mods` beside the real
    // lowercase one; prefer an existing lowercase directory like the
    // case-insensitive shim's derived lookup would on Windows.
    let mods_directory = if Path::new(&game_root).join("mods").is_dir() {
        Path::new(&game_root).join("mods")
    } else {
        Path::new(&game_root).join("Mods")
    };

    println!("== Stage 1: scan the real installation (read-only) ==");
    let game = GamePaths::for_folders(
        Some(&game_root),
        &mods_directory.to_string_lossy(),
        &vanilla_scripts,
    );
    let mut index = ModFileIndex::default();
    index.build(
        &game,
        &ScanSettings {
            check_scripts: true,
            check_bundles: false,
            merged_mod_name: Some("mod0000_MergedFiles".to_owned()),
            ignore_mod_names: Vec::new(),
            load_order: None,

            settings_path: None,
        },
        &[],
        None,
    );
    println!(
        "indexed {} files from {} mods; {} conflicts",
        index.files.len(),
        index.mod_count,
        index.conflicts().len()
    );

    println!("== Stage 2: merge checks and readiness ==");
    // A valid order snapshot that enables every scanned mod, so the C#
    // enabled-source rules apply.
    let mut mods: Vec<smr_engine::blob_dependency_analysis::BlobModLoadSetting> = Vec::new();
    let mut seen = HashSet::new();
    for file in &index.files {
        for source in &file.mods {
            if seen.insert(source.name.to_ascii_lowercase()) {
                mods.push(smr_engine::blob_dependency_analysis::BlobModLoadSetting {
                    mod_name: source.name.clone(),
                    ..smr_engine::blob_dependency_analysis::BlobModLoadSetting::new(&source.name)
                });
            }
        }
    }
    index.set_load_order_snapshot(LoadOrderSnapshot {
        is_valid: true,
        mods,
    });
    index.prepare_merge_checks(&[]);

    let Some(scan) = index.merge_preflight.as_deref_mut() else {
        println!("no compiled-script conflicts, nothing to merge");
        return;
    };
    println!(
        "preflight over {} conflicts: {} plans, {:.2}s",
        scan.files.len(),
        scan.plan_count(),
        scan.preparation_seconds()
    );

    // The C# inspects a conflict on demand; iterating all of them would
    // evaluate thousands of merge plans, so pick the first conflict whose
    // every source ships a compiled blob the workflow can consume.
    let mut sandbox_conflict: Option<(String, Vec<String>)> = None;
    let scanned_files = scan.files.clone();
    for file in &scanned_files {
        let names =
            smr_engine::blob_conflict_selection::BlobConflictSelection::required_blob_sources(
                file.active_sources(),
            );
        if names.len() < 2 {
            continue;
        }
        let all_blobs = names.iter().all(|name| {
            mods_directory
                .join(name)
                .join("content")
                .join("precompiled.rsblob")
                .is_file()
        });
        if all_blobs {
            sandbox_conflict = Some((file.relative_path.clone(), names));
            break;
        }
    }

    let Some((conflict_path, names)) = sandbox_conflict else {
        println!("no blob-backed conflict found; the execution stage is skipped");
        return;
    };
    println!(
        "candidate conflict: {conflict_path} — sources: {}",
        names.join(", ")
    );

    let readiness = {
        let file = scanned_files
            .iter()
            .find(|file| file.relative_path.eq_ignore_ascii_case(&conflict_path))
            .cloned()
            .expect("the candidate conflict is in the scan");
        preflight::inspect_file(scan, &file)
    };
    println!(
        "readiness: {}{}",
        if readiness.available {
            "mergeable"
        } else {
            "blocked"
        },
        readiness
            .failure
            .as_ref()
            .map(|failure| format!(" — {}", failure.text))
            .unwrap_or_default()
    );

    println!("== Stage 3: sandbox execution for {conflict_path} ==");
    let sandbox = PathBuf::from(format!("/tmp/smr-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sandbox);
    let sandbox_mods = sandbox.join("Mods");
    std::fs::create_dir_all(&sandbox_mods).unwrap();

    // The dependency closure of a merge reaches every mod whose compiled
    // types the plan can reference, so the sandbox copies every mod that
    // ships a compiled blob (21 folders, about 2 GiB here; the remaining
    // mods are bundle-only and cannot take part in a blob merge).
    let mut copied = Vec::new();
    for entry in std::fs::read_dir(&mods_directory).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let blob = entry.path().join("content").join("precompiled.rsblob");
        if !blob.is_file() {
            continue;
        }
        copy_dir(&entry.path(), &sandbox_mods.join(&name));
        copied.push(name);
    }
    println!("copied {} blob-backed mods into the sandbox", copied.len());

    let sandbox_game = GamePaths::for_folders(
        Some(&game_root),
        &sandbox_mods.to_string_lossy(),
        &vanilla_scripts,
    );
    // A load order every sandbox mod enabled, saved as the settings file the
    // merge workspace reads.
    let load_order_directory = sandbox.join("Settings");
    std::fs::create_dir_all(&load_order_directory).unwrap();
    let load_order_mods: Vec<smr_engine::load_order::ModLoadSetting> = copied
        .iter()
        .map(|name| smr_engine::load_order::ModLoadSetting {
            mod_name: name.clone(),
            is_enabled: Some(true),
            ..smr_engine::load_order::ModLoadSetting {
                mod_name: name.clone(),
                vk: None,
                is_enabled: Some(true),
                priority: None,
                is_external: false,
                state_known: true,
                mod_io_id: 0,
                origin: None,
            }
        })
        .collect();
    smr_engine::custom_load_order::save(&load_order_mods, &load_order_directory.to_string_lossy())
        .unwrap();
    let sandbox_settings_path = load_order_directory.join("mods.settings");

    let mut sandbox_index = ModFileIndex::default();
    sandbox_index.build(
        &sandbox_game,
        &ScanSettings {
            check_scripts: true,
            check_bundles: false,
            merged_mod_name: Some("mod0000_MergedFiles".to_owned()),
            ignore_mod_names: Vec::new(),
            load_order: None,
            settings_path: Some(sandbox_settings_path.to_string_lossy().into_owned()),
        },
        &[],
        None,
    );

    // The snapshot must match the saved file byte for byte, because the
    // merge workspace re-parses the settings and compares fingerprints.
    let parsed = smr_engine::custom_load_order::parse_file_to_mods(&sandbox_settings_path, false)
        .unwrap_or_default();
    let sandbox_order: Vec<smr_engine::blob_dependency_analysis::BlobModLoadSetting> = parsed
        .iter()
        .map(smr_engine::blob_dependency_analysis::BlobModLoadSetting::from_canonical)
        .collect();
    sandbox_index.set_load_order_snapshot(LoadOrderSnapshot {
        is_valid: true,
        mods: sandbox_order.clone(),
    });
    sandbox_index.prepare_merge_checks(&[]);
    let Some(sandbox_scan) = sandbox_index.merge_preflight.as_deref_mut() else {
        println!("the sandbox scan found no compiled-script conflicts");
        return;
    };

    let target = sandbox_scan
        .files
        .iter()
        .find(|file| file.relative_path.eq_ignore_ascii_case(&conflict_path))
        .cloned();
    let Some(file) = target else {
        println!("the conflict did not survive the sandbox copy");
        return;
    };

    let sources = sandbox_scan.sources().to_vec();
    let settings = sandbox_scan.current_settings().to_vec();
    let inventory_path = sandbox_scan.inventory_path().to_owned();
    let selected_names =
        smr_engine::blob_conflict_selection::BlobConflictSelection::required_blob_sources(
            file.active_sources(),
        );
    let Some(mut loaded) =
        preflight::prepare_execution(sandbox_scan, &selected_names, &sources, &settings)
    else {
        println!(
            "prepare_execution refused the merge (failure: {:?})",
            sandbox_scan.failure()
        );
        return;
    };
    println!(
        "prepared: {} selected sources, {} modules",
        loaded.selected.len(),
        loaded.modules.len()
    );

    let selected = loaded.selected.clone();
    let work = smr_engine::blob_merge_store::BlobMergeStore::new_merge_work_directory();
    let mut plan_cache =
        smr_engine::merge_plan_persistence::PersistentExecutionPlanCache::for_application_storage(
            Path::new(&inventory_path)
                .parent()
                .unwrap_or(Path::new(".")),
        );

    let applied = smr_engine::blob_merge_workflow::run(
        &mut loaded,
        &selected,
        &work,
        &inventory_path,
        // Required text merges cancel, like a user closing the KDiff3 window.
        &mut |_, _, _, _, _| 1,
        Some(&|message: &str| println!("  progress: {message}")),
        None,
        Some(&|phase: &str, action: &str| println!("  stage: {phase} {action}")),
        &[],
        None,
        &mut plan_cache,
    );

    match applied {
        Ok(Some(applied)) => println!(
            "merge applied: id {} with {} inputs and {} outputs (sandbox)",
            applied.manifest.id,
            applied.manifest.inputs.len(),
            applied.manifest.outputs.len()
        ),
        Ok(None) => println!(
            "the merge was canceled at the text-merge stage (planning and \
             compilation validated up to that point)"
        ),
        Err(error) => println!("the merge failed: {}", error.0),
    }

    let _ = std::fs::remove_dir_all(&sandbox);
}

fn copy_dir(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let destination = target.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &destination);
        } else {
            std::fs::copy(entry.path(), destination).unwrap();
        }
    }
}
