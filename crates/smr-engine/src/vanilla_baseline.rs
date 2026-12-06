//! Persistent vanilla-source baseline cache ported from
//! `Merging/VanillaBaselineStore.cs`.
//!
//! The cache is an optimization only. A cache hit never authorizes writes to
//! vanilla files: `matches` re-hashes every discovered `.ws` file before it
//! returns `true`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::merge_build::{
    hash_bytes, hash_file, safe_path, MergeBuildError, MergeInputFile, VanillaBaseline,
};

const MAXIMUM_CACHE_BYTES: u64 = 16 * 1024 * 1024;
static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct VanillaBaselineEntry {
    pub(crate) path: String,
    pub(crate) sha256: String,
}

type Entry = VanillaBaselineEntry;

/// C# `VanillaBaselineStore.Within`: full-path containment using a
/// single-character invariant uppercase fold and a directory separator
/// boundary (so `/game/scripts-old` is not
/// considered inside `/game/scripts`). Relative paths are resolved against
/// the current working directory, as `Path.GetFullPath` does.
pub fn within(path: impl AsRef<Path>, root: impl AsRef<Path>) -> bool {
    let Ok(path) = absolute_lexical_path(path.as_ref()) else {
        return false;
    };
    let Ok(root) = absolute_lexical_path(root.as_ref()) else {
        return false;
    };
    path_within_ignore_case(&path, &root)
}

/// Remove vanilla `.ws` input hashes from a manifest input list after
/// verifying that they still describe the baseline. The corresponding list is
/// persisted under the inventory's `Data/Vanilla Baselines` directory. Cache
/// write failures are deliberately non-fatal, matching the C# implementation.
pub fn compact_inputs(
    baseline: &VanillaBaseline,
    inputs: &[MergeInputFile],
    inventory: Option<&Path>,
) -> Result<Vec<MergeInputFile>, MergeBuildError> {
    let entries = entries_from_inputs(&baseline.root, inputs)?;
    if entries.is_empty() {
        return Ok(inputs.to_vec());
    }

    if entries.len() != baseline.count as usize
        || fingerprint_entries(&entries) != baseline.fingerprint
    {
        return Err(MergeBuildError::InvalidData(
            "Vanilla baseline records changed before saving.".into(),
        ));
    }

    save(baseline, &entries, inventory);

    let compacted = inputs
        .iter()
        .filter(|input| !is_compactable_input(input, Path::new(&baseline.root)))
        .cloned()
        .collect();
    Ok(compacted)
}

/// Re-hash all vanilla `.ws` files and compare them with the recorded
/// fingerprint. If the cache file is absent/corrupt, the file list is rebuilt
/// from disk and cached again only when its fingerprint still matches.
pub fn matches(baseline: &VanillaBaseline, inventory: Option<&Path>) -> bool {
    matches_inner(baseline, inventory).unwrap_or(false)
}

/// Read the validated cache entry count. Primarily useful for diagnostics and
/// tests; invalid, missing or oversized cache files return `None`.
pub fn cached_entry_count(baseline: &VanillaBaseline, inventory: Option<&Path>) -> Option<usize> {
    read(baseline, inventory).map(|entries| entries.len())
}

fn matches_inner(
    baseline: &VanillaBaseline,
    inventory: Option<&Path>,
) -> Result<bool, MergeBuildError> {
    let paths = discover_vanilla_scripts(Path::new(&baseline.root))?;
    if paths.len() != baseline.count as usize {
        return Ok(false);
    }

    if let Some(saved) = read(baseline, inventory) {
        for (entry, (relative, physical)) in saved.iter().zip(&paths) {
            if entry.path != *relative || hash_file(physical)? != entry.sha256 {
                return Ok(false);
            }
        }
        return Ok(true);
    }

    let mut rebuilt = Vec::with_capacity(paths.len());
    for (relative, physical) in paths {
        rebuilt.push(Entry {
            path: relative,
            sha256: hash_file(physical)?,
        });
    }

    if fingerprint_entries(&rebuilt) != baseline.fingerprint {
        return Ok(false);
    }

    save(baseline, &rebuilt, inventory);
    Ok(true)
}

