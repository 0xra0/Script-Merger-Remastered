//! Blob-merge source-location and lifecycle-change detection.
//!
//! This ports the non-mutating logic from:
//! - `Merging/MergeSourceLocations.cs`
//! - `BlobMerging/BlobMergeLifecycle.cs`
//!
//! The caller must recover interrupted transactions before invoking
//! `find_changes`, and must pass the manifest that was read from the committed
//! blob-merge state. This module never deletes, restores, or rewrites files.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::merge_build::{hash_file, safe_path, BlobMergeManifest, MergeBuildError};

/// A source folder whose name/location differs from the one recorded in the
/// applied manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbiguousMergeSource {
    pub mod_name: String,
}

impl fmt::Display for AmbiguousMergeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "More than one folder matches the moved merge source: {}",
            self.mod_name
        )
    }
}

impl std::error::Error for AmbiguousMergeSource {}

/// Case-insensitive mapping from the manifest's original mod folder names to
/// the currently located folder names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeSourceLocations {
    folders: HashMap<String, String>,
}

impl MergeSourceLocations {
    /// Locate moved source folders by matching every recorded script input
    /// hash. A suffix-only folder match is accepted only when it is unique.
    pub fn find(manifest: &BlobMergeManifest) -> Result<Self, BlobMergeLifecycleError> {
        let mods_root = Path::new(&manifest.mods_root);
        let mut folders: Option<Vec<(String, PathBuf)>> = None;
        let mut result = HashMap::new();

        for mod_name in &manifest.mods {
            let original_root = safe_path(mods_root, mod_name)?;
            if original_root.is_dir() {
                continue;
            }

            if folders.is_none() {
                folders = Some(read_mod_folders(mods_root)?);
            }
            let candidates = folders.as_ref().expect("folder list initialized");

            let prefixed: Vec<&(String, PathBuf)> = candidates
                .iter()
                .filter(|(name, _)| {
                    !name.starts_with_ignore_ascii_case("mod")
                        && name.ends_with_ignore_ascii_case(mod_name)
                })
                .collect();

            let script_inputs: Vec<_> = manifest
                .inputs
                .iter()
                .filter_map(|input| {
                    relative_path_case_insensitive(&original_root, Path::new(&input.path))
                        .filter(|relative| is_script_path(relative))
                        .map(|relative| (input, relative))
                })
                .collect();

            let mut matching: Vec<&(String, PathBuf)> = Vec::new();
            if !script_inputs.is_empty() {
                for candidate in candidates {
                    let (_, candidate_root) = candidate;
                    let mut all_match = true;
                    for (input, relative) in &script_inputs {
                        let candidate_path = safe_path(candidate_root, relative)?;
                        let read_path = if input.suppressed_path.is_some() {
                            let disabled = append_suffix(&candidate_path, ".smr-disabled");
                            if file_exists_for_csharp(&disabled) {
                                disabled
                            } else {
                                candidate_path
                            }
                        } else {
                            candidate_path
                        };

                        if !file_exists_for_csharp(&read_path)
                            || hash_file(&read_path)? != input.sha256
                        {
                            all_match = false;
                            break;
                        }
                    }

                    if all_match {
                        matching.push(candidate);
                    }
                }
            }

            if matching.len() > 1 || (prefixed.len() > 1 && matching.is_empty()) {
                return Err(BlobMergeLifecycleError::AmbiguousSource(
                    AmbiguousMergeSource {
                        mod_name: mod_name.clone(),
                    },
                ));
            }

            let current = matching
                .first()
                .copied()
                .or_else(|| prefixed.first().copied());
            if let Some((name, _)) = current {
                result.insert(case_key(mod_name), name.clone());
            }
        }

        Ok(Self { folders: result })
    }

