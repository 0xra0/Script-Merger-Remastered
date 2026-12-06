//! Compiled-output placement and shared settings updates.
//!
//! This is the Rust counterpart of `BlobMerging/CompiledOutputPlacement.cs`.
//! The merged blob must load between the mods it depends on and the mods that
//! depend on it: choose a folder name and, when needed, a priority that keep
//! that order.

use std::collections::HashSet;

use crate::blob_dependency_analysis::{compare_runtime_order, BlobModLoadSetting};
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_build::{BlobMergeManifest, DEFAULT_COMPILED_NAME};
use crate::merge_plan::{MergeEdge, MergePlan};

/// Errors from placement selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacementError {
    /// C# `InvalidOperationException`.
    InvalidOperation(String),
}

impl std::fmt::Display for PlacementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOperation(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for PlacementError {}

impl PlacementError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidOperation(message) => message,
        }
    }
}

/// `CompiledOutputPlacement.Priority`.
pub fn priority(plan: &MergePlan, settings: &[BlobModLoadSetting]) -> Result<i32, PlacementError> {
    match choose(plan, settings, None, None, None)? {
        (name, Some(value)) => {
            let _ = name;
            Ok(value)
        }
        (name, None) => Err(PlacementError::InvalidOperation(format!(
            "The selected placement is alphabetical: {name}"
        ))),
    }
}

/// `CompiledOutputPlacement.ForMerge`.
pub fn for_merge(
    loaded: &LoadedBlobMerge,
    plan: &MergePlan,
) -> Result<(String, Option<i32>), PlacementError> {
    if !plan.needs_compilation() {
        return Ok((DEFAULT_COMPILED_NAME.to_owned(), None));
    }

    let mut occupied: HashSet<String> = loaded
        .conventional_folders
        .iter()
        .filter_map(|folder| {
            std::path::Path::new(folder)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .chain(std::iter::once(loaded.loose_mod_name.clone()))
        .collect();
    for setting in &loaded.settings {
        occupied.insert(setting.mod_name.clone());
    }

    let previous_mod = previous_compiled_mod(loaded);

    // An update may keep its own folder, even though that folder and its
    // setting now exist.
    if let Some(previous_mod) = &previous_mod {
        occupied.remove(&normalized(previous_mod));
    }

    let settings: Vec<BlobModLoadSetting> = loaded
        .settings
        .iter()
        .filter(|setting| {
            previous_mod
                .as_deref()
                .is_none_or(|previous| !setting.mod_name.eq_ignore_ascii_case(previous))
        })
        .cloned()
        .collect();
    let preferred_setting = previous_mod.as_ref().and_then(|previous| {
        loaded
            .settings
            .iter()
            .find(|setting| setting.mod_name.eq_ignore_ascii_case(previous))
            .cloned()
    });

    choose(
        plan,
        &settings,
        Some(&occupied),
        previous_mod.as_deref(),
        preferred_setting,
    )
}

fn previous_compiled_mod(loaded: &LoadedBlobMerge) -> Option<String> {
    let has_compiled_output = loaded.previous.as_ref().is_some_and(|previous| {
        previous
            .manifest
            .outputs
            .iter()
            .any(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"))
    });

    has_compiled_output.then(|| {
        loaded
            .previous
            .as_ref()
            .unwrap()
            .manifest
            .compiled_mod
            .clone()
    })
}

fn normalized(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Try the preferred folder name first, then other names that sort into place,
/// then numeric priorities.
pub fn choose(
    plan: &MergePlan,
    settings: &[BlobModLoadSetting],
    occupied: Option<&HashSet<String>>,
    preferred_name: Option<&str>,
    preferred_setting: Option<BlobModLoadSetting>,
) -> Result<(String, Option<i32>), PlacementError> {
    let is_available = |name: &str| {
        !occupied.is_some_and(|occupied| {
            occupied
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(name))
        }) && !settings
            .iter()
            .any(|setting| setting.mod_name.eq_ignore_ascii_case(name))
    };

    let keeps_dependency_order = |name: &str, proposed: Option<&BlobModLoadSetting>| -> bool {
        plan.external_edges.iter().all(|edge| {
            let output_is_consumer = is_output_consumer(edge);
            let external = if output_is_consumer {
                edge.provider.as_str()
            } else {
                edge.consumer.as_str()
            };
            let setting = settings
                .iter()
                .find(|setting| setting.mod_name.eq_ignore_ascii_case(external));
            let comparison = compare_runtime_order(name, proposed, external, setting);

            if output_is_consumer {
                comparison < 0
            } else {
                comparison > 0
            }
        })
    };

    if let Some(preferred_name) = preferred_name {
        if is_available(preferred_name)
            && keeps_dependency_order(preferred_name, preferred_setting.as_ref())
        {
            return Ok((
                preferred_name.to_owned(),
                preferred_setting.and_then(|setting| setting.priority),
            ));
        }
    }

    let names: Vec<String> = candidate_names(plan)
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|name| is_valid_mod_name(name) && is_available(name))
        .collect();

    // Preserve the C# yield order (first-seen order) after deduplication.
    let ordered: Vec<String> = {
        let mut result: Vec<String> = Vec::new();
        for name in candidate_names(plan) {
            if names
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&name))
                && !result
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&name))
            {
                result.push(name);
            }
        }
        result
    };

    for name in &ordered {
        if keeps_dependency_order(name, None) {
            return Ok((name.clone(), None));
        }
    }

    for priority_value in candidate_priorities(plan, settings) {
        for name in &ordered {
            let proposed = BlobModLoadSetting {
                priority: Some(priority_value),
                is_enabled: Some(true),
                ..BlobModLoadSetting::new(name.clone())
            };

            if keeps_dependency_order(name, Some(&proposed)) {
                return Ok((name.clone(), Some(priority_value)));
            }
        }
    }

    Err(PlacementError::InvalidOperation(
        "No compiled-output priority satisfies the current dependencies. Change those priorities, or include the affected conventional blobs in this merge."
            .to_owned(),
    ))
}

