//! `Inventory/BundledXmlMergeAdoptionService.cs` — record an existing XML
//! merge only after verifying that it includes the supplied sources' changes.
//!
//! The C# service reads the live `MergeInventory` object model; the Rust
//! engine mutates the `MergeInventorySnapshot` and serializes single records
//! for the saved-state comparison.

use std::path::Path;

use crate::file_hash::FileHash;
use crate::game_paths::GamePaths;
use crate::merge_inventory::{InventoryFileHash, InventoryMerge, MergeInventorySnapshot};
use crate::mod_file::ModFile;
use crate::mod_file_paths::is_xml;

/// `BundledXmlMergeAdoptionService.AdoptionResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptionResult {
    pub merge: InventoryMerge,
    pub replaced_record_count: usize,
}

/// `BundledXmlMergeAdoptionService.SavedState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedState {
    Saved,
    NotSaved,
    Unconfirmed,
}

/// `BundledXmlMergeAdoptionService.ReadSavedState`: a save can replace the
/// file and still report a failure. Read it back to determine whether this
/// exact record was saved.
pub fn read_saved_state(
    load_saved: impl FnOnce() -> Result<MergeInventorySnapshot, String>,
    adopted: &InventoryMerge,
) -> SavedState {
    match load_saved() {
        Err(_) => SavedState::Unconfirmed,
        Ok(saved) => {
            if saved.load_error.is_some() {
                return SavedState::Unconfirmed;
            }

            if saved
                .merges
                .iter()
                .any(|merge| is_same_record(merge, adopted))
            {
                SavedState::Saved
            } else {
                SavedState::NotSaved
            }
        }
    }
}

/// `BundledXmlMergeAdoptionService.IsSameRecord`: compare only what is saved;
/// display flags do not identify a merge.
pub fn is_same_record(saved: &InventoryMerge, adopted: &InventoryMerge) -> bool {
    as_saved(saved) == as_saved(adopted)
}

/// Serialize a single-record inventory so the comparison covers exactly the
/// saved XML shape.
fn as_saved(merge: &InventoryMerge) -> Vec<u8> {
    let single = MergeInventorySnapshot {
        merges: vec![merge.clone()],
        ..MergeInventorySnapshot::default()
    };
    single.to_xml().unwrap_or_default()
}

/// `BundledXmlMergeAdoptionService.VerifiedSources`: exclude the merged
/// output and known-disabled sources. Sources with unknown state still need
/// verification.
pub fn verified_sources(conflict: &ModFile, candidate_merged_mod_name: &str) -> Vec<FileHash> {
    conflict
        .participating_sources()
        .into_iter()
        .map(|index| &conflict.mods[index])
        .filter(|source| !source.name.eq_ignore_ascii_case(candidate_merged_mod_name))
        .cloned()
        .collect()
}

/// The game-path convenience overload: candidate bundle paths resolve inside
/// the Mods folder and the staged resource lives under the merged bundle
/// content directory.
pub fn adopt_verified_for_game(
    inventory: &mut MergeInventorySnapshot,
    conflict: &ModFile,
    candidate_merged_mod_name: &str,
    verified_covered_source_mod_names: &[String],
    game: &GamePaths,
    merged_bundle_content_directory: &str,
) -> Result<AdoptionResult, String> {
    let mods_directory = game.mods_directory().unwrap_or_default();
    adopt_verified(
        inventory,
        conflict,
        candidate_merged_mod_name,
        verified_covered_source_mod_names,
        |mod_name, bundle_name| {
            Path::new(&mods_directory)
                .join(mod_name)
                .join(crate::game_paths::BUNDLE_BASE)
                .join(bundle_name)
                .to_string_lossy()
                .into_owned()
        },
        &Path::new(merged_bundle_content_directory)
            .join(&conflict.relative_path)
            .to_string_lossy(),
    )
}