fn entries_from_inputs(
    root: &str,
    inputs: &[MergeInputFile],
) -> Result<Vec<Entry>, MergeBuildError> {
    let root = absolute_lexical_path(Path::new(root))?;
    let mut entries = Vec::new();

    for input in inputs {
        if !is_compactable_input(input, root.as_path()) {
            continue;
        }
        let path = absolute_lexical_path(Path::new(&input.path))?;
        let relative = relative_path_ignore_case(&path, &root).ok_or_else(|| {
            MergeBuildError::InvalidData("Unable to relativize vanilla input path.".into())
        })?;
        entries.push(Entry {
            path: relative.replace('\\', "/").to_uppercase(),
            sha256: input.sha256.clone(),
        });
    }

    entries.sort_by(|left, right| left.path.encode_utf16().cmp(right.path.encode_utf16()));
    Ok(entries)
}

fn is_compactable_input(input: &MergeInputFile, root: &Path) -> bool {
    if input.suppressed_path.is_some() || input.read_path.is_some() {
        return false;
    }
    if !input.path.to_ascii_lowercase().ends_with(".ws") {
        return false;
    }
    within(&input.path, root)
}

pub(crate) fn fingerprint_entries(entries: &[VanillaBaselineEntry]) -> String {
    hash_bytes(&system_text_json_entries(entries))
}

/// Match the default `System.Text.Json` encoder used by the C# reference:
/// non-ASCII and HTML-sensitive ASCII characters are emitted as uppercase
/// `\uXXXX` escapes; JSON control escapes retain their short forms.
fn system_text_json_entries(entries: &[VanillaBaselineEntry]) -> Vec<u8> {
    let mut output = String::from("[");
    for (index, entry) in entries.iter().enumerate() {
        if index != 0 {
            output.push(',');
        }
        output.push_str("{\"Path\":");
        append_system_text_json_string(&mut output, &entry.path);
        output.push_str(",\"Sha256\":");
        append_system_text_json_string(&mut output, &entry.sha256);
        output.push('}');
    }
    output.push(']');
    output.into_bytes()
}

fn append_system_text_json_string(output: &mut String, value: &str) {
    use std::fmt::Write as _;

    output.push('"');
    for character in value.chars() {
        match character {
            '\u{0008}' => output.push_str("\\b"),
            '\u{0009}' => output.push_str("\\t"),
            '\u{000A}' => output.push_str("\\n"),
            '\u{000C}' => output.push_str("\\f"),
            '\u{000D}' => output.push_str("\\r"),
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\u0022"),
            '\'' => output.push_str("\\u0027"),
            '&' => output.push_str("\\u0026"),
            '+' => output.push_str("\\u002B"),
            '<' => output.push_str("\\u003C"),
            '>' => output.push_str("\\u003E"),
            '`' => output.push_str("\\u0060"),
            character if (character as u32) < 0x20 || (character as u32) >= 0x7F => {
                let mut units = [0u16; 2];
                for unit in character.encode_utf16(&mut units).iter() {
                    let _ = write!(output, "\\u{unit:04X}");
                }
            }
            character => output.push(character),
        }
    }
    output.push('"');
}

fn cache_path(inventory: &Path, fingerprint: &str) -> Result<PathBuf, MergeBuildError> {
    let inventory = absolute_lexical_path(inventory)?;
    let parent = inventory.parent().ok_or_else(|| {
        MergeBuildError::InvalidData("Inventory path has no parent directory.".into())
    })?;
    safe_path(
        parent,
        Path::new("Data")
            .join("Vanilla Baselines")
            .join(format!("{fingerprint}.json")),
    )
}

