//! Conflict selection and linked blob-merge groups.
//!
//! Focused Rust counterparts of `BlobConflictSelection.cs` and
//! `LinkedBlobMergeGroup.cs`. The scanner supplies the current conflict facts
//! and scan identity; this module owns the selection rules, linked-component
//! expansion, stable keys and display-path projection. It deliberately does
//! not scan the filesystem or mutate mod files.

use std::collections::{HashMap, HashSet};

use crate::blob_merge_check_cache::{BlobMergeReadiness, DeferredText};

const SELECTION_NOT_CHECKED: &str =
    "The selected source was not checked. Refresh conflicts before merging.";
const GROUP_DESCRIPTION: &str = "These conflicts are merged together because they share a compiled mod or script file. Mods shown only for context remain unchanged.";
const FILE_DESCRIPTION: &str =
    "Conflicts are shown under their original script file. The group checkbox selects the linked resolution.";

/// The FileHash facts consumed by blob-conflict selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobConflictSource {
    pub name: String,
    pub is_external: bool,
    pub origin: Option<String>,
    pub mod_io_id: i64,
    pub has_precompiled_script_definition: bool,
    pub has_precompiled_priority_conflict_definition: bool,
    pub source_file_path: Option<String>,
}

impl BlobConflictSource {
    /// Mirrors `BlobConflictSelection.IsConventionalSource`.
    pub fn is_conventional_source(&self) -> bool {
        !self.is_external
            && self.origin.as_deref().unwrap_or_default().is_empty()
            && self.mod_io_id == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobConflictCategory {
    PrecompiledScript,
    Other,
}

/// Scanner-owned projection of the relevant `ModFile` fields.
///
/// `scan_identity` is an opaque token shared by every file checked in one
/// preflight scan. It replaces C# object-reference identity without coupling
/// this engine model to the Windows file-index implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobConflictFile {
    pub relative_path: String,
    pub category: BlobConflictCategory,
    pub has_conflict: bool,
    /// Complete source list shown by the conflict tree.
    pub sources: Vec<BlobConflictSource>,
    /// Names enabled by the current, known load-order snapshot.
    pub enabled_sources: Vec<String>,
    pub scan_identity: Option<String>,
    pub readiness: Option<BlobMergeReadiness>,
    pub vanilla_script_file: Option<String>,
    pub vanilla_directory: Option<String>,
}

impl BlobConflictFile {
    pub fn active_sources(&self) -> Vec<&BlobConflictSource> {
        self.sources
            .iter()
            .filter(|source| contains_ignore_ascii_case(&self.enabled_sources, &source.name))
            .collect()
    }

    pub fn is_precompiled_script(&self) -> bool {
        self.category == BlobConflictCategory::PrecompiledScript
    }
}

/// C# `BlobConflictSelection` rules over scanner-supplied conflict facts.
pub struct BlobConflictSelection;

impl BlobConflictSelection {
    pub fn is_conventional_source(source: &BlobConflictSource) -> bool {
        source.is_conventional_source()
    }

    /// Only ordinary Mods-folder `content/precompiled.rsblob` conflicts are
    /// eligible for this merge path.
    pub fn is_conventional_conflict(file: &BlobConflictFile) -> bool {
        if !file.is_precompiled_script() || !file.has_conflict {
            return false;
        }

        let sources = file.active_sources();
        sources.len() >= 2
            && sources.iter().all(|source| source.is_conventional_source())
            && sources.iter().any(|source| {
                source.has_precompiled_script_definition
                    && source
                        .source_file_path
                        .as_deref()
                        .is_some_and(is_content_precompiled_blob_path)
            })
    }