    /// Translate an absolute path through the moved-folder mapping. Paths
    /// outside `mods_root` are returned unchanged, matching `Path.GetRelativePath`
    /// followed by the C# dictionary lookup.
    pub fn path_for(
        &self,
        mods_root: impl AsRef<Path>,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, BlobMergeLifecycleError> {
        let mods_root = mods_root.as_ref();
        let path = path.as_ref();
        let Some(relative) = relative_path_case_insensitive(mods_root, path) else {
            return Ok(path.to_path_buf());
        };
        let mut components = relative.components();
        let Some(Component::Normal(first)) = components.next() else {
            return Ok(path.to_path_buf());
        };
        let original_name = first.to_string_lossy();
        let Some(current_name) = self.folders.get(&case_key(&original_name)) else {
            return Ok(path.to_path_buf());
        };

        let mut remapped = PathBuf::from(current_name);
        for component in components {
            match component {
                Component::Normal(part) => remapped.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(BlobMergeLifecycleError::InvalidMovedFolders(
                        "Moved source path contains an unsafe component.".into(),
                    ));
                }
            }
        }
        Ok(safe_path(mods_root, remapped)?)
    }

    /// Validate a journal-provided mapping before it can redirect recovery.
    pub fn validate(
        manifest: &BlobMergeManifest,
        folders: &HashMap<String, String>,
    ) -> Result<(), BlobMergeLifecycleError> {
        for (original, current) in folders {
            if !manifest
                .mods
                .iter()
                .any(|name| name.eq_ignore_ascii_case(original))
                || current.is_empty()
                || current.contains('/')
                || current.contains('\\')
                || Path::new(current)
                    .file_name()
                    .and_then(|name| name.to_str())
                    != Some(current.as_str())
                || current == "."
                || current == ".."
            {
                return Err(BlobMergeLifecycleError::InvalidMovedFolders(
                    "Invalid moved source folders.".into(),
                ));
            }
            let _ = safe_path(&manifest.mods_root, current)?;
        }
        Ok(())
    }

    pub fn as_map(&self) -> &HashMap<String, String> {
        &self.folders
    }
}

fn read_mod_folders(root: &Path) -> Result<Vec<(String, PathBuf)>, BlobMergeLifecycleError> {
    let mut result = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        // Directory.GetDirectories does not follow a reparse-point directory.
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        result.push((name, entry.path()));
    }
    result.sort_by(|left, right| {
        left.0
            .to_ascii_lowercase()
            .cmp(&right.0.to_ascii_lowercase())
    });
    Ok(result)
}

fn is_script_path(path: &Path) -> bool {
    let value = path.to_string_lossy();
    value.ends_with_ignore_ascii_case(".ws") || value.ends_with_ignore_ascii_case(".rsblob")
}

