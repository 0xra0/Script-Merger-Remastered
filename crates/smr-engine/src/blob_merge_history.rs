//! Saved merge decisions and per-output source ownership (`recipe.json`).
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeHistory.cs`.
//! `recipe.json` keeps the previous merge's choices and the sources behind
//! each output; rebuilds use it to preserve decisions and removal uses it to
//! find sources that must stay together.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use wscompiler_core::ast::{ClassDecl, EnumDecl, FieldDecl, FunctionDecl, Item};
use wscompiler_core::parser::Parser;
use wscompiler_core::text_decoding;
use wscompiler_core::{recovery::write_source, Symbols};

use crate::blob_merge_adoption::{BlobMergeAdoption, BlobMergeAdoptionContext};
use crate::blob_merge_transaction::workspace_path;
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_build::{hash_file, safe_path, MergeInputFile};
use crate::merge_inventory::InventoryFileHash;
use crate::merge_inventory::InventoryMerge;
use crate::merge_inventory_store::source_hash_file;
use crate::merge_plan::{
    item_key, MergeChoice, MergeConflict, MergeOption, MergePlan, MergeSourceFile, PlannedFile,
};

/// A saved decision with the source text it was applied with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedMergeDecision {
    pub decision: MergeConflict,
    pub source: String,
}

/// The sources behind one planned output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedMergeFile {
    pub path: String,
    pub compile: bool,
    pub owners: Vec<String>,
    pub inputs: Vec<MergeSourceFile>,
    #[serde(default)]
    pub manual: bool,
}

/// The recipe: previous merge choices plus the sources behind each output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobMergeHistory {
    pub decisions: Vec<SavedMergeDecision>,
    pub files: Vec<SavedMergeFile>,
    /// These files must stay unchanged until the merge is applied. This check
    /// is kept in memory only.
    #[serde(default)]
    pub workspace_guards: Vec<MergeInputFile>,
}

/// Errors from loading or saving merge history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMergeHistoryError {
    Io(String),
    InvalidData(String),
}

impl std::fmt::Display for BlobMergeHistoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) | Self::InvalidData(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for BlobMergeHistoryError {}

fn io_error(message: impl Into<String>) -> BlobMergeHistoryError {
    BlobMergeHistoryError::Io(message.into())
}

fn invalid_data(message: impl Into<String>) -> BlobMergeHistoryError {
    BlobMergeHistoryError::InvalidData(message.into())
}

/// The `Merge` records an adopted output contributes, including retained ones.
fn adopted_merges<'a>(
    loaded: &'a LoadedBlobMerge,
    adoption: &'a BlobMergeAdoption,
) -> Vec<&'a InventoryMerge> {
    adoption
        .merges
        .iter()
        .chain(loaded.retained_adoptions.iter())
        .collect()
}

/// `BlobMergeHistory.Load`.
pub fn load(
    loaded: &LoadedBlobMerge,
    adoption: &BlobMergeAdoption,
    adoption_context: &BlobMergeAdoptionContext<'_>,
    plan: &MergePlan,
) -> Result<BlobMergeHistory, BlobMergeHistoryError> {
    let mut adopted: Vec<SavedMergeDecision> = Vec::new();

    for merge in adopted_merges(loaded, adoption) {
        let relative = merge.relative_path.replace('\\', "/");
        let path = safe_path(
            Path::new(&loaded.mods_directory),
            format!("{}/content/scripts/{}", loaded.loose_mod_name, relative),
        )
        .map_err(|error| io_error(error.to_string()))?;
        let read = loaded.read_path(&path.to_string_lossy());
        let bytes = std::fs::read(&read).map_err(|error| io_error(error.to_string()))?;
        let adopted_items = Parser::parse_source(&text_decoding::decode(&bytes), false)
            .map_err(|error| io_error(error.to_string()))?;

        for decision in plan.decisions.iter().flatten() {
            let Some(item) = find(&decision.key, &adopted_items) else {
                continue;
            };

            let options = decision
                .inputs
                .as_ref()
                .unwrap_or(&decision.options)
                .clone();
            let inputs: Vec<MergeOption> = options
                .into_iter()
                .filter(|option| {
                    option.mod_name.eq_ignore_ascii_case(&loaded.loose_mod_name)
                        || merge.mods.iter().any(|source| {
                            source_hash_matches(loaded, source, &option.mod_name, &relative)
                        })
                })
                .collect();

            let mut adopted_source = write_source(std::slice::from_ref(&item))
                .map_err(|error| io_error(error.to_string()))?;

            let current = inputs
                .iter()
                .find(|option| option.mod_name.eq_ignore_ascii_case(&loaded.loose_mod_name));
            if let Some(current) = current {
                let is_plain_function = match &item {
                    Item::FunctionItem(function) => function.annotation.is_none(),
                    _ => false,
                };
                if is_plain_function {
                    if let Some(comparison) = loaded
                        .planning_cache
                        .try_get(&decision.key, &current.mod_name)
                    {
                        let identity = crate::blob_merging::MergeBodyComparison::identity(&item)
                            .map_err(|error| io_error(error.to_string()))?;
                        if comparison.input == identity && current.source == comparison.source {
                            adopted_source = comparison.source.clone();
                        }
                    }
                }
            }

            let mut decision = decision.clone();
            decision.inputs = Some(inputs.clone());
            decision.options = inputs;
            adopted.push(SavedMergeDecision {
                decision,
                source: adopted_source,
            });
        }
    }

    let Some(previous) = &loaded.previous else {
        return Ok(BlobMergeHistory {
            decisions: adopted,
            files: Vec::new(),
            workspace_guards: Vec::new(),
        });
    };

    let workspace = workspace_path(
        loaded
            .state_file
            .as_deref()
            .ok_or_else(|| invalid_data("Invalid saved merge source."))?,
        &previous.manifest.id,
    );

    if let Some(retained) = &previous.workspace {
        let mut guards: Vec<MergeInputFile> = Vec::new();

        for file in retained {
            let path =
                safe_path(&workspace, &file.path).map_err(|error| io_error(error.to_string()))?;
            let path_text = path.to_string_lossy().into_owned();
            let exists = path.is_file();
            let hash = if exists { hash_file(&path).ok() } else { None };

            if hash.as_deref() != Some(file.sha256.to_ascii_uppercase().as_str())
                && hash.as_deref() != Some(file.sha256.to_ascii_lowercase().as_str())
            {
                return Err(io_error(format!(
                    "Saved merged source changed or is missing: {path_text}"
                )));
            }

            guards.push(MergeInputFile::new(path_text, file.sha256.clone()));
        }

        let recipe = workspace.join("recipe.json");
        if recipe.is_file() {
            let text =
                std::fs::read_to_string(&recipe).map_err(|error| io_error(error.to_string()))?;
            let history: BlobMergeHistory = serde_json::from_str(&text)
                .map_err(|error| invalid_data(format!("Invalid saved merge source: {error}")))?;

            let mut decisions: Vec<SavedMergeDecision> = history
                .decisions
                .iter()
                .map(|saved| match_inputs(saved, plan, loaded))
                .collect();
            for entry in adopted {
                if !decisions
                    .iter()
                    .any(|saved| saved.decision.key == entry.decision.key)
                {
                    decisions.push(entry);
                }
            }

            return Ok(BlobMergeHistory {
                workspace_guards: guards,
                decisions,
                files: history.files,
            });
        }
    }

    Err(invalid_data("Invalid saved merge source."))
}

/// An unchanged input may have different text after comparison cleanup; match
/// it to the current form so a rebuild does not mistake that spelling change
/// for a new edit.
fn match_inputs(
    saved: &SavedMergeDecision,
    plan: &MergePlan,
    loaded: &LoadedBlobMerge,
) -> SavedMergeDecision {
    let Some(current) = plan
        .decisions
        .iter()
        .flatten()
        .find(|decision| decision.key == saved.decision.key)
    else {
        return saved.clone();
    };

    let previous_inputs = saved
        .decision
        .inputs
        .clone()
        .unwrap_or_else(|| saved.decision.options.clone());
    let current_inputs = current
        .inputs
        .clone()
        .unwrap_or_else(|| current.options.clone());

    let inputs: Vec<MergeOption> = previous_inputs
        .into_iter()
        .map(|previous| {
            let Some(next) = current_inputs
                .iter()
                .find(|option| option.mod_name == previous.mod_name && option.id == previous.id)
            else {
                return previous;
            };
            if next.source == previous.source {
                return previous;
            }

            let module = loaded
                .modules
                .iter()
                .find(|module| module.name == previous.mod_name);
            let original = module.and_then(|module| {
                let items: Vec<Item> = module
                    .files
                    .iter()
                    .flat_map(|file| file.items.iter().cloned())
                    .collect();
                find(&saved.decision.key, &items)
            });
            let Some(original) = original else {
                return previous;
            };

            let round_trip = Parser::parse_source(&previous.source, false)
                .ok()
                .and_then(|parsed| write_source(&parsed).ok());
            if let Some(round_trip) = round_trip {
                if let Ok(original_source) = write_source(std::slice::from_ref(&original)) {
                    if round_trip == original_source {
                        return next.clone();
                    }
                }
            }

            previous
        })
        .collect();

    let mut decision = saved.decision.clone();
    decision.inputs = Some(inputs);
    SavedMergeDecision {
        decision,
        source: saved.source.clone(),
    }
}

fn source_hash_matches(
    loaded: &LoadedBlobMerge,
    source: &InventoryFileHash,
    mod_name: &str,
    relative: &str,
) -> bool {
    if !source.name.eq_ignore_ascii_case(mod_name) {
        return false;
    }

    let Some(blob_source) = loaded
        .sources
        .iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(mod_name))
    else {
        return false;
    };
    let directory = &blob_source.directory;

    let original = match &source.source_file_path {
        Some(path) => path.clone(),
        None => Path::new(directory)
            .join("content")
            .join("scripts")
            .join(relative.replace('\\', "/"))
            .to_string_lossy()
            .into_owned(),
    };
    let Ok(hash) = source_hash_file(Path::new(&original)) else {
        return false;
    };

    source
        .hash
        .as_deref()
        .is_some_and(|expected| expected == hash)
}

/// `BlobMergeHistory.Save`: `base/` keeps each file before manual edits;
/// `compiled/` and `loose/` keep the merged results.
pub fn save(
    directory: &Path,
    loaded: &LoadedBlobMerge,
    adoption: &BlobMergeAdoption,
    adoption_context: &BlobMergeAdoptionContext<'_>,
    plan: &MergePlan,
    choices: &HashMap<String, MergeChoice>,
    baselines: Option<&HashMap<String, PlannedFile>>,
) -> Result<(), BlobMergeHistoryError> {
    std::fs::create_dir_all(directory).map_err(|error| io_error(error.to_string()))?;

    let edited_items: Vec<Item> = plan
        .files
        .iter()
        .filter(|file| baselines.is_some_and(|baselines| baselines.contains_key(&file.path)))
        .flat_map(|file| file.items.iter().cloned())
        .collect();

    let mut decisions: Vec<SavedMergeDecision> = Vec::new();
    for decision in plan.decisions.iter().flatten() {
        let source = match find(&decision.key, &edited_items) {
            Some(edited) => write_source(std::slice::from_ref(&edited))
                .map_err(|error| io_error(error.to_string()))?,
            None => match choices.get(&decision.key) {
                Some(choice) => {
                    if let Some(edited) = &choice.edited_source {
                        edited.clone()
                    } else {
                        let selected = decision
                            .options
                            .iter()
                            .find(|option| option.id == choice.option)
                            .ok_or_else(|| {
                                io_error("The chosen merge option is unavailable.".to_owned())
                            })?;
                        selected.source.clone()
                    }
                }
                None => decision
                    .options
                    .first()
                    .map(|option| option.source.clone())
                    .unwrap_or_default(),
            },
        };
        decisions.push(SavedMergeDecision {
            decision: decision.clone(),
            source,
        });
    }

    let mut files: Vec<SavedMergeFile> = Vec::new();
    for file in &plan.files {
        let path = safe_path(
            directory,
            format!(
                "{}/{}",
                if file.compile { "compiled" } else { "loose" },
                file.path
            ),
        )
        .map_err(|error| io_error(error.to_string()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
        }
        let source = file.source().map_err(io_error)?;
        std::fs::write(&path, source).map_err(|error| io_error(error.to_string()))?;

        let mut manual = false;
        if let Some(baseline) = baselines.and_then(|baselines| baselines.get(&file.path)) {
            let normalized = normalize_baseline(baseline, file);
            let previous = safe_path(directory, format!("base/{}", file.path))
                .map_err(|error| io_error(error.to_string()))?;
            if let Some(parent) = previous.parent() {
                std::fs::create_dir_all(parent).map_err(|error| io_error(error.to_string()))?;
            }
            let normalized_source = normalized.source().map_err(io_error)?;
            std::fs::write(&previous, normalized_source.clone())
                .map_err(|error| io_error(error.to_string()))?;
            manual = normalized_source != file.source().map_err(io_error)?;
        }

        files.push(SavedMergeFile {
            path: file.path.clone(),
            compile: file.compile,
            owners: file.owners.clone(),
            inputs: planned_file_inputs(loaded, adoption, adoption_context, file)?,
            manual,
        });
    }

    let recipe = serde_json::to_string(&BlobMergeHistory {
        decisions,
        files,
        workspace_guards: Vec::new(),
    })
    .map_err(|error| invalid_data(error.to_string()))?;
    std::fs::write(directory.join("recipe.json"), recipe.as_bytes())
        .map_err(|error| io_error(error.to_string()))?;

    Ok(())
}

/// `Inputs(PlannedFile file)`: the source files behind one planned output.
fn planned_file_inputs(
    loaded: &LoadedBlobMerge,
    adoption: &BlobMergeAdoption,
    adoption_context: &BlobMergeAdoptionContext<'_>,
    file: &PlannedFile,
) -> Result<Vec<MergeSourceFile>, BlobMergeHistoryError> {
    let mut keys: HashSet<String> = HashSet::new();
    for item in &file.items {
        keys.insert(item_key(item).map_err(|error| invalid_data(error))?);
    }

    let mut result: Vec<MergeSourceFile> = Vec::new();
    let mut push = |entry: MergeSourceFile, seen: &mut HashSet<(String, String)>| {
        let key = (entry.mod_name.clone(), entry.path.clone());
        if seen.insert(key) {
            result.push(entry);
        }
    };
    let mut seen: HashSet<(String, String)> = HashSet::new();

    for owner in &file.owners {
        let module = loaded
            .modules
            .iter()
            .find(|module| module.name.eq_ignore_ascii_case(owner));

        if module.is_some_and(|module| module.is_blob) {
            push(
                MergeSourceFile {
                    mod_name: owner.clone(),
                    path: String::new(),
                },
                &mut seen,
            );
            continue;
        }

        if let Some(module) = module {
            for source in &module.files {
                let path_matches = source
                    .path
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(&file.path.replace('\\', "/"));
                let item_matches = source.items.iter().any(|item| {
                    item_key(item)
                        .map(|key| keys.contains(&key))
                        .unwrap_or(false)
                });

                if path_matches || item_matches {
                    push(
                        MergeSourceFile {
                            mod_name: owner.clone(),
                            path: source.path.clone(),
                        },
                        &mut seen,
                    );
                }
            }
        }

        let adopted = adoption
            .for_file(adoption_context, file)
            .map_err(|error| io_error(error.to_string()))?;
        for merge in adopted {
            if merge
                .mods
                .iter()
                .any(|source| source.name.eq_ignore_ascii_case(owner))
            {
                push(
                    MergeSourceFile {
                        mod_name: owner.clone(),
                        path: merge.relative_path.replace('\\', "/"),
                    },
                    &mut seen,
                );
            }
        }
    }

    Ok(result)
}

/// Use the same form for matching declarations so the comparison shows the
/// user's edits.
fn normalize_baseline(baseline: &PlannedFile, merged: &PlannedFile) -> PlannedFile {
    let mut items = baseline.items.clone();

    for item in items.iter_mut() {
        if let Item::ClassItem(class) = item {
            let Some(actual) = merged.items.iter().find_map(|candidate| match candidate {
                Item::ClassItem(other)
                    if Symbols::class_key(other) == Symbols::class_key(class) =>
                {
                    Some(other)
                }
                _ => None,
            }) else {
                continue;
            };

            class.parent = actual.parent.clone();
            class.methods = class
                .methods
                .iter()
                .map(|method| {
                    actual
                        .methods
                        .iter()
                        .find(|value| value.name == method.name)
                        .cloned()
                        .unwrap_or_else(|| method.clone())
                })
                .collect();
            class.fields = class
                .fields
                .iter()
                .map(|field| {
                    actual
                        .fields
                        .iter()
                        .find(|value| {
                            value.names.len() == field.names.len()
                                && value
                                    .names
                                    .iter()
                                    .zip(&field.names)
                                    .all(|(left, right)| left == right)
                        })
                        .cloned()
                        .unwrap_or_else(|| field.clone())
                })
                .collect();
        }
    }

    for index in 0..items.len() {
        if let Item::FunctionItem(function) = &items[index] {
            let replacement = merged.items.iter().find_map(|candidate| match candidate {
                Item::FunctionItem(actual)
                    if actual.name == function.name && actual.annotation == function.annotation =>
                {
                    Some(actual.clone())
                }
                _ => None,
            });
            if let Some(replacement) = replacement {
                items[index] = Item::FunctionItem(FunctionDecl { ..replacement });
            }
        }
    }

    PlannedFile {
        path: baseline.path.clone(),
        items,
        compile: baseline.compile,
        owners: baseline.owners.clone(),
    }
}

/// Resolve a merge-plan key to the item it names inside a parsed module.
pub fn find(key: &str, items: &[Item]) -> Option<Item> {
    if let Some(rest) = key.strip_prefix("type:") {
        let (owner, member) = match rest.find('/') {
            Some(separator) => (&rest[..separator], &rest[separator + 1..]),
            None => (rest, ""),
        };
        let class = items.iter().find_map(|item| match item {
            Item::ClassItem(class) if Symbols::class_key(class) == owner => Some(class),
            _ => None,
        })?;

        if let Some(method_name) = member.strip_prefix("method:") {
            return class
                .methods
                .iter()
                .find(|method| method.name == method_name)
                .map(|method| Item::FunctionItem(FunctionDecl { ..method.clone() }));
        }

        if let Some(field_name) = member.strip_prefix("field:") {
            return class
                .fields
                .iter()
                .find(|field| field.names.iter().any(|name| name == field_name))
                .map(|field| Item::FieldItem(field.clone()));
        }

        if member == "header" {
            return Some(Item::ClassItem(ClassDecl {
                name: class.name.clone(),
                parent: class.parent.clone(),
                state_machine_of: class.state_machine_of.clone(),
                is_import: class.is_import,
                is_abstract: class.is_abstract,
                is_state_machine: class.is_state_machine,
                is_struct: class.is_struct,
                ..ClassDecl::default()
            }));
        }

        if let Some(field) = member.strip_prefix("default:") {
            let (field, occurrence) = match field.rfind('#') {
                Some(suffix) => {
                    let number = field[suffix + 1..].parse::<usize>().ok()?;
                    (&field[..suffix], number.saturating_sub(1))
                }
                None => (field, 0),
            };
            let value = class
                .defaults
                .iter()
                .filter(|entry| entry.field == field)
                .nth(occurrence)?;

            return Some(Item::ClassItem(ClassDecl {
                name: class.name.clone(),
                state_machine_of: class.state_machine_of.clone(),
                defaults: vec![value.clone()],
                ..ClassDecl::default()
            }));
        }

        if let Some(hint) = member.strip_prefix("hint:") {
            if let Some((_, value)) = class.hints.iter().find(|(name, _)| name == hint) {
                return Some(Item::ClassItem(ClassDecl {
                    name: class.name.clone(),
                    state_machine_of: class.state_machine_of.clone(),
                    hints: vec![(hint.to_owned(), value.clone())],
                    ..ClassDecl::default()
                }));
            }
        }
    }

    if let Some(rest) = key.strip_prefix("enum:") {
        let (name, member) = match rest.find('/') {
            Some(separator) => (&rest[..separator], &rest[separator + 1..]),
            None => (rest, ""),
        };
        let enumeration = items.iter().find_map(|item| match item {
            Item::EnumItem(enumeration) if enumeration.name == name => Some(enumeration),
            _ => None,
        });

        if let Some(enumeration) = enumeration {
            if member.is_empty() {
                return Some(Item::EnumItem(enumeration.clone()));
            }

            let value = enumeration
                .members
                .iter()
                .find(|(entry, _)| entry == member)
                .map(|(entry, value)| (entry.clone(), *value))?;
            return Some(Item::EnumItem(EnumDecl {
                name: name.to_owned(),
                members: vec![value],
                lines: Vec::new(),
            }));
        }
    }

    items
        .iter()
        .find(|item| {
            let is_class = matches!(item, Item::ClassItem(_));
            let is_multi_field = match item {
                Item::FieldItem(field) => field.names.len() != 1,
                _ => false,
            };
            !is_class && !is_multi_field && item_key(item).as_deref() == Ok(key)
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_plan::{MergeModule, MergeOption};
    use wscompiler_core::ast::{
        Annotation, AnnotationKind, DefaultAssignment, Expr, ExprKind, FunctionDecl,
        FunctionSpecifiers, SourceFile,
    };

    fn class_decl() -> ClassDecl {
        let mut decl = ClassDecl::default();
        decl.name = "WitchPlayer".to_owned();
        decl.parent = Some("R4Player".to_owned());
        ClassDecl { ..decl }
    }

    fn function(name: &str, annotation: Option<Annotation>) -> FunctionDecl {
        FunctionDecl {
            name: name.to_owned(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation,
            compiled_flags: None,
            line: 0,
            uses_wrapped_method: false,
        }
    }

    fn module_items() -> Vec<Item> {
        let mut class = class_decl();
        class.methods = vec![
            function("OnSpawned", None),
            function(
                "OnDamaged",
                Some(Annotation::new(
                    AnnotationKind::WrapMethod,
                    Some("WitchPlayer".to_owned()),
                    1,
                )),
            ),
        ];
        vec![
            Item::ClassItem(class),
            Item::FunctionItem(function("GetLevel", None)),
        ]
    }

    #[test]
    fn find_resolves_type_member_keys() {
        let items = module_items();

        assert!(find("type:WitchPlayer/header", &items).is_some());
        let method = find("type:WitchPlayer/method:OnSpawned", &items).unwrap();
        match method {
            Item::FunctionItem(function) => assert_eq!(function.name, "OnSpawned"),
            _ => panic!("expected a function"),
        }
        let wrapped = find("type:WitchPlayer/method:OnDamaged", &items).unwrap();
        match wrapped {
            Item::FunctionItem(function) => {
                assert!(function.annotation.is_some(), "annotation preserved")
            }
            _ => panic!("expected a function"),
        }
        assert!(find("type:WitchPlayer/method:Missing", &items).is_none());
        assert!(find("type:Missing/header", &items).is_none());

        // Plain functions resolve through the merge key.
        let plain = find("function:GetLevel", &items).unwrap();
        match plain {
            Item::FunctionItem(function) => assert_eq!(function.name, "GetLevel"),
            _ => panic!("expected a function"),
        }
    }

    #[test]
    fn find_resolves_enum_and_default_keys() {
        let mut class = ClassDecl::default();
        class.name = "WitchPlayer".to_owned();
        class.defaults.push(DefaultAssignment {
            field: "vitality".to_owned(),
            value: Expr {
                kind: ExprKind::IntLit(100),
                line: 1,
            },
        });
        class.defaults.push(DefaultAssignment {
            field: "vitality".to_owned(),
            value: Expr {
                kind: ExprKind::IntLit(200),
                line: 1,
            },
        });
        class.hints = vec![("comment".to_owned(), "keep".to_owned())];
        let enumeration = EnumDecl {
            name: "EEffectType".to_owned(),
            members: vec![("None".to_owned(), Some(0)), ("Fire".to_owned(), Some(1))],
            lines: Vec::new(),
        };
        let items = vec![Item::ClassItem(class), Item::EnumItem(enumeration)];

        let first = find("type:WitchPlayer/default:vitality", &items).unwrap();
        match first {
            Item::ClassItem(decl) => {
                assert_eq!(decl.defaults.len(), 1);
                assert_eq!(decl.defaults[0].field, "vitality");
            }
            _ => panic!("expected a class fragment"),
        }
        let second = find("type:WitchPlayer/default:vitality#2", &items).unwrap();
        match second {
            Item::ClassItem(decl) => assert_eq!(decl.defaults.len(), 1),
            _ => panic!("expected a class fragment"),
        }

        let hint = find("type:WitchPlayer/hint:comment", &items).unwrap();
        match hint {
            Item::ClassItem(decl) => assert_eq!(decl.hints[0].1, "keep"),
            _ => panic!("expected a class fragment"),
        }

        let enumeration = find("enum:EEffectType", &items).unwrap();
        match enumeration {
            Item::EnumItem(decl) => assert_eq!(decl.members.len(), 2),
            _ => panic!("expected an enum"),
        }
        let member = find("enum:EEffectType/Fire", &items).unwrap();
        match member {
            Item::EnumItem(decl) => {
                assert_eq!(decl.members, vec![("Fire".to_owned(), Some(1))])
            }
            _ => panic!("expected an enum fragment"),
        }
    }

    #[test]
    fn save_writes_recipe_files_and_flags_manual_edits() {
        use crate::merge_plan::{MergeModule, MergeOption};

        let base = std::env::temp_dir().join(format!(
            "smr-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let _ = std::fs::remove_dir_all(&base);

        let mut class = class_decl();
        class.methods = vec![function("OnSpawned", None)];
        let planned = PlannedFile {
            path: "player.ws".to_owned(),
            items: vec![Item::ClassItem(class)],
            compile: true,
            owners: vec!["modAlpha".to_owned()],
        };
        let plan = MergePlan {
            files: vec![planned.clone()],
            conflicts: vec![MergeConflict {
                key: "function:GetLevel".to_owned(),
                options: vec![MergeOption {
                    id: "modAlpha".to_owned(),
                    mod_name: "modAlpha".to_owned(),
                    source: "function GetLevel() {}".to_owned(),
                }],
                original: None,
                inputs: None,
            }],
            notices: Vec::new(),
            included_mods: vec!["modAlpha".to_owned()],
            external_edges: Vec::new(),
            wrappers: None,
            source_files: None,
            decisions: Some(vec![MergeConflict {
                key: "function:GetLevel".to_owned(),
                options: vec![MergeOption {
                    id: "modAlpha".to_owned(),
                    mod_name: "modAlpha".to_owned(),
                    source: "function GetLevel() {}".to_owned(),
                }],
                original: None,
                inputs: None,
            }]),
        };

        let mut choices = HashMap::new();
        choices.insert(
            "function:GetLevel".to_owned(),
            MergeChoice {
                option: "modAlpha".to_owned(),
                edited_source: None,
            },
        );

        // A baseline that normalizes to the same source is not manual.
        let baseline = PlannedFile {
            path: planned.path.clone(),
            items: planned.items.clone(),
            compile: planned.compile,
            owners: planned.owners.clone(),
        };
        let mut baselines = HashMap::new();
        baselines.insert("player.ws".to_owned(), baseline);

        let loaded = LoadedBlobMerge::default();
        let adoption = BlobMergeAdoption::default();
        let context = BlobMergeAdoptionContext {
            loose_mod_name: &loaded.loose_mod_name,
            mods_directory: Path::new(&loaded.mods_directory),
            inventory_path: None,
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &HashMap::new(),
        };

        save(
            &base,
            &loaded,
            &adoption,
            &context,
            &plan,
            &choices,
            Some(&baselines),
        )
        .unwrap();

        assert!(base.join("compiled/player.ws").is_file());
        assert!(base.join("base/player.ws").is_file());
        let recipe_text = std::fs::read_to_string(base.join("recipe.json")).unwrap();
        let history: BlobMergeHistory = serde_json::from_str(&recipe_text).unwrap();
        assert_eq!(history.files.len(), 1);
        assert!(!history.files[0].manual);
        assert_eq!(history.files[0].owners, vec!["modAlpha".to_owned()]);
        assert_eq!(history.decisions.len(), 1);
        assert_eq!(history.decisions[0].source, "function GetLevel() {}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn match_inputs_adopts_round_trip_equal_sources() {
        let source_a = "function GetLevel() { return 1; }";
        let source_b = "function GetLevel() { return 2; }";

        let option = |source: &str| MergeOption {
            id: "modAlpha".to_owned(),
            mod_name: "modAlpha".to_owned(),
            source: source.to_owned(),
        };
        let saved = SavedMergeDecision {
            decision: MergeConflict {
                key: "function:GetLevel".to_owned(),
                options: vec![option(source_a)],
                original: None,
                inputs: Some(vec![option(source_a)]),
            },
            source: source_a.to_owned(),
        };
        let plan = MergePlan {
            files: Vec::new(),
            conflicts: Vec::new(),
            notices: Vec::new(),
            included_mods: Vec::new(),
            external_edges: Vec::new(),
            wrappers: None,
            source_files: None,
            decisions: Some(vec![MergeConflict {
                key: "function:GetLevel".to_owned(),
                options: vec![option(source_b.clone())],
                original: None,
                inputs: Some(vec![option(source_b.clone())]),
            }]),
        };
        let loaded = LoadedBlobMerge::default();

        // Different code: the previous spelling is kept.
        let kept = match_inputs(&saved, &plan, &loaded);
        assert_eq!(kept.decision.inputs.as_ref().unwrap()[0].source, source_a);

        // Whitespace-only differences normalize to the same source: adopt the
        // current spelling from the module.
        let whitespace = "function GetLevel()  {  return 1; }";
        let parsed = Parser::parse_source(whitespace, false).unwrap();
        let module = MergeModule {
            name: "modAlpha".to_owned(),
            files: vec![SourceFile::new("modAlpha/content/scripts/a.ws", parsed)],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        };
        let loaded = LoadedBlobMerge {
            modules: vec![module],
            ..LoadedBlobMerge::default()
        };
        let plan = MergePlan {
            decisions: Some(vec![MergeConflict {
                key: "function:GetLevel".to_owned(),
                options: vec![option(whitespace)],
                original: None,
                inputs: Some(vec![option(whitespace)]),
            }]),
            ..plan
        };
        let adopted = match_inputs(&saved, &plan, &loaded);
        assert_eq!(
            adopted.decision.inputs.as_ref().unwrap()[0].source,
            whitespace
        );
    }
}