/// An edge's consumer is a symbol of the merge's own output when it holds a
/// ":", as in "function:Tick". Otherwise it is another mod.
fn is_output_consumer(edge: &MergeEdge) -> bool {
    edge.consumer.contains(':')
}

/// A name based on a dependency sorts beside it, which may avoid needing a
/// numeric priority.
fn candidate_names(plan: &MergePlan) -> Vec<String> {
    let mut names = vec![
        DEFAULT_COMPILED_NAME.to_owned(),
        "modSMR_MergedCompiled".to_owned(),
        "mod0000_SMR_MergedCompiled".to_owned(),
    ];

    for edge in plan
        .external_edges
        .iter()
        .filter(|edge| !is_output_consumer(edge))
    {
        names.push(format!("{}_SMR_MergedCompiled", edge.consumer));
    }

    for provider in plan
        .external_edges
        .iter()
        .filter(|edge| is_output_consumer(edge))
        .map(|edge| edge.provider.as_str())
    {
        let limit = provider.len().min(105);
        for length in 3..limit {
            for value in "-0123456789_abcdefghijklmnopqrstuvwxyz".chars() {
                names.push(format!("{}{value}_SMR_MergedCompiled", &provider[..length]));
            }
        }
    }

    names
}

/// Numeric placement needs known consumer priorities and cannot cross a
/// Mod.io provider.
fn candidate_priorities(plan: &MergePlan, settings: &[BlobModLoadSetting]) -> Vec<i32> {
    let constraints: Vec<(bool, Option<&BlobModLoadSetting>)> = plan
        .external_edges
        .iter()
        .map(|edge| {
            let output_is_consumer = is_output_consumer(edge);
            let external = if output_is_consumer {
                edge.provider.as_str()
            } else {
                edge.consumer.as_str()
            };
            (
                output_is_consumer,
                settings
                    .iter()
                    .find(|setting| setting.mod_name.eq_ignore_ascii_case(external)),
            )
        })
        .collect();

    let is_possible = constraints.iter().all(|(output_is_consumer, setting)| {
        if *output_is_consumer {
            setting.is_none_or(|setting| !setting.is_external)
        } else {
            setting.is_some()
        }
    });
    let minimum = constraints
        .iter()
        .filter(|(output_is_consumer, _)| !output_is_consumer)
        .map(|(_, setting)| setting.and_then(|setting| setting.priority).unwrap_or(0))
        .chain(std::iter::once(0))
        .max()
        .unwrap_or(0);
    let maximum = constraints
        .iter()
        .filter(|(output_is_consumer, _)| *output_is_consumer)
        .map(|(_, setting)| setting.and_then(|setting| setting.priority).unwrap_or(9999))
        .chain(std::iter::once(9999))
        .min()
        .unwrap_or(9999);

    if !is_possible || minimum > maximum {
        return Vec::new();
    }

    (minimum..=maximum).rev().collect()
}