fn file_exists_for_csharp(path: &Path) -> bool {
    // Match .NET File.Exists: directories, inaccessible paths and malformed
    // paths are not files. Hashing can still report an I/O error afterwards.
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn relative_path_case_insensitive(base: &Path, path: &Path) -> Option<PathBuf> {
    let base_components: Vec<_> = base.components().collect();
    let path_components: Vec<_> = path.components().collect();
    if base_components.len() > path_components.len() {
        return None;
    }

    for (left, right) in base_components.iter().zip(path_components.iter()) {
        if !component_eq_ignore_ascii_case(left, right) {
            return None;
        }
    }

    let mut relative = PathBuf::new();
    for component in path_components.into_iter().skip(base_components.len()) {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(relative)
}

fn component_eq_ignore_ascii_case(left: &Component<'_>, right: &Component<'_>) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
}

fn case_key(value: &str) -> String {
    value.to_ascii_lowercase()
}

trait IgnoreAsciiCase {
    fn starts_with_ignore_ascii_case(&self, prefix: &str) -> bool;
    fn ends_with_ignore_ascii_case(&self, suffix: &str) -> bool;
}

impl IgnoreAsciiCase for str {
    fn starts_with_ignore_ascii_case(&self, prefix: &str) -> bool {
        self.get(..prefix.len())
            .is_some_and(|value| value.eq_ignore_ascii_case(prefix))
    }

    fn ends_with_ignore_ascii_case(&self, suffix: &str) -> bool {
        self.get(self.len().saturating_sub(suffix.len())..)
            .is_some_and(|value| value.eq_ignore_ascii_case(suffix))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobMergeChangeKind {
    MissingSource,
    DisabledSource,
    RenamedSource,
    ChangedSource,
    MissingOutput,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeChange {
    pub kind: BlobMergeChangeKind,
    pub mod_name: String,
    pub path: String,
    pub removed_mods: HashSet<String>,
    pub current_name: Option<String>,
    pub output: Option<String>,
}

impl BlobMergeChange {
    fn new(
        kind: BlobMergeChangeKind,
        mod_name: impl Into<String>,
        path: impl Into<String>,
        removed_mods: &HashSet<String>,
    ) -> Self {
        Self {
            kind,
            mod_name: mod_name.into(),
            path: path.into(),
            removed_mods: removed_mods.clone(),
            current_name: None,
            output: None,
        }
    }
}

/// Case-insensitive scope of outputs and source mods affected by a lifecycle
/// change. Stored keys are normalized to lowercase for deterministic equality.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlobRemovalScope {
    pub mods: HashSet<String>,
    pub outputs: HashSet<String>,
    pub removed_mods: HashSet<String>,
}

impl BlobRemovalScope {
    pub fn of(changes: &[BlobMergeChange]) -> Self {
        let mut scope = Self::default();
        for change in changes {
            if let Some(output) = &change.output {
                scope.outputs.insert(case_key(output));
            } else {
                scope.mods.insert(case_key(&change.mod_name));
            }
            scope
                .removed_mods
                .extend(change.removed_mods.iter().map(|name| case_key(name)));
        }
        scope
    }

    pub fn is_same_as(&self, other: &Self) -> bool {
        self.mods == other.mods
            && self.outputs == other.outputs
            && self.removed_mods == other.removed_mods
    }
}

/// The load-order fields used by lifecycle invalidation. `None` means that
/// enablement is unspecified, not disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeModLoadSetting {
    pub mod_name: String,
    pub is_enabled: Option<bool>,
    pub state_known: bool,
}

impl BlobMergeModLoadSetting {
    pub fn new(mod_name: impl Into<String>, is_enabled: Option<bool>) -> Self {
        Self {
            mod_name: mod_name.into(),
            is_enabled,
            state_known: true,
        }
    }
}

/// Transaction state required by lifecycle detection. The caller is
/// responsible for recovering `.pending` / `.update` journals before it
/// constructs the applied manifest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlobMergeLifecycleState {
    pub has_state: bool,
    pub has_interrupted_update: bool,
}

#[derive(Debug)]
pub enum BlobMergeLifecycleError {
    Io(io::Error),
    MergeBuild(MergeBuildError),
    AmbiguousSource(AmbiguousMergeSource),
    InvalidMovedFolders(String),
}

impl fmt::Display for BlobMergeLifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::MergeBuild(error) => write!(f, "{error}"),
            Self::AmbiguousSource(error) => write!(f, "{error}"),
            Self::InvalidMovedFolders(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for BlobMergeLifecycleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::MergeBuild(error) => Some(error),
            Self::AmbiguousSource(error) => Some(error),
            Self::InvalidMovedFolders(_) => None,
        }
    }
}

impl From<io::Error> for BlobMergeLifecycleError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<MergeBuildError> for BlobMergeLifecycleError {
    fn from(value: MergeBuildError) -> Self {
        Self::MergeBuild(value)
    }
}

pub struct BlobMergeLifecycle;

impl BlobMergeLifecycle {
    /// Return the first lifecycle change, matching the C# convenience method.
    pub fn find_change(
        manifest: &BlobMergeManifest,
        state: BlobMergeLifecycleState,
        settings: &[BlobMergeModLoadSetting],
    ) -> Result<Option<BlobMergeChange>, BlobMergeLifecycleError> {
        Ok(Self::find_changes(manifest, state, settings)?
            .into_iter()
            .next())
    }