fn read(baseline: &VanillaBaseline, inventory: Option<&Path>) -> Option<Vec<Entry>> {
    let inventory = inventory?;
    let path = cache_path(inventory, &baseline.fingerprint).ok()?;
    let metadata = fs::metadata(&path).ok()?;
    if metadata.len() > MAXIMUM_CACHE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let entries: Vec<Entry> = serde_json::from_slice(&bytes).ok()?;
    if entries.len() != baseline.count as usize
        || fingerprint_entries(&entries) != baseline.fingerprint
    {
        return None;
    }
    Some(entries)
}

fn save(baseline: &VanillaBaseline, entries: &[Entry], inventory: Option<&Path>) -> bool {
    let Some(inventory) = inventory else {
        return false;
    };
    if read(baseline, Some(inventory)).is_some() {
        return true;
    }

    let Ok(path) = cache_path(inventory, &baseline.fingerprint) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    if fs::create_dir_all(parent).is_err() {
        return false;
    }

    let sequence = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "baseline.json".into());
    let temporary = path.with_file_name(format!(
        "{file_name}.{}-{timestamp:032X}-{sequence:016X}.tmp",
        std::process::id()
    ));

    let result = (|| -> io::Result<()> {
        let bytes = system_text_json_entries(entries);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);

        match fs::rename(&temporary, &path) {
            Ok(()) => Ok(()),
            Err(error) if path.exists() => {
                // Windows does not replace an existing destination with
                // rename; preserve the C# overwrite behavior as a fallback.
                fs::remove_file(&path)?;
                fs::rename(&temporary, &path).map_err(|_| error)
            }
            Err(error) => Err(error),
        }
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return false;
    }
    true
}

fn discover_vanilla_scripts(root: &Path) -> Result<Vec<(String, PathBuf)>, MergeBuildError> {
    let root = absolute_lexical_path(root)?;
    let mut directories = vec![root.clone()];
    let mut files = Vec::new();

    while let Some(directory) = directories.pop() {
        for item in fs::read_dir(&directory)? {
            let item = item?;
            let path = item.path();
            let kind = item.file_type()?;
            if kind.is_dir() {
                directories.push(path);
                continue;
            }

            // Do not recurse through directory symlinks. A symlink to a file
            // is treated like File.GetFiles and hashed through its target.
            let is_file = kind.is_file() || (kind.is_symlink() && item.metadata()?.is_file());
            if !is_file
                || !path
                    .extension()
                    .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("ws"))
            {
                continue;
            }

            let relative = path.strip_prefix(&root).map_err(|_| {
                MergeBuildError::InvalidData("Vanilla script path escaped its root.".into())
            })?;
            let relative = relative.to_string_lossy().replace('\\', "/").to_uppercase();
            files.push((relative, path));
        }
    }

    files.sort_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
    Ok(files)
}

fn absolute_lexical_path(path: &Path) -> Result<PathBuf, MergeBuildError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };

    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

fn normalized_path_text(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.len() > 1 {
        text.trim_end_matches('/').to_owned()
    } else {
        text
    }
}

pub(crate) fn path_within_ignore_case(path: &Path, root: &Path) -> bool {
    let path = normalized_path_text(path);
    let root = normalized_path_text(root);
    if ordinal_ignore_case_equal(&path, &root) {
        return true;
    }
    if root == "/" {
        return path.starts_with('/');
    }

    let mut path_chars = path.chars();
    for root_char in root.chars() {
        if path_chars.next().map(ordinal_fold) != Some(ordinal_fold(root_char)) {
            return false;
        }
    }
    path_chars.next() == Some('/')
}

pub(crate) fn relative_path_ignore_case(path: &Path, root: &Path) -> Option<String> {
    let path_text = normalized_path_text(path);
    let root_text = normalized_path_text(root);
    if !path_within_ignore_case(path, root) {
        return None;
    }
    let root_char_count = root_text.chars().count();
    let suffix_index = path_text
        .char_indices()
        .nth(root_char_count)
        .map(|(index, _)| index)
        .unwrap_or(path_text.len());
    Some(path_text[suffix_index..].trim_start_matches('/').to_owned())
}