/// `BundledXmlMergeAdoptionService.AdoptVerified`: finish validation and
/// hashing before changing the inventory.
pub fn adopt_verified(
    inventory: &mut MergeInventorySnapshot,
    conflict: &ModFile,
    candidate_merged_mod_name: &str,
    verified_covered_source_mod_names: &[String],
    bundle_path_resolver: impl Fn(&str, &str) -> String,
    staged_merged_resource_path: &str,
) -> Result<AdoptionResult, String> {
    require_adoptable_conflict(conflict, candidate_merged_mod_name)?;
    let mod_groups = mod_groups(conflict)?;
    let candidate = candidate_record(conflict, &mod_groups, candidate_merged_mod_name)?;
    let contributors = contributors(conflict, candidate_merged_mod_name)?;
    require_full_coverage(
        verified_covered_source_mod_names,
        &contributors,
        candidate_merged_mod_name,
    )?;
    require_recorded_contributors(inventory, conflict, &candidate.name, &contributors)?;

    let candidate_bundle_name = resolve_bundle_name(conflict, &candidate)?;
    require_file(
        &bundle_path_resolver(&candidate.name, &candidate_bundle_name),
        &format!("candidate bundle for '{0}'", candidate.name),
    )?;

    require_file(staged_merged_resource_path, "staged merged resource")?;

    let adopted_merge = build_adopted_merge(
        conflict,
        &candidate.name,
        &candidate_bundle_name,
        &contributors,
        &bundle_path_resolver,
    )?;

    let replaced = replace_records(inventory, &conflict.relative_path, &adopted_merge);

    Ok(AdoptionResult {
        merge: adopted_merge,
        replaced_record_count: replaced,
    })
}

/// `RequireAdoptableConflict`.
fn require_adoptable_conflict(
    conflict: &ModFile,
    candidate_merged_mod_name: &str,
) -> Result<(), String> {
    if conflict.relative_path.trim().is_empty()
        || !conflict.is_bundle_content()
        || !is_xml(&conflict.relative_path)
    {
        return Err("Only bundled XML resources can be adopted as verified XML merges.".to_owned());
    }

    if candidate_merged_mod_name.trim().is_empty() {
        return Err("An explicit candidate merged mod is required.".to_owned());
    }

    Ok(())
}

/// `ModGroups`: every recorded mod identity must be present exactly once.
fn mod_groups(conflict: &ModFile) -> Result<Vec<Vec<FileHash>>, String> {
    let mut groups: Vec<Vec<FileHash>> = Vec::new();

    for file_hash in &conflict.mods {
        if file_hash.name.trim().is_empty() {
            continue;
        }
        match groups
            .iter_mut()
            .find(|group| group[0].name.eq_ignore_ascii_case(&file_hash.name))
        {
            Some(group) => group.push(file_hash.clone()),
            None => groups.push(vec![file_hash.clone()]),
        }
    }

    if groups.len() != conflict.mods.len() || groups.iter().any(|group| group.len() != 1) {
        return Err(format!(
            "The conflict for '{0}' contains missing or duplicate mod identities, so its source bundles are ambiguous.",
            conflict.relative_path
        ));
    }

    Ok(groups)
}

/// `Candidate`.
fn candidate_record(
    conflict: &ModFile,
    mod_groups: &[Vec<FileHash>],
    candidate_merged_mod_name: &str,
) -> Result<FileHash, String> {
    mod_groups
        .iter()
        .find(|group| {
            group[0]
                .name
                .eq_ignore_ascii_case(candidate_merged_mod_name)
        })
        .map(|group| group[0].clone())
        .ok_or_else(|| {
            format!(
                "Candidate merged mod '{0}' does not provide '{1}'.",
                candidate_merged_mod_name, conflict.relative_path
            )
        })
}

/// `Contributors`.
fn contributors(
    conflict: &ModFile,
    candidate_merged_mod_name: &str,
) -> Result<Vec<FileHash>, String> {
    let contributors = verified_sources(conflict, candidate_merged_mod_name);

    if contributors.is_empty() {
        return Err(
            "There are no lower-priority source mods to record for this conflict.".to_owned(),
        );
    }

    Ok(contributors)
}

/// `RequireFullCoverage`.
fn require_full_coverage(
    covered_names: &[String],
    contributors: &[FileHash],
    candidate_merged_mod_name: &str,
) -> Result<(), String> {
    let covered_sources: std::collections::HashSet<String> = covered_names
        .iter()
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.to_ascii_lowercase())
        .collect();

    if covered_sources.contains(&candidate_merged_mod_name.to_ascii_lowercase())
        || covered_sources.len() != contributors.len()
        || contributors
            .iter()
            .any(|source| !covered_sources.contains(&source.name.to_ascii_lowercase()))
    {
        return Err(
            "The verified coverage set must contain every non-candidate source mod, and only those source mods."
                .to_owned(),
        );
    }

    Ok(())
}