    pub fn readiness<'a>(
        file: &'a BlobConflictFile,
        group: Option<&'a LinkedBlobMergeGroup>,
    ) -> Option<&'a BlobMergeReadiness> {
        group
            .filter(|value| value.contains_file(file))
            .map(|value| &value.readiness)
            .or(file.readiness.as_ref())
    }

    pub fn can_merge(file: &BlobConflictFile, group: Option<&LinkedBlobMergeGroup>) -> bool {
        Self::is_conventional_conflict(file)
            && Self::readiness(file, group).is_some_and(|readiness| readiness.available)
    }

    /// Check whether one source can be selected. `connected_sources` must be
    /// the scanner's transitive blob-dependency closure for this file, exactly
    /// as `BlobMergePreflight.Connected` supplies it in C#.
    pub fn can_select<F>(
        file: &BlobConflictFile,
        group: Option<&LinkedBlobMergeGroup>,
        source: Option<&str>,
        recovery_failures: &[String],
        connected_sources: &[String],
        mut inspect: F,
    ) -> bool
    where
        F: FnMut(&[String]) -> BlobMergeReadiness,
    {
        if !Self::is_conventional_conflict(file) {
            return false;
        }

        let display = file.active_sources();
        if let Some(group) = group {
            if !group.contains_file(file) {
                return false;
            }
            return group.readiness.includes(source)
                && source.is_none_or(|name| {
                    display
                        .iter()
                        .any(|item| item.name.eq_ignore_ascii_case(name))
                });
        }

        if source.is_some_and(|name| {
            !display
                .iter()
                .any(|item| item.name.eq_ignore_ascii_case(name))
        }) {
            return false;
        }
        if source.is_some_and(|name| contains_ignore_ascii_case(recovery_failures, name)) {
            return false;
        }

        let full = inspect(&Self::required_blob_sources_refs(display.iter().copied()));
        if full.available {
            return full.includes(source);
        }

        // A full selection can fail while one pair is independently ready.
        for left in 0..display.len() {
            for right in (left + 1)..display.len() {
                let pair = [display[left], display[right]];
                if source.is_some_and(|name| {
                    !pair.iter().any(|item| item.name.eq_ignore_ascii_case(name))
                }) {
                    continue;
                }
                if !pair
                    .iter()
                    .any(|item| item.has_precompiled_script_definition)
                {
                    continue;
                }
                let names = Self::required_blob_sources_refs(pair);
                if inspect(&names).includes(source) {
                    return true;
                }
            }
        }

        if display
            .iter()
            .any(|item| contains_ignore_ascii_case(recovery_failures, &item.name))
        {
            return false;
        }

        inspect(&sorted_distinct(connected_sources.iter().cloned())).includes(source)
    }

    pub fn is_unchanged_source(
        file: &BlobConflictFile,
        group: Option<&LinkedBlobMergeGroup>,
        source: &str,
    ) -> bool {
        if source.is_empty()
            || !Self::is_conventional_conflict(file)
            || !file
                .active_sources()
                .iter()
                .any(|item| item.name.eq_ignore_ascii_case(source))
        {
            return false;
        }

        Self::readiness(file, group).is_some_and(|readiness| {
            readiness.available
                && readiness.merge_inputs.is_some()
                && !readiness.includes(Some(source))
        })
    }

    /// Required compiled inputs prefer priority-conflict definitions. If no
    /// source is marked as such, all compiled definitions are retained so a
    /// required input cannot be silently omitted.
    pub fn required_blob_sources<'a>(
        sources: impl IntoIterator<Item = &'a BlobConflictSource>,
    ) -> Vec<String> {
        let definitions: Vec<&BlobConflictSource> = sources
            .into_iter()
            .filter(|source| source.has_precompiled_script_definition)
            .collect();
        let priority: Vec<&BlobConflictSource> = definitions
            .iter()
            .copied()
            .filter(|source| source.has_precompiled_priority_conflict_definition)
            .collect();
        let selected = if priority.is_empty() {
            definitions
        } else {
            priority
        };
        distinct_preserving(selected.into_iter().map(|source| source.name.clone()))
    }

    fn required_blob_sources_refs<'a>(
        sources: impl IntoIterator<Item = &'a BlobConflictSource>,
    ) -> Vec<String> {
        Self::required_blob_sources(sources)
    }

    /// Collect the required compiled inputs for all conventional conflicts.
    pub fn sources(files: &[BlobConflictFile]) -> Vec<String> {
        sorted_distinct(
            files
                .iter()
                .filter(|file| Self::is_conventional_conflict(file))
                .flat_map(|file| Self::required_blob_sources(file.active_sources())),
        )
    }

    /// Validate a multi-file selection against one scan and expand linked
    /// groups before asking the scanner to inspect the combined input set.
    pub fn check_selection<F>(
        files: &[BlobConflictFile],
        groups: &[LinkedBlobMergeGroup],
        mut inspect: F,
    ) -> BlobMergeReadiness
    where
        F: FnMut(&[String]) -> BlobMergeReadiness,
    {
        let selected: Vec<&BlobConflictFile> = files
            .iter()
            .filter(|file| file.is_precompiled_script())
            .collect();
        if selected.is_empty() {
            return BlobMergeReadiness {
                available: true,
                ..BlobMergeReadiness::default()
            };
        }

        let scan_identity = match selected[0].scan_identity.as_deref() {
            Some(value) if !value.is_empty() => value,
            _ => return failed_selection(),
        };
        if selected.iter().any(|file| {
            !Self::is_conventional_conflict(file)
                || file.readiness.is_none()
                || file.scan_identity.as_deref() != Some(scan_identity)
        }) {
            return failed_selection();
        }

        let mut expanded = Vec::new();
        for file in selected {
            if let Some(group) = groups.iter().find(|group| group.contains_file(file)) {
                expanded.extend(group.conflicts.iter().cloned());
            } else {
                expanded.push(file.clone());
            }
        }
        deduplicate_files(&mut expanded);
        if expanded.iter().any(|file| {
            !Self::is_conventional_conflict(file)
                || file.scan_identity.as_deref() != Some(scan_identity)
        }) {
            return failed_selection();
        }
        inspect(&Self::sources(&expanded))
    }

    /// Build the `ModFile` subset shown to the merge planner. Sources omitted
    /// from the selected merge remain only when preflight proves they are
    /// unchanged relative to the current compiled output.
    pub fn subset(
        file: &BlobConflictFile,
        names: &[String],
        group: Option<&LinkedBlobMergeGroup>,
    ) -> BlobConflictFile {
        let selected: HashSet<String> = names.iter().map(|name| fold(name)).collect();
        let mut result = file.clone();
        result.sources.retain(|source| {
            selected.contains(&fold(&source.name))
                || Self::is_unchanged_source(file, group, &source.name)
        });
        result
    }
}