fn ordinal_ignore_case_equal(left: &str, right: &str) -> bool {
    left.chars()
        .map(ordinal_fold)
        .eq(right.chars().map(ordinal_fold))
}

fn ordinal_fold(character: char) -> char {
    let mut uppercase = character.to_uppercase();
    match (uppercase.next(), uppercase.next()) {
        (Some(value), None) => value,
        _ => character,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static NEXT_TEST_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "smr-vanilla-baseline-{label}-{}-{}",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn input(path: &Path) -> MergeInputFile {
        MergeInputFile::new(path.to_string_lossy(), hash_file(path).unwrap())
    }

    fn baseline(root: &Path, inputs: &[MergeInputFile], mods: &Path) -> VanillaBaseline {
        crate::merge_build::describe_vanilla_baseline(root, inputs, mods)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn cache_json_matches_system_text_json_default_escaping() {
        let entries = vec![Entry {
            path: "A/é+&'<>`\"\t\n😀".into(),
            sha256: "AB".into(),
        }];
        let json = String::from_utf8(system_text_json_entries(&entries)).unwrap();
        let expected = concat!(
            r#"[{"Path":"A/\u00E9\u002B\u0026\u0027\u003C\u003E"#,
            r#"\u0060\u0022\t\n\uD83D\uDE00","Sha256":"AB"}]"#,
        );
        assert_eq!(json, expected);
        let decoded: Vec<Entry> = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, entries);
    }

    #[test]
    fn compaction_persists_baseline_and_keeps_suppressed_or_moved_inputs() {
        let root = temp_dir("compact");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let vanilla_file = vanilla.join("A.ws");
        let suppressed_file = vanilla.join("B.ws");
        let moved_file = vanilla.join("C.ws");
        let loose_file = mods.join("D.ws");
        fs::write(&vanilla_file, "class A {}\n").unwrap();
        fs::write(&suppressed_file, "class B {}\n").unwrap();
        fs::write(&moved_file, "class C {}\n").unwrap();
        fs::write(&loose_file, "class D {}\n").unwrap();

        let mut suppressed = input(&suppressed_file);
        suppressed.suppressed_path = Some("moved/B.ws".into());
        let mut moved = input(&moved_file);
        moved.read_path = Some("archive/C.ws".into());
        let inputs = vec![
            input(&vanilla_file),
            suppressed.clone(),
            moved.clone(),
            input(&loose_file),
        ];
        let baseline = baseline(&vanilla, &inputs, &mods);
        // Suppressed and moved inputs no longer exist at their vanilla
        // locations by the time the baseline is checked; Matches requires the
        // discovered vanilla file list to equal the recorded baseline count.
        fs::remove_file(&suppressed_file).unwrap();
        fs::remove_file(&moved_file).unwrap();
        let inventory = root.join("state").join("MergeInventory.xml");

        let compacted = compact_inputs(&baseline, &inputs, Some(&inventory)).unwrap();
        assert_eq!(compacted, vec![suppressed, moved, input(&loose_file)]);
        assert_eq!(cached_entry_count(&baseline, Some(&inventory)), Some(1));
        assert!(matches(&baseline, Some(&inventory)));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_cache_is_rebuilt_only_when_all_vanilla_files_still_match() {
        let root = temp_dir("rebuild");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let file = vanilla.join("nested").join("Actor.WS");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "class Actor {}\n").unwrap();
        let inputs = vec![input(&file)];
        let baseline = baseline(&vanilla, &inputs, &mods);
        let inventory = root.join("state").join("MergeInventory.xml");

        assert_eq!(cached_entry_count(&baseline, Some(&inventory)), None);
        assert!(matches(&baseline, Some(&inventory)));
        assert_eq!(cached_entry_count(&baseline, Some(&inventory)), Some(1));

        fs::write(&file, "class Actor { var changed : int; }\n").unwrap();
        assert!(!matches(&baseline, Some(&inventory)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_cache_is_rebuilt_from_the_verified_filesystem_baseline() {
        let root = temp_dir("corrupt");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let file = vanilla.join("A.ws");
        fs::write(&file, "class A {}\n").unwrap();
        let inputs = vec![input(&file)];
        let baseline = baseline(&vanilla, &inputs, &mods);
        let inventory = root.join("state").join("MergeInventory.xml");
        let path = cache_path(&inventory, &baseline.fingerprint).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"not json").unwrap();

        assert!(matches(&baseline, Some(&inventory)));
        assert_eq!(cached_entry_count(&baseline, Some(&inventory)), Some(1));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cache_rejects_oversized_files_and_rebuilds_them() {
        let root = temp_dir("oversized");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let file = vanilla.join("A.ws");
        fs::write(&file, "class A {}\n").unwrap();
        let inputs = vec![input(&file)];
        let baseline = baseline(&vanilla, &inputs, &mods);
        let inventory = root.join("state").join("MergeInventory.xml");
        let path = cache_path(&inventory, &baseline.fingerprint).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let oversized = vec![b'x'; MAXIMUM_CACHE_BYTES as usize + 1];
        fs::write(&path, oversized).unwrap();

        assert!(matches(&baseline, Some(&inventory)));
        assert_eq!(cached_entry_count(&baseline, Some(&inventory)), Some(1));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn compact_refuses_input_records_that_do_not_match_the_baseline() {
        let root = temp_dir("changed-input");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let file = vanilla.join("A.ws");
        fs::write(&file, "class A {}\n").unwrap();
        let inputs = vec![input(&file)];
        let baseline = baseline(&vanilla, &inputs, &mods);
        let changed = vec![MergeInputFile::new(
            file.to_string_lossy().into_owned(),
            "00",
        )];
        let inventory = root.join("state").join("MergeInventory.xml");

        assert!(matches!(
            compact_inputs(&baseline, &changed, Some(&inventory)),
            Err(MergeBuildError::InvalidData(message))
                if message == "Vanilla baseline records changed before saving."
        ));
        assert_eq!(cached_entry_count(&baseline, Some(&inventory)), None);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn containment_uses_a_separator_boundary_and_ignores_case() {
        assert!(within("/game/SCRIPTS/A.ws", "/game/scripts"));
        assert!(within("/game/scripts", "/game/SCRIPTS"));
        assert!(within("/GAME/É/A.ws", "/game/é"));
        assert!(!within("/game/scripts-old/A.ws", "/game/scripts"));
    }

    #[test]
    fn matching_detects_added_and_removed_vanilla_scripts() {
        let root = temp_dir("set-change");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let file = vanilla.join("A.ws");
        fs::write(&file, "class A {}\n").unwrap();
        let inputs = vec![input(&file)];
        let baseline = baseline(&vanilla, &inputs, &mods);
        let inventory = root.join("state").join("MergeInventory.xml");
        assert!(matches(&baseline, Some(&inventory)));

        fs::write(vanilla.join("B.ws"), "class B {}\n").unwrap();
        assert!(!matches(&baseline, Some(&inventory)));
        fs::remove_file(vanilla.join("B.ws")).unwrap();
        fs::remove_file(&file).unwrap();
        assert!(!matches(&baseline, Some(&inventory)));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn inventory_without_parent_is_rejected_as_a_cache_location() {
        let baseline = VanillaBaseline {
            root: "/vanilla".into(),
            fingerprint: "A".repeat(64),
            count: 1,
            schema: 1,
        };
        assert!(cache_path(Path::new("/"), &baseline.fingerprint).is_err());
    }
}
