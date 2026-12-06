//! Blob merge source discovery.
//!
//! This is the Rust counterpart of the discovery parts of
//! `BlobMerging/BlobMergeWorkspace.cs`. The merge transaction engine
//! (`Load`, snapshot verification and removal) remains a later porting task.

use std::path::Path;

use crate::blob_dependency_analysis::BlobModLoadSetting;
use crate::blob_merge_store::BlobMergeStore;
use crate::mod_io_discovery::ModIoInstalledMod;
use crate::script_source_selection::is_content_precompiled_blob;

/// One blob-merge source: a conventional mod folder or a Mod.io package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeSource {
    pub name: String,
    pub directory: String,
    pub is_mod_io: bool,
    /// Every `content/precompiled.rsblob` file below the source's content
    /// folder, in enumeration order.
    pub blobs: Vec<String>,
    /// `IsExistingLooseMerge`: this source owns the existing loose merge.
    pub is_existing_loose_merge: bool,
    /// `StateKnown`: Mod.io sources need both a known enabled state and a
    /// priority before they can participate.
    pub state_known: bool,
}

/// Errors from workspace discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMergeWorkspaceError {
    Io(String),
}

impl std::fmt::Display for BlobMergeWorkspaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for BlobMergeWorkspaceError {}

/// Failure classification shared with recovery paths: filesystem and JSON
/// inspection failures degrade instead of stopping the workflow.
pub fn is_inspection_failure(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound
            | std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::InvalidData
            | std::io::ErrorKind::UnexpectedEof
    )
}

/// `BlobMergeWorkspace.Discover`.
pub fn discover(
    mods_directory: &str,
    settings: &[BlobModLoadSetting],
    mod_io: &[ModIoInstalledMod],
    existing_loose_merge: Option<&str>,
) -> Result<Vec<BlobMergeSource>, BlobMergeWorkspaceError> {
    let mut result = Vec::new();

    if let Ok(entries) = std::fs::read_dir(mods_directory) {
        let mut directories: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                path.file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().starts_with("mod"))
            })
            .collect();
        // Filesystem enumeration order is unspecified; sort for determinism.
        directories.sort();

        for directory in directories {
            let name = directory
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();

            if settings.iter().any(|setting| {
                setting.mod_name.eq_ignore_ascii_case(&name) && setting.is_enabled == Some(false)
            }) {
                continue;
            }

            let content = directory.join("content");
            if !content.is_dir() {
                continue;
            }

            let blobs = collect_content_precompiled_blobs(&content)?;
            result.push(BlobMergeSource {
                is_existing_loose_merge: existing_loose_merge
                    .is_some_and(|existing| existing.eq_ignore_ascii_case(&name)),
                name,
                directory: directory.to_string_lossy().into_owned(),
                is_mod_io: false,
                blobs,
                state_known: false,
            });
        }
    }

    for source in mod_io
        .iter()
        .filter(|source| source.is_enabled != Some(false))
    {
        let content = Path::new(&source.source_directory).join("content");
        let blobs = if content.is_dir() {
            collect_content_precompiled_blobs(&content)?
        } else {
            Vec::new()
        };

        result.push(BlobMergeSource {
            state_known: source.is_enabled == Some(true) && source.priority.is_some(),
            name: source.display_name(),
            directory: source.source_directory.clone(),
            is_mod_io: true,
            blobs,
            is_existing_loose_merge: false,
        });
    }

    Ok(result)
}

fn collect_content_precompiled_blobs(
    content: &Path,
) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    Ok(walk_files(content)?
        .into_iter()
        .filter(|path| is_content_precompiled_blob(path).unwrap_or(false))
        .collect())
}

fn walk_files(root: &Path) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;

        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                files.push(path.to_string_lossy().into_owned());
            }
        }
    }

    Ok(files)
}