/// A set of conflicts that share a blob, source file or output and therefore
/// must be resolved as one selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedBlobMergeGroup {
    pub conflicts: Vec<BlobConflictFile>,
    pub readiness: BlobMergeReadiness,
    pub links: Vec<String>,
    pub vanilla_directory: Option<String>,
}

impl LinkedBlobMergeGroup {
    pub fn key(&self) -> String {
        BlobConflictSelection::sources(&self.conflicts).join("\n")
    }

    fn all_links(&self) -> Vec<String> {
        distinct_preserving(
            self.links
                .iter()
                .cloned()
                .chain(Self::footprint(&self.readiness)),
        )
    }

    pub fn selection_key(&self) -> String {
        let mut links = self.all_links();
        links.sort_by(|left, right| compare_ignore_case(left, right));
        let available = if self.readiness.available {
            "True"
        } else {
            "False"
        };
        format!("{}\n{}\n{}", self.key(), available, links.join("\n"))
    }

    fn outputs_for(&self, file: &BlobConflictFile) -> Vec<String> {
        if let Some(outputs) = self
            .readiness
            .symbol_outputs
            .as_ref()
            .and_then(|map| map.get(&file.relative_path.to_uppercase()))
        {
            return outputs.clone();
        }
        match self.readiness.output_paths.as_deref() {
            Some([path]) => vec![path.clone()],
            _ => Vec::new(),
        }
    }

    pub fn paths_for(&self, file: &BlobConflictFile) -> Vec<String> {
        let Some(script_file) = file
            .vanilla_script_file
            .as_deref()
            .filter(|path| !path.trim().is_empty())
        else {
            return self.outputs_for(file);
        };
        let vanilla = file
            .vanilla_directory
            .as_deref()
            .or(self.vanilla_directory.as_deref());
        let Some(vanilla) = vanilla else {
            return self.outputs_for(file);
        };

        let path = relative_path(vanilla, script_file);
        if path.starts_with("../") {
            // Official DLC script files can sit outside content0. Preserve the
            // common content/scripts-relative identity where possible.
            let normalized = normalize_path(script_file);
            let lower = normalized.to_ascii_lowercase();
            const MARKER: &str = "/content/scripts/";
            if let Some(index) = lower.rfind(MARKER) {
                return vec![normalized[index + MARKER.len()..].to_owned()];
            }
            return self.outputs_for(file);
        }
        vec![path]
    }

    pub fn display_paths(&self) -> Vec<String> {
        let mut result = Vec::new();
        for output in self.readiness.output_paths.as_deref().unwrap_or_default() {
            let associated: Vec<&BlobConflictFile> = self
                .conflicts
                .iter()
                .filter(|file| {
                    self.outputs_for(file)
                        .iter()
                        .any(|path| path.eq_ignore_ascii_case(output))
                })
                .collect();
            if associated.is_empty() {
                push_distinct(&mut result, output.clone());
            } else {
                for file in associated {
                    for path in self.paths_for(file) {
                        push_distinct(&mut result, path);
                    }
                }
            }
        }
        result
    }