    /// Find all source/output changes for an already-applied manifest.
    ///
    /// This is intentionally non-mutating. If no blob state exists, or an
    /// update journal is pending, the result is empty just like C#.
    pub fn find_changes(
        manifest: &BlobMergeManifest,
        state: BlobMergeLifecycleState,
        settings: &[BlobMergeModLoadSetting],
    ) -> Result<Vec<BlobMergeChange>, BlobMergeLifecycleError> {
        if !state.has_state || state.has_interrupted_update {
            return Ok(Vec::new());
        }

        let locations = MergeSourceLocations::find(manifest)?;
        let mods_directory = Path::new(&manifest.mods_root);

        let locate = |path: &Path| locations.path_for(mods_directory, path);

        let mut removed = HashSet::new();
        for mod_name in &manifest.mods {
            let original_root = safe_path(mods_directory, mod_name)?;
            let located_root = locate(&original_root)?;
            let root_is_missing = confirmed_absence(&located_root);

            let mut suppressed_pair_is_missing = false;
            for input in &manifest.inputs {
                let Some(suppressed_path) = input.suppressed_path.as_deref() else {
                    continue;
                };
                if !relative_path_case_insensitive(&original_root, Path::new(&input.path))
                    .is_some_and(|relative| !relative.as_os_str().is_empty())
                {
                    continue;
                }
                let suppressed = locate(Path::new(suppressed_path))?;
                let original_input = locate(Path::new(&input.path))?;
                if confirmed_absence(&suppressed) && confirmed_absence(&original_input) {
                    suppressed_pair_is_missing = true;
                    break;
                }
            }

            if root_is_missing || suppressed_pair_is_missing {
                removed.insert(case_key(mod_name));
            }
        }

        let mut changes = Vec::new();
        for mod_name in &manifest.mods {
            let original = safe_path(mods_directory, mod_name)?;
            let root = locate(&original)?;
            let name = root
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();

            if confirmed_absence(&root) {
                changes.push(BlobMergeChange::new(
                    BlobMergeChangeKind::MissingSource,
                    mod_name,
                    root.to_string_lossy(),
                    &removed,
                ));
                continue;
            }

            let explicitly_disabled = settings
                .iter()
                .find(|setting| setting.mod_name.eq_ignore_ascii_case(&name))
                .is_some_and(|setting| setting.is_enabled == Some(false));

            if !name.starts_with_ignore_ascii_case("mod") || explicitly_disabled {
                let mut change = BlobMergeChange::new(
                    BlobMergeChangeKind::DisabledSource,
                    mod_name,
                    root.to_string_lossy(),
                    &removed,
                );
                change.current_name = Some(name);
                changes.push(change);
                continue;
            }

            if !path_eq_ignore_ascii_case(&original, &root) {
                let mut change = BlobMergeChange::new(
                    BlobMergeChangeKind::RenamedSource,
                    mod_name,
                    root.to_string_lossy(),
                    &removed,
                );
                change.current_name = Some(name);
                changes.push(change);
                continue;
            }

            for input in manifest.inputs.iter().filter(|input| {
                input.suppressed_path.is_some()
                    && relative_path_case_insensitive(&original, Path::new(&input.path))
                        .is_some_and(|relative| !relative.as_os_str().is_empty())
            }) {
                let original_input = locate(Path::new(&input.path))?;
                if file_exists_for_csharp(&original_input) {
                    changes.push(BlobMergeChange::new(
                        BlobMergeChangeKind::ChangedSource,
                        mod_name,
                        original_input.to_string_lossy(),
                        &removed,
                    ));
                    break;
                }

                let suppressed_path = locate(Path::new(
                    input.suppressed_path.as_deref().unwrap_or_default(),
                ))?;
                if confirmed_absence(&suppressed_path) {
                    changes.push(BlobMergeChange::new(
                        BlobMergeChangeKind::MissingSource,
                        mod_name,
                        suppressed_path.to_string_lossy(),
                        &removed,
                    ));
                    break;
                }

                if hash_file(&suppressed_path)? != input.sha256 {
                    changes.push(BlobMergeChange::new(
                        BlobMergeChangeKind::ChangedSource,
                        mod_name,
                        suppressed_path.to_string_lossy(),
                        &removed,
                    ));
                    break;
                }
            }
        }

        for output in &manifest.outputs {
            let path = safe_path(mods_directory, &output.path)?;
            if confirmed_absence(&path) && !is_renamed_output(mods_directory, &output.path)? {
                let mut change = BlobMergeChange::new(
                    BlobMergeChangeKind::MissingOutput,
                    "",
                    path.to_string_lossy(),
                    &removed,
                );
                change.output = Some(output.path.clone());
                changes.push(change);
            }
        }

        Ok(changes)
    }