fn is_valid_mod_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 4 || bytes.len() > 127 {
        return false;
    }
    if !bytes[0..3].eq_ascii_case_insensitive(b"mod") {
        return false;
    }
    bytes[3..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'-')
}

trait AsciiCaseInsensitiveEq {
    fn eq_ascii_case_insensitive(&self, other: &[u8]) -> bool;
}

impl AsciiCaseInsensitiveEq for [u8] {
    fn eq_ascii_case_insensitive(&self, other: &[u8]) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .zip(other)
                .all(|(left, right)| left.eq_ignore_ascii_case(right))
    }
}

/// An output sharing the loose merged folder needs no separate setting when
/// that folder has no assigned priority.
pub fn settings_for(
    manifest: &BlobMergeManifest,
    original: &str,
) -> Result<String, PlacementError> {
    let own_entries: Vec<&str> = if manifest.shared_loose_folder {
        vec![&manifest.compiled_mod]
    } else {
        vec![&manifest.loose_mod, &manifest.compiled_mod]
    };
    let has_own_loose_folder = !manifest.shared_loose_folder
        && manifest
            .outputs
            .iter()
            .any(|output| output.path.starts_with(&manifest.loose_mod));

    if manifest.shared_loose_folder && manifest.compiled_priority.is_none() {
        return Ok(original.to_owned());
    }

    for mod_name in &own_entries {
        if has_settings_entry(original, mod_name) {
            return Err(PlacementError::InvalidOperation(
                "Load-order entries already exist for the merged output. Restore the previous merge first."
                    .to_owned(),
            ));
        }
    }

    let mut result = original.trim_end().to_owned();

    if has_own_loose_folder {
        result.push('\n');
        result.push('\n');
        append_entry(&mut result, &manifest.loose_mod, 0);
    }

    if let Some(priority) = manifest.compiled_priority {
        result.push('\n');
        append_entry(&mut result, &manifest.compiled_mod, priority);
    }

    Ok(result)
}

/// `(?im)^\s*\[(mod)\]\s*$` without the regex crate: case-insensitive header
/// detection on any line.
fn has_settings_entry(original: &str, mod_name: &str) -> bool {
    original.lines().any(|line| {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
            return false;
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        inner.eq_ignore_ascii_case(mod_name)
    })
}