    pub fn has_file_sections(&self) -> bool {
        self.display_paths().len() > 1
    }

    pub fn layout_key(&self) -> String {
        let mut parts = vec![self.selection_key()];
        parts.extend(self.display_paths());
        let mut conflicts: Vec<&BlobConflictFile> = self.conflicts.iter().collect();
        conflicts
            .sort_by(|left, right| compare_ignore_case(&left.relative_path, &right.relative_path));
        for file in conflicts {
            parts.push(format!(
                "{}:{}",
                file.relative_path,
                self.paths_for(file).join("|")
            ));
        }
        parts.join("\n")
    }

    pub fn label(&self) -> String {
        let paths = self.display_paths();
        if let [path] = paths.as_slice() {
            return path.replace('/', "\\");
        }
        let inputs = self
            .readiness
            .blob_inputs
            .clone()
            .unwrap_or_else(|| BlobConflictSelection::sources(&self.conflicts));
        format!("Scripts from {}", inputs.join(", "))
    }

    pub fn description(&self) -> String {
        if self.readiness.available {
            GROUP_DESCRIPTION.to_owned()
        } else {
            let reason = self
                .readiness
                .failure
                .as_ref()
                .map(render_deferred_text)
                .unwrap_or_else(|| "unknown reason".to_owned());
            format!("Merge unavailable: {reason}")
        }
    }

    pub fn file_description() -> &'static str {
        FILE_DESCRIPTION
    }

    pub fn matches_file(&self, query: &str) -> bool {
        is_file_match(&self.label(), query)
            || self
                .display_paths()
                .iter()
                .any(|path| is_file_match(path, query))
    }

    fn footprint(readiness: &BlobMergeReadiness) -> Vec<String> {
        let mut links = Vec::new();
        links.extend(
            readiness
                .blob_inputs
                .iter()
                .flatten()
                .map(|name| format!("blob:{name}")),
        );
        links.extend(readiness.source_files.iter().flatten().map(|source| {
            format!(
                "source:{}/{}",
                source.mod_name,
                normalize_path(&source.path)
            )
        }));
        links.extend(
            readiness
                .output_paths
                .iter()
                .flatten()
                .map(|path| format!("output:{}", normalize_path(path))),
        );
        distinct_preserving(links)
    }

    fn contains_file(&self, file: &BlobConflictFile) -> bool {
        self.conflicts.iter().any(|member| {
            member
                .relative_path
                .eq_ignore_ascii_case(&file.relative_path)
        })
    }

    /// Create linked components and repeatedly merge components that share
    /// any blob input, loose source file or output path. Every expanded
    /// component is re-inspected after joining, matching the C# fixed-point
    /// algorithm.
    pub fn create<F>(
        files: &[BlobConflictFile],
        mut inspect: F,
        vanilla_directory: Option<String>,
    ) -> Vec<Self>
    where
        F: FnMut(&[String]) -> BlobMergeReadiness,
    {
        let mut groups: Vec<Self> = files
            .iter()
            .filter(|file| BlobConflictSelection::is_conventional_conflict(file))
            .filter_map(|file| {
                let members = vec![file.clone()];
                let readiness = inspect(&BlobConflictSelection::sources(&members));
                (readiness.available
                    && readiness.blob_inputs.is_some()
                    && readiness
                        .output_paths
                        .as_ref()
                        .is_some_and(|paths| !paths.is_empty()))
                .then(|| Self {
                    conflicts: members,
                    readiness,
                    links: Vec::new(),
                    vanilla_directory: vanilla_directory.clone(),
                })
            })
            .collect();

        loop {
            let mut changed = false;
            let mut owners: HashMap<String, usize> = HashMap::new();
            'scan: for index in 0..groups.len() {
                for key in groups[index].all_links() {
                    let folded = fold(&key);
                    if let Some(&other) = owners.get(&folded) {
                        if other == index {
                            continue;
                        }

                        let mut members = groups[other]
                            .conflicts
                            .iter()
                            .chain(groups[index].conflicts.iter())
                            .cloned()
                            .collect::<Vec<_>>();
                        deduplicate_files(&mut members);
                        members.sort_by(|left, right| {
                            compare_ignore_case(&left.relative_path, &right.relative_path)
                        });

                        let links = distinct_preserving(
                            groups[other]
                                .all_links()
                                .into_iter()
                                .chain(groups[index].all_links()),
                        );
                        let readiness = inspect(&BlobConflictSelection::sources(&members));
                        groups[other] = Self {
                            conflicts: members,
                            readiness,
                            links,
                            vanilla_directory: vanilla_directory.clone(),
                        };
                        groups.remove(index);
                        changed = true;
                        break 'scan;
                    }
                    owners.insert(folded, index);
                }
            }
            if !changed {
                break;
            }
        }
        groups
    }
}