    pub fn describe(change: &BlobMergeChange) -> String {
        match change.kind {
            BlobMergeChangeKind::RenamedSource => format!(
                "Outdated: source folder renamed from {} to {}. Recreate this merge to reflect the current installation.",
                change.mod_name,
                change.current_name.as_deref().unwrap_or_default()
            ),
            BlobMergeChangeKind::DisabledSource => format!(
                "Outdated: {} is disabled.",
                change.current_name.as_deref().unwrap_or(change.mod_name.as_str())
            ),
            BlobMergeChangeKind::MissingSource => {
                format!("Outdated: a source file or folder is missing: {}", change.path)
            }
            BlobMergeChangeKind::MissingOutput => {
                format!("Outdated: a merged output is missing: {}", change.path)
            }
            BlobMergeChangeKind::ChangedSource => {
                format!("Outdated: a source file has changed: {}", change.path)
            }
        }
    }

    pub fn recovery_message(error: &BlobMergeLifecycleError) -> String {
        match error {
            BlobMergeLifecycleError::AmbiguousSource(ambiguous) => format!(
                "More than one folder matches {}. The saved originals were kept. Remove the ambiguity before deleting this merge.",
                ambiguous.mod_name
            ),
            _ => error.to_string(),
        }
    }
}

fn is_renamed_output(
    mods_directory: &Path,
    output_path: &str,
) -> Result<bool, BlobMergeLifecycleError> {
    let normalized = output_path.replace('\\', "/");
    let mut parts = normalized.splitn(2, '/');
    let Some(folder) = parts.next() else {
        return Ok(false);
    };
    let Some(relative_output) = parts.next() else {
        return Ok(false);
    };
    if folder.is_empty() || relative_output.is_empty() {
        return Ok(false);
    }

    if confirmed_absence(mods_directory) {
        return Ok(false);
    }
    let original_folder = safe_path(mods_directory, folder)?;
    if !confirmed_absence(&original_folder) {
        return Ok(false);
    }

    for (name, candidate) in read_mod_folders(mods_directory)? {
        if name.len() <= folder.len()
            || name.starts_with_ignore_ascii_case("mod")
            || !name.ends_with_ignore_ascii_case(folder)
        {
            continue;
        }

        let candidate_output = safe_path(&candidate, relative_output)?;
        if !confirmed_absence(&candidate_output) && !candidate_output.is_dir() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn confirmed_absence(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(error) => {
            error.kind() == io::ErrorKind::NotFound || error.kind() == io::ErrorKind::NotADirectory
        }
        Ok(_) => false,
    }
}

fn path_eq_ignore_ascii_case(left: &Path, right: &Path) -> bool {
    let left = left.to_string_lossy().replace('\\', "/");
    let right = right.to_string_lossy().replace('\\', "/");
    left.eq_ignore_ascii_case(&right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_build::{MergeInputFile, MergeOutputFile, VanillaBaseline};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "smr-blob-lifecycle-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(root: &Path, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn manifest(mods_root: &Path) -> BlobMergeManifest {
        BlobMergeManifest {
            id: "merge-id".into(),
            mods_root: mods_root.to_string_lossy().into_owned(),
            loose_mod: "mod0000_MergedFiles".into(),
            compiled_mod: "modzzSMR_MergedCompiled".into(),
            compiled_priority: Some(10),
            inputs: Vec::new(),
            outputs: Vec::new(),
            mods: vec!["modSource".into()],
            settings_sha256: None,
            schema: 4,
            shared_loose_folder: false,
            vanilla_baseline: None::<VanillaBaseline>,
        }
    }

    fn state() -> BlobMergeLifecycleState {
        BlobMergeLifecycleState {
            has_state: true,
            has_interrupted_update: false,
        }
    }

    #[test]
    fn removal_scope_groups_mods_outputs_and_removed_mods_case_insensitively() {
        let first = BlobMergeChange {
            kind: BlobMergeChangeKind::ChangedSource,
            mod_name: "modA".into(),
            path: "a.ws".into(),
            removed_mods: ["Removed".to_owned()].into_iter().collect(),
            current_name: None,
            output: None,
        };
        let second = BlobMergeChange {
            kind: BlobMergeChangeKind::MissingOutput,
            mod_name: String::new(),
            path: "Mods/modOut/file.ws".into(),
            removed_mods: ["REMOVED".to_owned()].into_iter().collect(),
            current_name: None,
            output: Some("MODOUT/file.ws".into()),
        };
        let scope = BlobRemovalScope::of(&[first, second]);
        assert!(scope.mods.contains("moda"));
        assert!(scope.outputs.contains("modout/file.ws"));
        assert_eq!(scope.removed_mods.len(), 1);
        assert!(scope.is_same_as(&BlobRemovalScope::of(&[
            BlobMergeChange {
                kind: BlobMergeChangeKind::ChangedSource,
                mod_name: "MODA".into(),
                path: "different".into(),
                removed_mods: ["removed".to_owned()].into_iter().collect(),
                current_name: None,
                output: None,
            },
            BlobMergeChange {
                kind: BlobMergeChangeKind::MissingOutput,
                mod_name: String::new(),
                path: "different".into(),
                removed_mods: HashSet::new(),
                current_name: None,
                output: Some("modout/file.ws".into()),
            },
        ])));
    }

    #[test]
    fn lifecycle_skips_when_state_is_missing_or_update_is_interrupted() {
        let root = temp_dir("state");
        let manifest = manifest(&root.join("Mods"));
        assert!(BlobMergeLifecycle::find_changes(
            &manifest,
            BlobMergeLifecycleState::default(),
            &[]
        )
        .unwrap()
        .is_empty());
        assert!(BlobMergeLifecycle::find_changes(
            &manifest,
            BlobMergeLifecycleState {
                has_state: true,
                has_interrupted_update: true,
            },
            &[]
        )
        .unwrap()
        .is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_source_is_reported_and_added_to_removed_mods() {
        let root = temp_dir("missing-source");
        let mods = root.join("Mods");
        fs::create_dir_all(&mods).unwrap();
        let manifest = manifest(&mods);
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, BlobMergeChangeKind::MissingSource);
        assert!(changes[0].removed_mods.contains("modsource"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disabled_source_is_reported_before_rename_or_hash_checks() {
        let root = temp_dir("disabled");
        let mods = root.join("Mods");
        write(&mods, "modSource/content/scripts/input.ws", b"source");
        let manifest = manifest(&mods);
        let settings = [BlobMergeModLoadSetting::new("MODSOURCE", Some(false))];
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &settings).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, BlobMergeChangeKind::DisabledSource);
        assert_eq!(changes[0].current_name.as_deref(), Some("modSource"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn moved_source_is_located_by_all_recorded_script_hashes() {
        let root = temp_dir("moved");
        let mods = root.join("Mods");
        let moved = write(
            &mods,
            "backup-modSource/content/scripts/input.ws",
            b"source",
        );
        let original = mods.join("modSource/content/scripts/input.ws");
        let mut manifest = manifest(&mods);
        manifest.inputs.push(MergeInputFile::new(
            original.to_string_lossy().into_owned(),
            hash_file(&moved).unwrap(),
        ));

        let locations = MergeSourceLocations::find(&manifest).unwrap();
        assert_eq!(
            locations.as_map().get("modsource").map(String::as_str),
            Some("backup-modSource")
        );
        let remapped = locations.path_for(&mods, &original).unwrap();
        assert_eq!(remapped, moved);
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        // The C# lifecycle classifies non-"mod" prefixed moved folders as disabled.
        assert_eq!(changes[0].kind, BlobMergeChangeKind::DisabledSource);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn moved_source_ambiguity_is_reported_instead_of_guessing() {
        let root = temp_dir("ambiguous");
        let mods = root.join("Mods");
        let first = write(&mods, "backup-modSource/content/scripts/input.ws", b"same");
        let second = write(&mods, "old-modSource/content/scripts/input.ws", b"same");
        let mut manifest = manifest(&mods);
        manifest.inputs.push(MergeInputFile::new(
            mods.join("modSource/content/scripts/input.ws")
                .to_string_lossy()
                .into_owned(),
            hash_file(&first).unwrap(),
        ));
        assert_eq!(hash_file(&first).unwrap(), hash_file(&second).unwrap());
        let error = MergeSourceLocations::find(&manifest).unwrap_err();
        assert!(matches!(error, BlobMergeLifecycleError::AmbiguousSource(_)));
        assert!(BlobMergeLifecycle::recovery_message(&error).contains("saved originals were kept"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changed_suppressed_input_is_reported() {
        let root = temp_dir("changed");
        let mods = root.join("Mods");
        let suppressed = write(
            &mods,
            "modSource/content/scripts/input.ws.smr-disabled",
            b"original",
        );
        let original = mods.join("modSource/content/scripts/input.ws");
        let mut manifest = manifest(&mods);
        manifest.inputs.push(
            MergeInputFile::new(
                original.to_string_lossy().into_owned(),
                hash_file(&suppressed).unwrap(),
            )
            .with_suppressed_path(suppressed.to_string_lossy().into_owned()),
        );
        fs::write(&suppressed, b"changed").unwrap();
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        assert_eq!(changes[0].kind, BlobMergeChangeKind::ChangedSource);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restored_original_input_is_reported_as_changed() {
        let root = temp_dir("restored");
        let mods = root.join("Mods");
        write(
            &mods,
            "modSource/content/scripts/input.ws.smr-disabled",
            b"original",
        );
        write(&mods, "modSource/content/scripts/input.ws", b"restored");
        let original = mods.join("modSource/content/scripts/input.ws");
        let suppressed = mods.join("modSource/content/scripts/input.ws.smr-disabled");
        let mut manifest = manifest(&mods);
        manifest.inputs.push(
            MergeInputFile::new(
                original.to_string_lossy().into_owned(),
                hash_file(&suppressed).unwrap(),
            )
            .with_suppressed_path(suppressed.to_string_lossy().into_owned()),
        );
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        assert_eq!(changes[0].kind, BlobMergeChangeKind::ChangedSource);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_suppressed_input_is_reported_as_missing_source() {
        let root = temp_dir("missing-suppressed");
        let mods = root.join("Mods");
        fs::create_dir_all(mods.join("modSource")).unwrap();
        let original = mods.join("modSource/content/scripts/input.ws");
        let suppressed = mods.join("modSource/content/scripts/input.ws.smr-disabled");
        let mut manifest = manifest(&mods);
        manifest.inputs.push(
            MergeInputFile::new(original.to_string_lossy().into_owned(), "ABC")
                .with_suppressed_path(suppressed.to_string_lossy().into_owned()),
        );
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        assert_eq!(changes[0].kind, BlobMergeChangeKind::MissingSource);
        assert!(changes[0].removed_mods.contains("modsource"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_output_is_reported_unless_a_renamed_output_folder_contains_it() {
        let root = temp_dir("output");
        let mods = root.join("Mods");
        fs::create_dir_all(mods.join("modSource")).unwrap();
        let mut manifest = manifest(&mods);
        manifest.outputs.push(MergeOutputFile {
            path: "modMerged/content/scripts/out.ws".into(),
            sha256: "HASH".into(),
            mods: None,
        });
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        assert!(changes.iter().any(|change| {
            change.kind == BlobMergeChangeKind::MissingOutput
                && change.output.as_deref() == Some("modMerged/content/scripts/out.ws")
        }));

        write(
            &mods,
            "disabled-modMerged/content/scripts/out.ws",
            b"output",
        );
        let changes = BlobMergeLifecycle::find_changes(&manifest, state(), &[]).unwrap();
        assert!(!changes
            .iter()
            .any(|change| { change.kind == BlobMergeChangeKind::MissingOutput }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_manifest_mod_path_is_rejected() {
        let root = temp_dir("unsafe");
        let mods = root.join("Mods");
        fs::create_dir_all(&mods).unwrap();
        let mut manifest = manifest(&mods);
        manifest.mods = vec!["../outside".into()];
        assert!(BlobMergeLifecycle::find_changes(&manifest, state(), &[]).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn descriptions_preserve_change_specific_context() {
        let change = BlobMergeChange {
            kind: BlobMergeChangeKind::RenamedSource,
            mod_name: "modOld".into(),
            path: "Mods/modNew".into(),
            removed_mods: HashSet::new(),
            current_name: Some("modNew".into()),
            output: None,
        };
        assert!(BlobMergeLifecycle::describe(&change).contains("modOld"));
        assert!(BlobMergeLifecycle::describe(&change).contains("modNew"));
    }
}