fn append_entry(settings: &mut String, mod_name: &str, priority: i32) {
    settings.push_str(&format!("[{mod_name}]\n"));
    settings.push_str("Enabled=1\n");
    settings.push_str(&format!("Priority={priority}\n"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_plan::{MergeEdge, MergeNotice};

    fn plan(edges: Vec<MergeEdge>) -> MergePlan {
        MergePlan {
            files: vec![crate::merge_plan::PlannedFile {
                path: "a.ws".to_owned(),
                items: Vec::new(),
                compile: true,
                owners: vec!["modAlpha".to_owned()],
            }],
            conflicts: Vec::new(),
            notices: Vec::<MergeNotice>::new(),
            included_mods: vec!["modAlpha".to_owned()],
            external_edges: edges,
            wrappers: None,
            source_files: None,
            decisions: None,
        }
    }

    fn edge(consumer: &str, provider: &str) -> MergeEdge {
        MergeEdge {
            consumer: consumer.to_owned(),
            provider: provider.to_owned(),
            symbol: String::new(),
        }
    }

    #[test]
    fn a_zero_priority_name_sorts_before_an_alphabetical_provider() {
        // The output consumes from modBravo, which has no priority: it loads
        // alphabetically, so a name sorting before it needs no number.
        let plan = plan(vec![edge("function:Tick", "modBravo")]);
        let settings = vec![BlobModLoadSetting::new("modBravo")];

        let (name, priority) = choose(&plan, &settings, None, None, None).unwrap();
        assert_eq!(name, "mod0000_SMR_MergedCompiled");
        assert_eq!(priority, None);
    }

    #[test]
    fn provider_priority_is_matched_without_a_number_when_the_name_sorts_first() {
        let mut setting = BlobModLoadSetting::new("modBravo");
        setting.priority = Some(10);
        setting.is_enabled = Some(true);
        let plan = plan(vec![edge("function:Tick", "modBravo")]);

        let (name, priority) = choose(&plan, &[setting], None, None, None).unwrap();
        assert_eq!(name, "mod0000_SMR_MergedCompiled");
        assert_eq!(priority, Some(10));
    }

    #[test]
    fn occupied_names_force_a_number() {
        // The default name is taken by an existing folder; the fixed and
        // dependency-derived names are taken too, so a numeric priority wins.
        let plan = plan(vec![edge("function:Tick", "modBravo")]);
        let mut setting = BlobModLoadSetting::new("modBravo");
        setting.priority = Some(10);
        setting.is_enabled = Some(true);

        let occupied: HashSet<String> = [DEFAULT_COMPILED_NAME.to_owned()]
            .into_iter()
            .chain([
                "modSMR_MergedCompiled".to_owned(),
                "mod0000_SMR_MergedCompiled".to_owned(),
            ])
            .collect();

        let (name, priority) = choose(&plan, &[setting], Some(&occupied), None, None).unwrap();
        assert!(priority.is_some(), "name {name} should need a priority");
    }

    #[test]
    fn exhausted_names_and_priorities_error() {
        let plan = plan(vec![edge("function:Tick", "modBravo")]);
        let settings = vec![BlobModLoadSetting::new("modBravo")];

        // Every candidate name is unavailable, including the provider-derived
        // prefixes with every follow-up character.
        let provider = "modBravo";
        let mut occupied_names: Vec<String> = vec![
            DEFAULT_COMPILED_NAME.to_owned(),
            "modSMR_MergedCompiled".to_owned(),
            "mod0000_SMR_MergedCompiled".to_owned(),
        ];
        for length in 3..provider.len().min(105) {
            for value in "-0123456789_abcdefghijklmnopqrstuvwxyz".chars() {
                occupied_names.push(format!("{}{value}_SMR_MergedCompiled", &provider[..length]));
            }
        }
        let occupied: HashSet<String> = occupied_names.into_iter().collect();

        let error = choose(&plan, &settings, Some(&occupied), None, None).unwrap_err();
        assert!(error.message().starts_with("No compiled-output priority"));
    }

    #[test]
    fn settings_for_appends_owned_entries() {
        let mut manifest = BlobMergeManifest {
            id: "0123456789abcdef0123456789abcdef".to_owned(),
            mods_root: "/mods".to_owned(),
            loose_mod: "modLooseOne".to_owned(),
            compiled_mod: "modCompiledOne".to_owned(),
            compiled_priority: Some(7),
            inputs: Vec::new(),
            outputs: Vec::new(),
            mods: vec!["modAlpha".to_owned()],
            settings_sha256: None,
            schema: crate::merge_build::MANIFEST_SCHEMA,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        manifest.compiled_mod = "modCompiledOne".to_owned();
        manifest.shared_loose_folder = false;
        manifest.compiled_priority = Some(7);
        manifest.outputs.push(crate::merge_build::MergeOutputFile {
            path: "modLooseOne/content/scripts/a.ws".to_owned(),
            sha256: "0".repeat(64),
            mods: None,
        });

        let updated = settings_for(&manifest, "[modOther]\nPriority=3").unwrap();
        assert!(updated.contains("[modOther]"));
        assert!(updated.contains("[modLooseOne]\nEnabled=1\nPriority=0"));
        assert!(updated.contains("[modCompiledOne]\nEnabled=1\nPriority=7"));

        // An existing entry for the output is refused.
        let error = settings_for(&manifest, "[modcompiledone]").unwrap_err();
        assert!(error
            .message()
            .starts_with("Load-order entries already exist"));

        // A shared loose folder without a compiled priority keeps the text.
        manifest.shared_loose_folder = true;
        manifest.compiled_priority = None;
        assert_eq!(settings_for(&manifest, "[modOther]").unwrap(), "[modOther]");
    }
}