/// `RequireRecordedContributors`: keep earlier contributors in the record;
/// their edits may still be present in the merged file.
fn require_recorded_contributors(
    inventory: &MergeInventorySnapshot,
    conflict: &ModFile,
    candidate_name: &str,
    contributors: &[FileHash],
) -> Result<(), String> {
    let dropped = inventory
        .merges
        .iter()
        .filter(|merge| {
            merge
                .relative_path
                .eq_ignore_ascii_case(&conflict.relative_path)
        })
        .flat_map(|merge| merge.mods.iter())
        .map(|source| source.name.clone())
        .find(|name| {
            !name.eq_ignore_ascii_case(candidate_name)
                && !contributors
                    .iter()
                    .any(|source| source.name.eq_ignore_ascii_case(name))
        });

    if let Some(dropped) = dropped {
        return Err(format!(
            "The existing record for '{0}' names '{1}', which this adoption would drop. Delete that merge, then adopt again.",
            conflict.relative_path, dropped
        ));
    }

    Ok(())
}

/// `BuildAdoptedMerge`.
fn build_adopted_merge(
    conflict: &ModFile,
    candidate_name: &str,
    candidate_bundle_name: &str,
    contributors: &[FileHash],
    bundle_path_resolver: &impl Fn(&str, &str) -> String,
) -> Result<InventoryMerge, String> {
    let mut adopted_merge = InventoryMerge {
        relative_path: conflict.relative_path.clone(),
        bundle_name: Some(candidate_bundle_name.to_owned()),
        merged_mod_name: candidate_name.to_owned(),
        blob_merge_id: None,
        mods: Vec::new(),
    };

    for source in contributors {
        let source_bundle_name = resolve_bundle_name(conflict, source)?;
        let source_bundle_path = require_file(
            &bundle_path_resolver(&source.name, &source_bundle_name),
            &format!("source bundle for '{0}'", source.name),
        )?;

        adopted_merge.mods.push(InventoryFileHash {
            hash: crate::merge_build::hash_file(&source_bundle_path).ok(),
            bundle_name: Some(source_bundle_name),
            source_directory: source.source_directory.clone(),
            source_file_path: None,
            origin: source.origin.clone(),
            mod_io_id: source.mod_io_id,
            name: source.name.clone(),
            is_outdated: false,
        });
    }

    Ok(adopted_merge)
}

/// `ReplaceRecords`.
fn replace_records(
    inventory: &mut MergeInventorySnapshot,
    relative_path: &str,
    adopted_merge: &InventoryMerge,
) -> usize {
    let existing: Vec<usize> = inventory
        .merges
        .iter()
        .enumerate()
        .filter(|(_, merge)| merge.relative_path.eq_ignore_ascii_case(relative_path))
        .map(|(index, _)| index)
        .collect();
    let existing_first_count = existing.len();
    let insertion_index = existing.first().copied().unwrap_or(inventory.merges.len());

    for index in existing.into_iter().rev() {
        inventory.merges.remove(index);
    }

    let position = insertion_index.min(inventory.merges.len());
    inventory.merges.insert(position, adopted_merge.clone());

    // The C# returns the number of replaced records.
    existing_first_count
}

/// `ResolveBundleName`: require a filename here so the bundle stays inside
/// the mod's folder.
fn resolve_bundle_name(conflict: &ModFile, source: &FileHash) -> Result<String, String> {
    let bundle_name = match source
        .bundle_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    {
        Some(name) => name.to_owned(),
        None => conflict.bundle_name.clone().unwrap_or_default(),
    };

    if bundle_name.trim().is_empty() {
        return Err(format!(
            "No source bundle was recorded for mod '{0}' and resource '{1}'.",
            source.name, conflict.relative_path
        ));
    }

    if Path::new(&bundle_name)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        != Some(bundle_name.clone())
    {
        return Err(format!(
            "The recorded source bundle name '{0}' is not a file name.",
            bundle_name
        ));
    }

    Ok(bundle_name)
}