fn failed_selection() -> BlobMergeReadiness {
    BlobMergeReadiness {
        available: false,
        failure: Some(DeferredText::new(SELECTION_NOT_CHECKED)),
        ..BlobMergeReadiness::default()
    }
}

fn is_content_precompiled_blob_path(path: &str) -> bool {
    let normalized = normalize_path(path);
    let mut parts = normalized.rsplit('/');
    parts
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("precompiled.rsblob"))
        && parts
            .next()
            .is_some_and(|parent| parent.eq_ignore_ascii_case("content"))
}

fn contains_ignore_ascii_case(values: &[String], value: &str) -> bool {
    values
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(value))
}

fn fold(value: &str) -> String {
    value.to_lowercase()
}

fn compare_ignore_case(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase().cmp(&right.to_lowercase())
}

fn sorted_distinct(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut result = distinct_preserving(values);
    result.sort_by(|left, right| compare_ignore_case(left, right));
    result
}

fn distinct_preserving(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        if seen.insert(fold(&value)) {
            result.push(value);
        }
    }
    result
}

fn push_distinct(values: &mut Vec<String>, value: String) {
    if !values
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&value))
    {
        values.push(value);
    }
}

fn deduplicate_files(files: &mut Vec<BlobConflictFile>) {
    let mut seen = HashSet::new();
    files.retain(|file| seen.insert(fold(&file.relative_path)));
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

/// Lexical, Windows-compatible relative path calculation for the paths used
/// by the original merge UI. It avoids relying on the host OS separator rules.
fn relative_path(base: &str, target: &str) -> String {
    let base = split_rooted_path(base);
    let target = split_rooted_path(target);
    if !base.0.eq_ignore_ascii_case(&target.0) {
        return normalize_path(&target_path_original(target.0, target.1));
    }

    let mut common = 0;
    while common < base.1.len()
        && common < target.1.len()
        && base.1[common].eq_ignore_ascii_case(&target.1[common])
    {
        common += 1;
    }
    let mut parts = Vec::new();
    parts.extend((common..base.1.len()).map(|_| "..".to_owned()));
    parts.extend(target.1.into_iter().skip(common));
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

fn split_rooted_path(path: &str) -> (String, Vec<String>) {
    let normalized = normalize_path(path);
    let (root, remainder) = if normalized.starts_with("//") {
        let mut parts = normalized[2..].split('/');
        let server = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        (
            format!("//{server}/{share}"),
            parts.collect::<Vec<_>>().join("/"),
        )
    } else if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        (
            normalized[..2].to_ascii_uppercase(),
            normalized[2..].trim_start_matches('/').to_owned(),
        )
    } else if normalized.starts_with('/') {
        (
            "/".to_owned(),
            normalized.trim_start_matches('/').to_owned(),
        )
    } else {
        (String::new(), normalized)
    };
    let components = remainder
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_owned)
        .collect();
    (root, components)
}

fn target_path_original(root: String, components: Vec<String>) -> String {
    if root.is_empty() {
        components.join("/")
    } else if root == "/" {
        format!("/{}", components.join("/"))
    } else if root.starts_with("//") {
        format!("{root}/{}", components.join("/"))
    } else {
        format!("{root}/{}", components.join("/"))
    }
}

fn render_deferred_text(value: &DeferredText) -> String {
    let Some(arguments) = value.arguments.as_ref() else {
        return value.text.clone();
    };
    let mut rendered = value.text.clone();
    for (index, argument) in arguments.iter().enumerate() {
        rendered = rendered.replace(&format!("{{{index}}}"), &render_deferred_text(argument));
    }
    rendered
}