/// The `Diagnostics` journal prefix. The applied-transaction inspection is a
/// later task together with the transaction engine.
pub fn diagnostics(mods_directory: &str) -> Vec<String> {
    if mods_directory.trim().is_empty() || !Path::new(mods_directory).is_dir() {
        return Vec::new();
    }

    let store = BlobMergeStore::for_application();

    if store.has_update_journal() {
        return vec![
            "An update was interrupted. Close The Witcher 3 and refresh to recover the merge."
                .to_owned(),
        ];
    }

    if store.has_pending_journal() {
        return vec![
            "A script merge was interrupted. Close The Witcher 3 and refresh to recover it."
                .to_owned(),
        ];
    }

    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-workspace-{tag}-{}-{id}", std::process::id()))
    }

    #[test]
    fn discover_collects_mod_and_mod_io_blob_sources() {
        let base = unique_root("collect");
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("Mods");
        std::fs::create_dir_all(mods.join("modA/content/content/scripts")).unwrap();
        std::fs::create_dir_all(mods.join("modB")).unwrap();
        std::fs::create_dir_all(mods.join("modDisabled/content")).unwrap();
        std::fs::write(mods.join("modA/content/content/precompiled.rsblob"), b"x").unwrap();
        // Not directly inside a content folder, so it is not a mergeable blob.
        std::fs::write(mods.join("modA/content/content/other.rsblob"), b"x").unwrap();

        let package = base.join("package");
        std::fs::create_dir_all(package.join("content")).unwrap();
        std::fs::write(package.join("content/precompiled.rsblob"), b"x").unwrap();

        let mod_io = vec![ModIoInstalledMod {
            mod_id: 5,
            folder_name: "pkg".to_owned(),
            source_directory: package.to_string_lossy().into_owned(),
            is_enabled: Some(true),
            priority: Some(1),
            ..ModIoInstalledMod::default()
        }];

        let settings = vec![BlobModLoadSetting {
            mod_name: "modDisabled".to_owned(),
            is_enabled: Some(false),
            ..BlobModLoadSetting::new("modDisabled")
        }];

        let sources = discover(mods.to_str().unwrap(), &settings, &mod_io, Some("modA")).unwrap();

        assert_eq!(sources.len(), 2); // modB has no content folder
        let mod_a = sources
            .iter()
            .find(|source| source.name == "modA")
            .expect("modA discovered");
        assert!(mod_a.is_existing_loose_merge);
        assert_eq!(mod_a.blobs.len(), 1);
        assert!(!mod_a.is_mod_io);
        assert!(!mod_a.state_known);

        let package_source = sources
            .iter()
            .find(|source| source.name == "pkg [Mod.io #5]")
            .expect("mod.io package discovered");
        assert!(package_source.is_mod_io);
        assert!(package_source.state_known);
        assert_eq!(package_source.blobs.len(), 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn diagnostics_report_interrupted_journals() {
        // The application storage is process-global; only the empty path
        // behavior is asserted here to stay independent of the journal state.
        assert!(diagnostics("").is_empty());
        assert!(diagnostics(std::env::temp_dir().to_str().unwrap()).is_empty());
    }
}

/// `VerifySnapshot` (from `BlobMergeWorkspace.cs`): the snapshot, guards and
/// run guards must still match before files change.
pub fn verify_snapshot(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
    ignore_load_order: bool,
    run_guards: &[crate::merge_build::MergeInputFile],
) -> Result<(), BlobMergeWorkspaceError> {
    let mod_io_configuration = std::path::Path::new(&loaded.settings_path)
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("modioModsConfig.json");

    let inputs: Vec<crate::merge_build::MergeInputFile> = if ignore_load_order {
        loaded
            .snapshot
            .iter()
            .filter(|input| {
                !crate::blob_merge_transaction::paths_equal_ignore_case_public(
                    &input.path,
                    &loaded.settings_path,
                ) && !crate::blob_merge_transaction::paths_equal_ignore_case_public(
                    &input.path,
                    mod_io_configuration.to_string_lossy().as_ref(),
                )
            })
            .cloned()
            .collect()
    } else {
        loaded.snapshot.clone()
    };

    crate::merge_build::verify_inputs(&inputs)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    crate::merge_build::verify_inputs(&loaded.guards)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    if !run_guards.is_empty() {
        crate::merge_build::verify_inputs(run_guards)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
    }

    verify_source_set(loaded)
}

/// `VerifySourceSet`: the installed script set and every source's inputs must
/// still match the loaded snapshot.
pub fn verify_source_set(
    loaded: &crate::loaded_blob_merge::LoadedBlobMerge,
) -> Result<(), BlobMergeWorkspaceError> {
    let mut current_folders: Vec<String> = std::fs::read_dir(&loaded.mods_directory)
        .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("mod"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    current_folders.sort_by_key(|name| name.to_ascii_lowercase());

    let same_files = current_folders.len() == loaded.conventional_folders.len()
        && current_folders
            .iter()
            .zip(&loaded.conventional_folders)
            .all(|(current, saved)| current.eq_ignore_ascii_case(saved))
        && {
            let mut current_vanilla: Vec<String> =
                crate::blob_merge_transaction::collect_files_recursive_public(Path::new(
                    &loaded.vanilla_directory,
                ))
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?
                .into_iter()
                .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
                .collect();
            current_vanilla.sort_by_key(|path| path.to_ascii_lowercase());
            current_vanilla.len() == loaded.vanilla_paths.len()
                && current_vanilla
                    .iter()
                    .zip(&loaded.vanilla_paths)
                    .all(|(current, saved)| current.eq_ignore_ascii_case(saved))
        };

    if !same_files {
        return Err(BlobMergeWorkspaceError::Io(
            "The installed script set changed. Refresh conflicts and try again.".to_owned(),
        ));
    }

    for source in &loaded.sources {
        let previous = loaded.previous.as_ref();
        let mut current = tracked_source_paths(
            source,
            previous,
            loaded.source_reads.keys(),
            &loaded.excluded_source_files,
        )?;

        let saved = loaded
            .source_paths
            .get(&source.name)
            .cloned()
            .unwrap_or_default();
        current.sort_by_key(|path| path.to_ascii_lowercase());

        if saved.len() != current.len()
            || saved
                .iter()
                .zip(&current)
                .any(|(saved_path, current_path)| !saved_path.eq_ignore_ascii_case(current_path))
        {
            return Err(BlobMergeWorkspaceError::Io(format!(
                "Script inputs were added or removed in {}. Refresh conflicts and try again.",
                source.name
            )));
        }
    }

    Ok(())
}

/// `TrackedSourcePaths`: include the saved copies of disabled sources; a
/// normal directory scan cannot find them at their original paths.
pub fn tracked_source_paths<'a, I>(
    source: &BlobMergeSource,
    previous: Option<&crate::blob_merge_transaction::AppliedBlobMerge>,
    disabled_paths: I,
    excluded_files: &std::collections::HashSet<String>,
) -> Result<Vec<String>, BlobMergeWorkspaceError>
where
    I: Iterator<Item = &'a String>,
{
    let mut paths = source_paths_for(source, previous)?;
    for path in disabled_paths {
        if is_inside(&source.directory, path) {
            paths.push(path.clone());
        }
    }
    paths.retain(|path| !excluded_files.contains(path));

    paths.sort_by_key(|path| path.to_ascii_lowercase());
    paths.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(paths)
}

/// `SourcePaths`: every script and precompiled blob below the source's
/// content folder, with previously suppressed copies substituted for outputs.
pub fn source_paths_for(
    source: &BlobMergeSource,
    previous: Option<&crate::blob_merge_transaction::AppliedBlobMerge>,
) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    let content = Path::new(&source.directory).join("content");
    let mut paths: Vec<String> = if content.is_dir() {
        collect_content_scripts(&content)?
    } else {
        Vec::new()
    };

    if let Some(previous) = previous {
        paths.retain(|path| {
            !previous.manifest.outputs.iter().any(|output| {
                crate::blob_merge_transaction::paths_equal_ignore_case_public(
                    path,
                    std::path::Path::new(&previous.manifest.mods_root)
                        .join(output.path.replace('\\', "/"))
                        .to_string_lossy()
                        .as_ref(),
                )
            })
        });

        for input in previous
            .manifest
            .inputs
            .iter()
            .filter(|input| input.suppressed_path.is_some())
        {
            let suppressed = input.suppressed_path.as_deref().unwrap_or_default();
            let content_prefix = format!("{}/", content.to_string_lossy().replace('\\', "/"));
            let inside = input
                .path
                .replace('\\', "/")
                .to_ascii_lowercase()
                .starts_with(&content_prefix.to_ascii_lowercase());
            if !inside {
                continue;
            }
            let original_missing = !Path::new(&input.path).is_file();
            let suppressed_exists = Path::new(suppressed).is_file();
            let is_blob = std::path::Path::new(&input.path)
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"));
            let no_content_blob = !content.join("precompiled.rsblob").is_file();

            if original_missing && suppressed_exists && (is_blob || no_content_blob) {
                paths.push(input.path.clone());
            }
        }
    }

    paths.sort_by_key(|path| path.to_ascii_lowercase());
    paths.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(paths)
}

fn collect_content_scripts(content: &Path) -> Result<Vec<String>, BlobMergeWorkspaceError> {
    let mut files = Vec::new();
    let mut stack = vec![content.to_path_buf()];

    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|error| BlobMergeWorkspaceError::Io(error.to_string()))?;
            if metadata.file_type().is_symlink() {
                return Err(BlobMergeWorkspaceError::Io(format!(
                    "Managed paths cannot traverse links: {}",
                    path.to_string_lossy()
                )));
            }
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                let text = path.to_string_lossy().into_owned();
                let is_script = text.to_ascii_lowercase().ends_with(".ws");
                let is_blob = path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"));
                if is_script || is_blob {
                    files.push(text);
                }
            }
        }
    }

    Ok(files)
}

/// `IsInside`: case-insensitive containment with normalized separators.
pub fn is_inside(root: &str, path: &str) -> bool {
    crate::vanilla_baseline::relative_path_ignore_case(Path::new(path), Path::new(root)).is_some()
}