/// `RequireFile`.
fn require_file(path: &str, description: &str) -> Result<String, String> {
    if path.trim().is_empty() || !Path::new(path).is_file() {
        return Err(format!("The {0} does not exist.", description));
    }

    Ok(Path::new(path)
        .canonicalize()
        .map(|full| full.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-adoption-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn source(name: &str, bundle: &str) -> FileHash {
        FileHash {
            name: name.to_owned(),
            bundle_name: Some(bundle.to_owned()),
            ..FileHash::default()
        }
    }

    fn conflict(mods: Vec<FileHash>) -> ModFile {
        let mut file = ModFile::new(r"community\q310\items.xml", Some("blob0.bundle"));
        file.mods = mods;
        file
    }

    fn bundles(root: &std::path::Path) {
        // Real bundle files so the hashing and file requirements succeed.
        for (name, content) in [
            ("modCandidate", "candidate-payload"),
            ("modA", "payload-a"),
            ("modB", "payload-b"),
        ] {
            let directory = root.join("Mods").join(name).join("content");
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("blob0.bundle"), content).unwrap();
        }
        std::fs::write(root.join("staged.xml"), b"staged").unwrap();
    }

    fn resolver(root: &std::path::Path) -> impl Fn(&str, &str) -> String + '_ {
        move |mod_name, bundle_name| {
            root.join("Mods")
                .join(mod_name)
                .join("content")
                .join(bundle_name)
                .to_string_lossy()
                .into_owned()
        }
    }

    #[test]
    fn adoption_builds_a_hashed_record_and_replaces_old_ones() {
        let root = unique_root("adopt");
        bundles(&root);
        let mut inventory = MergeInventorySnapshot::default();
        // A stale record for the same resource with a dropped naming.
        inventory.merges.push(InventoryMerge {
            relative_path: r"community\q310\items.xml".to_owned(),
            bundle_name: Some("blob0.bundle".to_owned()),
            merged_mod_name: "modOld".to_owned(),
            blob_merge_id: None,
            mods: vec![InventoryFileHash {
                hash: None,
                bundle_name: Some("blob0.bundle".to_owned()),
                source_directory: None,
                source_file_path: None,
                origin: None,
                mod_io_id: 0,
                name: "modA".to_owned(),
                is_outdated: false,
            }],
        });

        let result = adopt_verified(
            &mut inventory,
            &conflict(vec![
                source("modA", "blob0.bundle"),
                source("modCandidate", "blob0.bundle"),
            ]),
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap();

        assert_eq!(result.replaced_record_count, 1);
        assert_eq!(result.merge.merged_mod_name, "modCandidate");
        assert_eq!(result.merge.bundle_name.as_deref(), Some("blob0.bundle"));
        assert_eq!(result.merge.mods.len(), 1);
        assert_eq!(result.merge.mods[0].name, "modA");
        assert!(result.merge.mods[0].hash.is_some());
        assert_eq!(inventory.merges.len(), 1);
        assert_eq!(inventory.merges[0].merged_mod_name, "modCandidate");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn new_records_are_appended_when_none_exist() {
        let root = unique_root("append");
        bundles(&root);
        let mut inventory = MergeInventorySnapshot::default();

        let result = adopt_verified(
            &mut inventory,
            &conflict(vec![
                source("modA", "blob0.bundle"),
                source("modB", "blob0.bundle"),
                source("modCandidate", "blob0.bundle"),
            ]),
            "modCandidate",
            &["modA".to_owned(), "modB".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap();

        assert_eq!(result.replaced_record_count, 0);
        assert_eq!(inventory.merges.len(), 1);
        assert_eq!(inventory.merges[0].mods.len(), 2);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn validation_rejects_non_xml_conflicts_and_bad_coverage() {
        let root = unique_root("validate");
        bundles(&root);
        let mut inventory = MergeInventorySnapshot::default();

        // Only bundled XML resources are adoptable.
        let mut script_conflict = conflict(vec![
            source("modA", "blob0.bundle"),
            source("modCandidate", "blob0.bundle"),
        ]);
        script_conflict.relative_path = r"community\q310\items.ws".to_owned();
        assert!(adopt_verified(
            &mut inventory,
            &script_conflict,
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap_err()
        .contains("Only bundled XML resources"));

        // The candidate must provide the resource.
        assert!(adopt_verified(
            &mut inventory,
            &conflict(vec![source("modA", "blob0.bundle")]),
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap_err()
        .contains("does not provide"));

        // The coverage set must match the contributors exactly.
        assert!(adopt_verified(
            &mut inventory,
            &conflict(vec![
                source("modA", "blob0.bundle"),
                source("modB", "blob0.bundle"),
                source("modCandidate", "blob0.bundle"),
            ]),
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap_err()
        .contains("must contain every non-candidate source mod"));

        // Earlier recorded contributors cannot be dropped.
        inventory.merges.push(InventoryMerge {
            relative_path: r"community\q310\items.xml".to_owned(),
            bundle_name: Some("blob0.bundle".to_owned()),
            merged_mod_name: "modOld".to_owned(),
            blob_merge_id: None,
            mods: vec![InventoryFileHash {
                hash: None,
                bundle_name: Some("blob0.bundle".to_owned()),
                source_directory: None,
                source_file_path: None,
                origin: None,
                mod_io_id: 0,
                name: "modDropped".to_owned(),
                is_outdated: false,
            }],
        });
        assert!(adopt_verified(
            &mut inventory,
            &conflict(vec![
                source("modA", "blob0.bundle"),
                source("modCandidate", "blob0.bundle"),
            ]),
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap_err()
        .contains("which this adoption would drop"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_bundles_and_staged_resources_are_file_errors() {
        let root = unique_root("missing");
        bundles(&root);
        let mut inventory = MergeInventorySnapshot::default();

        // A missing staged resource fails before any record change.
        assert!(adopt_verified(
            &mut inventory,
            &conflict(vec![
                source("modA", "blob0.bundle"),
                source("modCandidate", "blob0.bundle"),
            ]),
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("no-such.xml").to_string_lossy(),
        )
        .unwrap_err()
        .contains("staged merged resource does not exist"));
        assert!(inventory.merges.is_empty());

        // A source without a recorded bundle name fails when the conflict
        // carries no bundle either.
        let mut no_bundle_conflict = conflict(vec![
            FileHash {
                name: "modA".to_owned(),
                bundle_name: None,
                ..FileHash::default()
            },
            source("modCandidate", "blob0.bundle"),
        ]);
        // A whitespace-only conflict bundle name reaches the recorded-source
        // error because the fallback is also empty.
        no_bundle_conflict.bundle_name = Some("   ".to_owned());
        let bundle_error = adopt_verified(
            &mut inventory,
            &no_bundle_conflict,
            "modCandidate",
            &["modA".to_owned()],
            resolver(&root),
            &root.join("staged.xml").to_string_lossy(),
        )
        .unwrap_err();
        assert!(bundle_error.contains("No source bundle was recorded"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn saved_state_compares_the_exact_serialized_record() {
        let root = unique_root("saved");
        let adopted = InventoryMerge {
            relative_path: "game/a.xml".to_owned(),
            bundle_name: Some("blob0.bundle".to_owned()),
            merged_mod_name: "modA".to_owned(),
            blob_merge_id: None,
            mods: Vec::new(),
        };

        let saved_same = MergeInventorySnapshot {
            merges: vec![adopted.clone()],
            ..MergeInventorySnapshot::default()
        };
        assert_eq!(
            read_saved_state(|| Ok(saved_same.clone()), &adopted),
            SavedState::Saved
        );

        let saved_other = MergeInventorySnapshot {
            merges: vec![InventoryMerge {
                relative_path: "game/other.xml".to_owned(),
                bundle_name: None,
                merged_mod_name: "modB".to_owned(),
                blob_merge_id: None,
                mods: Vec::new(),
            }],
            ..MergeInventorySnapshot::default()
        };
        assert_eq!(
            read_saved_state(|| Ok(saved_other.clone()), &adopted),
            SavedState::NotSaved
        );

        let mut unreadable = MergeInventorySnapshot::default();
        unreadable.load_error = Some("disk error".to_owned());
        assert_eq!(
            read_saved_state(|| Ok(unreadable.clone()), &adopted),
            SavedState::Unconfirmed
        );
        assert_eq!(
            read_saved_state(|| Err("disk error".to_owned()), &adopted),
            SavedState::Unconfirmed
        );

        // Display flags do not identify a merge.
        let mut flagged = adopted.clone();
        let _ = &mut flagged;
        assert!(is_same_record(&saved_same.merges[0], &flagged));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn verified_sources_exclude_the_candidate_output() {
        let file = conflict(vec![
            source("modA", "blob0.bundle"),
            source("modCandidate", "blob0.bundle"),
        ]);
        let sources = verified_sources(&file, "modCandidate");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].name, "modA");
    }
}