fn is_file_match(path: &str, query: &str) -> bool {
    if path.is_empty() || query.trim().is_empty() {
        return false;
    }
    let text = normalize_path(path).to_lowercase();
    let pattern = normalize_path(query.trim()).to_lowercase();
    if !pattern.contains('*') && !pattern.contains('?') {
        return text.contains(&pattern);
    }
    wildcard_match(&text, &pattern)
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let input: Vec<char> = text.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let (mut i, mut p, mut star, mut retry) = (0usize, 0usize, None, 0usize);
    while i < input.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == input[i]) {
            i += 1;
            p += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            retry = i;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            retry += 1;
            i = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn source(name: &str, priority: bool) -> BlobConflictSource {
        BlobConflictSource {
            name: name.to_owned(),
            is_external: false,
            origin: None,
            mod_io_id: 0,
            has_precompiled_script_definition: true,
            has_precompiled_priority_conflict_definition: priority,
            source_file_path: Some(format!("/mods/{name}/content/precompiled.rsblob")),
        }
    }

    fn file(path: &str, names: &[&str]) -> BlobConflictFile {
        BlobConflictFile {
            relative_path: path.to_owned(),
            category: BlobConflictCategory::PrecompiledScript,
            has_conflict: true,
            sources: names.iter().map(|name| source(name, true)).collect(),
            enabled_sources: names.iter().map(|name| (*name).to_owned()).collect(),
            scan_identity: Some("scan-1".to_owned()),
            readiness: Some(ready(&["A", "B"], &["content/scripts/a.ws"])),
            vanilla_script_file: Some("C:/game/content0/scripts/a.ws".to_owned()),
            vanilla_directory: Some("C:/game/content0/scripts".to_owned()),
        }
    }

    fn ready(blobs: &[&str], outputs: &[&str]) -> BlobMergeReadiness {
        BlobMergeReadiness {
            available: true,
            merge_inputs: Some(blobs.iter().map(|value| (*value).to_owned()).collect()),
            blob_inputs: Some(blobs.iter().map(|value| (*value).to_owned()).collect()),
            output_paths: Some(outputs.iter().map(|value| (*value).to_owned()).collect()),
            ..BlobMergeReadiness::default()
        }
    }

    #[test]
    fn accepts_only_conventional_precompiled_conflicts() {
        let conflict = file("Functions\\A", &["A", "B"]);
        assert!(BlobConflictSelection::is_conventional_conflict(&conflict));

        let mut loose = conflict.clone();
        loose.category = BlobConflictCategory::Other;
        assert!(!BlobConflictSelection::is_conventional_conflict(&loose));

        let mut mod_io = conflict.clone();
        mod_io.sources[0].mod_io_id = 42;
        assert!(!BlobConflictSelection::is_conventional_conflict(&mod_io));

        let mut wrong_path = conflict;
        wrong_path.sources[0].source_file_path =
            Some("/mods/A/content/scripts/precompiled.rsblob".to_owned());
        wrong_path.sources[1].source_file_path =
            Some("/mods/B/content/scripts/precompiled.rsblob".to_owned());
        assert!(!BlobConflictSelection::is_conventional_conflict(
            &wrong_path
        ));
    }

    #[test]
    fn requires_two_active_sources() {
        let mut value = file("Functions\\A", &["A", "B"]);
        value.enabled_sources.pop();
        assert!(!BlobConflictSelection::is_conventional_conflict(&value));
    }

    #[test]
    fn required_sources_prefer_priority_definitions() {
        let values = [source("A", false), source("B", true), source("C", true)];
        assert_eq!(
            BlobConflictSelection::required_blob_sources(values.iter()),
            vec!["B".to_owned(), "C".to_owned()]
        );
    }

    #[test]
    fn required_sources_fall_back_to_all_blob_definitions() {
        let values = [source("A", false), source("B", false)];
        assert_eq!(
            BlobConflictSelection::required_blob_sources(values.iter()),
            vec!["A".to_owned(), "B".to_owned()]
        );
    }

    #[test]
    fn sources_are_case_insensitive_and_sorted() {
        let value = file("Functions\\A", &["b", "A"]);
        assert_eq!(
            BlobConflictSelection::sources(&[value]),
            vec!["A".to_owned(), "b".to_owned()]
        );
    }

    #[test]
    fn readiness_prefers_linked_group() {
        let mut value = file("Functions\\A", &["A", "B"]);
        value.readiness = Some(BlobMergeReadiness::default());
        let group = LinkedBlobMergeGroup {
            conflicts: vec![value.clone()],
            readiness: ready(&["A", "B"], &["out.ws"]),
            links: Vec::new(),
            vanilla_directory: None,
        };
        assert!(BlobConflictSelection::can_merge(&value, Some(&group)));
        assert!(!BlobConflictSelection::can_merge(&value, None));
    }

    #[test]
    fn can_select_requires_active_source_and_readiness() {
        let value = file("Functions\\A", &["A", "B"]);
        let group = LinkedBlobMergeGroup {
            conflicts: vec![value.clone()],
            readiness: ready(&["A", "B"], &["out.ws"]),
            links: Vec::new(),
            vanilla_directory: None,
        };
        assert!(BlobConflictSelection::can_select(
            &value,
            Some(&group),
            Some("A"),
            &[],
            &[],
            |_| BlobMergeReadiness::default()
        ));
        assert!(!BlobConflictSelection::can_select(
            &value,
            Some(&group),
            Some("missing"),
            &[],
            &[],
            |_| BlobMergeReadiness::default()
        ));
    }

    #[test]
    fn can_select_tries_ready_pairs_after_full_selection_fails() {
        let value = file("Functions\\A", &["A", "B", "C"]);
        let result = BlobConflictSelection::can_select(
            &value,
            None,
            Some("B"),
            &[],
            &["A".to_owned(), "B".to_owned(), "C".to_owned()],
            |names| {
                if names.len() == 3 {
                    BlobMergeReadiness::default()
                } else {
                    BlobMergeReadiness {
                        available: true,
                        merge_inputs: Some(names.to_vec()),
                        ..BlobMergeReadiness::default()
                    }
                }
            },
        );
        assert!(result);
    }

    #[test]
    fn can_select_rejects_a_source_with_recovery_failure() {
        let value = file("Functions\\A", &["A", "B"]);
        assert!(!BlobConflictSelection::can_select(
            &value,
            None,
            Some("A"),
            &["A".to_owned()],
            &["A".to_owned(), "B".to_owned()],
            |_| panic!("recovery-failed source must not be inspected"),
        ));
    }

    #[test]
    fn unrelated_linked_group_cannot_authorize_selection() {
        let value = file("Functions\\A", &["A", "B"]);
        let unrelated = file("Functions\\Other", &["X", "Y"]);
        let group = LinkedBlobMergeGroup {
            conflicts: vec![unrelated],
            readiness: ready(&["A", "B"], &["out.ws"]),
            links: Vec::new(),
            vanilla_directory: None,
        };
        assert!(!BlobConflictSelection::can_select(
            &value,
            Some(&group),
            Some("A"),
            &[],
            &[],
            |_| BlobMergeReadiness::default()
        ));
    }

    #[test]
    fn check_selection_rejects_stale_group_members_from_another_scan() {
        let first = file("Functions\\A", &["A", "B"]);
        let mut stale = file("Functions\\B", &["B", "C"]);
        stale.scan_identity = Some("old-scan".to_owned());
        let group = LinkedBlobMergeGroup {
            conflicts: vec![first.clone(), stale],
            readiness: ready(&["A", "B", "C"], &["out.ws"]),
            links: Vec::new(),
            vanilla_directory: None,
        };
        let result = BlobConflictSelection::check_selection(&[first], &[group], |_| {
            ready(&["A", "B", "C"], &["out.ws"])
        });
        assert!(!result.available);
    }

    #[test]
    fn unchanged_source_is_retained_only_when_not_in_merge_inputs() {
        let mut value = file("Functions\\A", &["A", "B"]);
        value.readiness = Some(ready(&["A"], &["out.ws"]));
        assert!(BlobConflictSelection::is_unchanged_source(
            &value, None, "B"
        ));
        assert!(!BlobConflictSelection::is_unchanged_source(
            &value, None, "A"
        ));
    }

    #[test]
    fn failed_check_selection_fails_closed_for_different_scans() {
        let first = file("Functions\\A", &["A", "B"]);
        let mut second = file("Functions\\B", &["A", "C"]);
        second.scan_identity = Some("scan-2".to_owned());
        let result = BlobConflictSelection::check_selection(&[first, second], &[], |_| {
            ready(&["A", "B"], &["out.ws"])
        });
        assert!(!result.available);
        assert_eq!(
            result.failure.as_ref().map(|failure| failure.text.as_str()),
            Some(SELECTION_NOT_CHECKED)
        );
    }

    #[test]
    fn check_selection_expands_linked_groups_before_inspection() {
        let first = file("Functions\\A", &["A", "B"]);
        let second = file("Functions\\B", &["B", "C"]);
        let group = LinkedBlobMergeGroup {
            conflicts: vec![first.clone(), second.clone()],
            readiness: ready(&["A", "B", "C"], &["out.ws"]),
            links: Vec::new(),
            vanilla_directory: None,
        };
        let mut inspected = Vec::new();
        let result = BlobConflictSelection::check_selection(&[first], &[group], |names| {
            inspected = names.to_vec();
            ready(&["A", "B", "C"], &["out.ws"])
        });
        assert!(result.available);
        assert_eq!(inspected, vec!["A", "B", "C"]);
    }

    #[test]
    fn subset_keeps_selected_and_proven_unchanged_sources() {
        let mut value = file("Functions\\A", &["A", "B"]);
        value.readiness = Some(ready(&["A"], &["out.ws"]));
        let subset = BlobConflictSelection::subset(&value, &["A".to_owned()], None);
        assert_eq!(
            subset
                .sources
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "B"]
        );
    }

    #[test]
    fn linked_groups_join_on_shared_blob_inputs() {
        let first = file("Functions\\A", &["A", "SHARED"]);
        let second = file("Functions\\B", &["B", "shared"]);
        let groups = LinkedBlobMergeGroup::create(
            &[first, second],
            |names| BlobMergeReadiness {
                available: true,
                merge_inputs: Some(names.to_vec()),
                blob_inputs: Some(names.to_vec()),
                output_paths: Some(vec![format!("{}.ws", names[0])]),
                ..BlobMergeReadiness::default()
            },
            None,
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].conflicts.len(), 2);
    }

    #[test]
    fn linked_groups_do_not_join_without_shared_footprint() {
        let first = file("Functions\\A", &["A", "X"]);
        let second = file("Functions\\B", &["B", "Y"]);
        let groups = LinkedBlobMergeGroup::create(
            &[first, second],
            |names| BlobMergeReadiness {
                available: true,
                merge_inputs: Some(names.to_vec()),
                blob_inputs: Some(names.to_vec()),
                output_paths: Some(vec![format!("{}.ws", names[0])]),
                ..BlobMergeReadiness::default()
            },
            None,
        );
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn linked_group_uses_symbol_specific_outputs_and_vanilla_paths() {
        let value = file("Functions\\A", &["A", "B"]);
        let mut readiness = ready(&["A", "B"], &["merged/out.ws", "merged/other.ws"]);
        readiness.symbol_outputs = Some(BTreeMap::from([(
            "FUNCTIONS\\A".to_owned(),
            vec!["merged/out.ws".to_owned()],
        )]));
        let group = LinkedBlobMergeGroup {
            conflicts: vec![value.clone()],
            readiness,
            links: Vec::new(),
            vanilla_directory: Some("C:/game/content0/scripts".to_owned()),
        };
        assert_eq!(group.paths_for(&value), vec!["a.ws"]);
        assert_eq!(group.display_paths(), vec!["a.ws", "merged/other.ws"]);
        assert!(group.has_file_sections());
    }

    #[test]
    fn linked_group_uses_dlc_content_scripts_relative_path() {
        let mut value = file("Functions\\A", &["A", "B"]);
        value.vanilla_script_file = Some("C:/game/dlc/dlc1/content/scripts/a.ws".to_owned());
        let group = LinkedBlobMergeGroup {
            conflicts: vec![value.clone()],
            readiness: ready(&["A", "B"], &["merged/a.ws"]),
            links: Vec::new(),
            vanilla_directory: Some("C:/game/content0/scripts".to_owned()),
        };
        assert_eq!(group.paths_for(&value), vec!["a.ws"]);
    }

    #[test]
    fn linked_group_search_supports_wildcards() {
        let mut value = file("Functions\\A", &["A", "B"]);
        value.vanilla_script_file = None;
        value.vanilla_directory = None;
        let group = LinkedBlobMergeGroup {
            conflicts: vec![value],
            readiness: ready(&["A", "B"], &["content/scripts/functions/a.ws"]),
            links: Vec::new(),
            vanilla_directory: None,
        };
        assert!(group.matches_file("*functions/*.ws"));
        assert!(group.matches_file("A.WS"));
        assert!(!group.matches_file("missing.ws"));
    }
}
