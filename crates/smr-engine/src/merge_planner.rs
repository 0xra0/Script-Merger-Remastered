//! Source-level merge planning port, based on `Merging/MergePlan.cs`.
//!
//! This batch implements selected/related loose-file selection, declaration and
//! member merging, conflict choices, wrapper ordering, output layout, initial
//! compile reasons, external references, enum-value protection and compile
//! dependency closure. Recursive loose-caller inclusion reaches a fixed point;
//! typed retained-default checks and conservative unparsed-source handling are
//! included. Saved-plan validation and transactional execution preflight remain
//! follow-up work.

use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error;
use std::fmt;

use sha2::{Digest, Sha256};
use wscompiler_core::ast::{
    AnnotationKind, ClassDecl, DefaultAssignment, EnumDecl, FieldDecl, FunctionDecl, Item,
    SourceFile, TypeRef,
};
use wscompiler_core::default_values::DefaultValues;
use wscompiler_core::parser::Parser;
use wscompiler_core::recovery::{write_expression, write_source, EnumResolver};
use wscompiler_core::script_blob::{ScriptDefault, ScriptDefaultNode};
use wscompiler_core::symbols::Symbols;

use crate::blob_merging::MergeBodyComparison;
use crate::declaration_catalog::{self, DeclarationCatalog};
use crate::merge_plan::{
    item_key, MergeChoice, MergeConflict, MergeEdge, MergeModule, MergeNotice, MergeOption,
    MergePlan, MergeSourceFile, MergeWrapper, PlannedFile,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumRenumberingError {
    pub enum_name: String,
}

impl fmt::Display for EnumRenumberingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Merging {} would change compiled enum values. Enum renumbering is not supported.",
            self.enum_name
        )
    }
}
impl Error for EnumRenumberingError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergePlannerError {
    Message(String),
    EnumRenumbering(EnumRenumberingError),
}

impl fmt::Display for MergePlannerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
            Self::EnumRenumbering(error) => fmt::Display::fmt(error, f),
        }
    }
}
impl Error for MergePlannerError {}

#[derive(Debug, Clone)]
struct Origin {
    owner: String,
    path: String,
    item: Item,
    ordinal: usize,
}

#[derive(Debug, Clone)]
struct Part {
    id: String,
    item: Item,
    owners: Vec<String>,
    vanilla_path: Option<String>,
    source_owner: Option<String>,
}

struct PlannerState<'a> {
    choices: Option<&'a HashMap<String, MergeChoice>>,
    body_comparisons: Option<&'a HashMap<(String, String), MergeBodyComparison>>,
    conflicts: Vec<MergeConflict>,
    decisions: Vec<MergeConflict>,
}

impl<'a> PlannerState<'a> {
    fn new(
        choices: Option<&'a HashMap<String, MergeChoice>>,
        body_comparisons: Option<&'a HashMap<(String, String), MergeBodyComparison>>,
    ) -> Self {
        Self {
            choices,
            body_comparisons,
            conflicts: Vec::new(),
            decisions: Vec::new(),
        }
    }

    fn choose(
        &mut self,
        key: &str,
        entries: &[Origin],
        original: Option<&Origin>,
    ) -> Result<Origin, MergePlannerError> {
        if entries.is_empty() {
            return Err(MergePlannerError::Message(format!(
                "Merge group has no options: {key}"
            )));
        }

        let body_comparisons = self.body_comparisons;
        let normalized = entries
            .iter()
            .all(|entry| verified_body_comparison(body_comparisons, key, entry).is_some())
            && original
                .map(|entry| verified_body_comparison(body_comparisons, key, entry).is_some())
                .unwrap_or(true);
        let compared = |entry: &Origin| -> Result<String, MergePlannerError> {
            if normalized {
                let value = verified_body_comparison(body_comparisons, key, entry)
                    .expect("normalized comparison was checked");
                Ok(format!("{}\n{}", value.source, value.contract))
            } else {
                canonical(&entry.item)
            }
        };
        let source = |entry: &Origin| -> Result<String, MergePlannerError> {
            if normalized {
                Ok(verified_body_comparison(body_comparisons, key, entry)
                    .expect("normalized comparison was checked")
                    .source
                    .clone())
            } else {
                source_text(&entry.item)
            }
        };

        let mut changed = Vec::new();
        for entry in entries {
            let is_changed = match original {
                Some(previous) => compared(entry)? != compared(previous)?,
                None => true,
            };
            if is_changed {
                changed.push(entry.clone());
            }
        }
        let candidates: Vec<Origin> = if changed.is_empty() {
            vec![entries[0].clone()]
        } else {
            changed
        };
        let mut alternatives: Vec<Origin> = Vec::new();
        let mut alternative_keys = HashSet::new();
        for entry in candidates {
            let identity = compared(&entry)?;
            if alternative_keys.insert(identity) {
                alternatives.push(entry);
            }
        }

        let original_source = match original {
            Some(entry) => Some(source(entry)?),
            None => None,
        };
        let option_for = |entry: &Origin| -> Result<MergeOption, MergePlannerError> {
            let identity = canonical(&entry.item)?;
            let digest = Sha256::digest(identity.as_bytes());
            let hash = hex_upper(&digest)[..16].to_owned();
            Ok(MergeOption {
                id: format!("{}:{hash}", entry.owner),
                mod_name: entry.owner.clone(),
                source: source(entry)?,
            })
        };
        let options = alternatives
            .iter()
            .map(|entry| option_for(entry))
            .collect::<Result<Vec<_>, _>>()?;
        let inputs = entries
            .iter()
            .map(|entry| option_for(entry))
            .collect::<Result<Vec<_>, _>>()?;
        let decision = MergeConflict {
            key: key.to_owned(),
            options: options.clone(),
            original: original_source,
            inputs: Some(inputs),
        };
        if alternatives.len() > 1 {
            self.conflicts.push(decision.clone());
        }
        self.decisions.push(decision);

        let Some(choice) = self.choices.and_then(|values| values.get(key)) else {
            return Ok(alternatives[0].clone());
        };
        let chosen = options
            .iter()
            .position(|option| option.id == choice.option)
            .ok_or_else(|| MergePlannerError::Message(format!("Unknown merge choice: {key}")))?;
        if choice.edited_source.is_none() {
            return Ok(alternatives[chosen].clone());
        }

        let mut parsed =
            Parser::parse_source(choice.edited_source.as_deref().unwrap_or_default(), false)
                .map_err(|error| MergePlannerError::Message(error.to_string()))?;
        if parsed.len() != 1
            || std::mem::discriminant(&parsed[0])
                != std::mem::discriminant(&alternatives[chosen].item)
            || item_key(&parsed[0]).map_err(MergePlannerError::Message)?
                != item_key(&alternatives[chosen].item).map_err(MergePlannerError::Message)?
            || match (&parsed[0], &alternatives[chosen].item) {
                (Item::FunctionItem(new), Item::FunctionItem(old)) => {
                    new.annotation != old.annotation
                }
                _ => false,
            }
        {
            return Err(MergePlannerError::Message(format!(
                "An edited choice must preserve its declaration identity and annotation: {key}"
            )));
        }

        // Recovered source omits compiled specifiers for wrappers/replacements.
        if let (Item::FunctionItem(edited), Item::FunctionItem(previous)) =
            (&mut parsed[0], &alternatives[chosen].item)
        {
            if matches!(
                edited.annotation.as_ref().map(|value| value.kind),
                Some(AnnotationKind::WrapMethod | AnnotationKind::ReplaceMethod)
            ) {
                edited.specifiers = previous.specifiers.clone();
                edited.compiled_flags = previous.compiled_flags;
            }
        }
        keep_metadata(&mut parsed[0], &alternatives[chosen].item);
        let mut result = alternatives[chosen].clone();
        result.item = parsed.remove(0);
        Ok(result)
    }

    fn merge_members<F>(
        &mut self,
        group_key: &str,
        label: &str,
        values: Vec<Origin>,
        originals: Vec<Item>,
        name: F,
        original_path: &str,
    ) -> Result<Vec<Origin>, MergePlannerError>
    where
        F: Fn(&Item) -> String,
    {
        let mut grouped: Vec<(String, Vec<Origin>)> = Vec::new();
        let mut positions = HashMap::<String, usize>::new();
        for value in values {
            let member = name(&value.item);
            let index = *positions.entry(member.clone()).or_insert_with(|| {
                let index = grouped.len();
                grouped.push((member.clone(), Vec::new()));
                index
            });
            grouped[index].1.push(value);
        }
        let original_by_name: HashMap<String, Item> = originals
            .into_iter()
            .map(|item| (name(&item), item))
            .collect();
        let mut result = Vec::new();
        for (member, options) in grouped {
            let previous = original_by_name.get(&member).cloned().map(|item| Origin {
                owner: "Vanilla".into(),
                path: original_path.into(),
                item,
                ordinal: 0,
            });
            result.push(self.choose(
                &format!("{group_key}/{label}:{member}"),
                &options,
                previous.as_ref(),
            )?);
        }
        Ok(result)
    }
}

/// Resolve external compiled modules that must be passed as compiler
/// references, including the transitive signature dependencies of each one.
pub fn reference_mods(
    plan: &MergePlan,
    modules: &[MergeModule],
    vanilla: &[SourceFile],
) -> Result<Vec<String>, MergePlannerError> {
    let catalog = DeclarationCatalog::new(vanilla, modules).map_err(MergePlannerError::Message)?;
    let original: HashSet<String> = vanilla
        .iter()
        .flat_map(|file| file.items.iter())
        .flat_map(declaration_catalog::declares)
        .collect();
    let owned: HashSet<String> = plan
        .files
        .iter()
        .flat_map(|file| file.items.iter())
        .flat_map(declaration_catalog::defines)
        .collect();
    let mut needed = VecDeque::<String>::new();
    for file in plan.files.iter().filter(|file| file.compile) {
        for item in &file.items {
            needed.extend(catalog.uses(item).map_err(MergePlannerError::Message)?);
        }
    }
    let mut references = HashSet::<String>::new();
    for edge in &plan.external_edges {
        if edge.consumer.contains(':')
            && modules.iter().any(|module| {
                eq_ignore_case(&module.name, &edge.provider)
                    && !plan
                        .included_mods
                        .iter()
                        .any(|name| eq_ignore_case(name, &module.name))
            })
        {
            references.insert(fold_case(&edge.provider));
        }
    }
    for module in modules
        .iter()
        .filter(|module| references.contains(&fold_case(&module.name)))
    {
        for item in module.files.iter().flat_map(|file| file.items.iter()) {
            needed.extend(
                catalog
                    .signature_uses(item)
                    .map_err(MergePlannerError::Message)?,
            );
        }
    }
    let mut visited = HashSet::<String>::new();
    while let Some(symbol) = needed.pop_front() {
        if !visited.insert(symbol.clone()) || original.contains(&symbol) || owned.contains(&symbol)
        {
            continue;
        }
        for provider in catalog.providers(&symbol) {
            if references.insert(fold_case(&provider.name)) {
                for item in provider.files.iter().flat_map(|file| file.items.iter()) {
                    needed.extend(
                        catalog
                            .signature_uses(item)
                            .map_err(MergePlannerError::Message)?,
                    );
                }
            }
        }
    }
    Ok(modules
        .iter()
        .filter(|module| references.contains(&fold_case(&module.name)))
        .map(|module| module.name.clone())
        .collect())
}

/// Find loose output files whose declarations are required by compiled output,
/// then recursively include their signature/body dependencies.
pub fn loose_compilation_references(
    plan: &MergePlan,
    modules: &[MergeModule],
    vanilla: &[SourceFile],
) -> Result<Vec<PlannedFile>, MergePlannerError> {
    let merged_files: Vec<SourceFile> = plan
        .files
        .iter()
        .map(|file| SourceFile::new(file.path.clone(), file.items.clone()))
        .collect();
    let mut catalog_modules = modules.to_vec();
    catalog_modules.push(MergeModule::new("Merged source", merged_files));
    let catalog =
        DeclarationCatalog::new(vanilla, &catalog_modules).map_err(MergePlannerError::Message)?;
    let mut needed = HashSet::<String>::new();
    let mut queue = VecDeque::<String>::new();
    for file in plan.files.iter().filter(|file| file.compile) {
        for item in &file.items {
            for dependency in catalog
                .phase_dependencies(item)
                .map_err(MergePlannerError::Message)?
            {
                if needed.insert(dependency.clone()) {
                    queue.push_back(dependency);
                }
            }
        }
    }
    let remaining: Vec<&PlannedFile> = plan.files.iter().filter(|file| !file.compile).collect();
    let mut selected_paths = HashSet::<String>::new();
    while let Some(symbol) = queue.pop_front() {
        for file in &remaining {
            let path_key = fold_case(&file.path);
            if selected_paths.contains(&path_key) {
                continue;
            }
            let provides = file
                .items
                .iter()
                .flat_map(declaration_catalog::declares)
                .any(|value| value == symbol);
            if !provides {
                continue;
            }
            selected_paths.insert(path_key);
            for item in &file.items {
                for dependency in catalog
                    .phase_dependencies(item)
                    .map_err(MergePlannerError::Message)?
                {
                    if needed.insert(dependency.clone()) {
                        queue.push_back(dependency);
                    }
                }
            }
        }
    }
    Ok(plan
        .files
        .iter()
        .filter(|file| selected_paths.contains(&fold_case(&file.path)))
        .cloned()
        .collect())
}

pub struct MergePlanner;

impl MergePlanner {
    /// Build a deterministic merge plan from selected modules. Loose callers
    /// of newly compiled declarations are included and the plan is rebuilt until
    /// the dependency closure reaches a fixed point.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        modules: &[MergeModule],
        selected: &[String],
        vanilla: &[SourceFile],
        choices: Option<&HashMap<String, MergeChoice>>,
        wrapper_order: Option<&[String]>,
        body_comparisons: Option<&HashMap<(String, String), MergeBodyComparison>>,
        file_overrides: Option<&HashMap<String, PlannedFile>>,
    ) -> Result<MergePlan, MergePlannerError> {
        Self::create_scoped(
            modules,
            selected,
            vanilla,
            choices,
            wrapper_order,
            body_comparisons,
            file_overrides,
            HashMap::new(),
            Vec::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_scoped(
        modules: &[MergeModule],
        selected: &[String],
        vanilla: &[SourceFile],
        choices: Option<&HashMap<String, MergeChoice>>,
        wrapper_order: Option<&[String]>,
        body_comparisons: Option<&HashMap<(String, String), MergeBodyComparison>>,
        file_overrides: Option<&HashMap<String, PlannedFile>>,
        mut loose_paths: HashMap<String, HashSet<String>>,
        mut loose_order: Vec<String>,
    ) -> Result<MergePlan, MergePlannerError> {
        if selected.is_empty() {
            return Err(MergePlannerError::Message(
                "Select at least one conventional mod.".into(),
            ));
        }

        let mut module_names = HashSet::new();
        for module in modules {
            if !insert_ignore_case(&mut module_names, module.name.clone()) {
                return Err(MergePlannerError::Message(
                    "Mod identities must be unique.".into(),
                ));
            }
        }
        if selected.iter().any(|name| {
            !modules
                .iter()
                .any(|module| eq_ignore_case(&module.name, name) && !module.is_mod_io)
        }) {
            return Err(MergePlannerError::Message(
                "Mod.io sources cannot be merged.".into(),
            ));
        }

        let mut selected_names = Vec::new();
        for module in modules {
            if selected
                .iter()
                .any(|name| eq_ignore_case(name, &module.name))
            {
                selected_names.push(module.name.clone());
            }
        }

        let vanilla: Vec<SourceFile> = vanilla.iter().map(expand_fields).collect();
        let expanded_modules: Vec<MergeModule> = modules
            .iter()
            .cloned()
            .map(|mut module| {
                module.files = module.files.iter().map(expand_fields).collect();
                module
            })
            .collect();
        let mut ordered_modules = expanded_modules.clone();
        ordered_modules.sort_by_key(|module| module.order);
        let selected_set: HashSet<String> =
            selected_names.iter().map(|name| fold_case(name)).collect();
        let normalized_overrides: Option<HashMap<String, PlannedFile>> =
            if let Some(values) = file_overrides {
                let mut entries: Vec<&PlannedFile> = values.values().collect();
                entries.sort_by(|left, right| ordinal_ignore_case_cmp(&left.path, &right.path));
                let mut normalized = HashMap::new();
                for file in entries {
                    let key = fold_case(&file.path);
                    if normalized.contains_key(&key) {
                        return Err(MergePlannerError::Message(format!(
                            "Duplicate merge output path: {}",
                            file.path
                        )));
                    }
                    let expanded =
                        expand_fields(&SourceFile::new(file.path.clone(), file.items.clone()));
                    normalized.insert(
                        key,
                        PlannedFile {
                            path: file.path.clone(),
                            items: expanded.items,
                            compile: file.compile,
                            owners: file.owners.clone(),
                        },
                    );
                }
                Some(normalized)
            } else {
                None
            };
        let mut catalog_modules = expanded_modules.clone();
        if let Some(overrides) = &normalized_overrides {
            let mut files: Vec<&PlannedFile> = overrides.values().collect();
            files.sort_by(|left, right| ordinal_ignore_case_cmp(&left.path, &right.path));
            catalog_modules.push(MergeModule::new(
                "Merged source",
                files
                    .into_iter()
                    .map(|file| SourceFile::new(file.path.clone(), file.items.clone()))
                    .collect(),
            ));
        }

        let catalog = DeclarationCatalog::new(&vanilla, &catalog_modules)
            .map_err(MergePlannerError::Message)?;
        let vanilla_definitions: HashSet<String> = vanilla
            .iter()
            .flat_map(|file| file.items.iter())
            .flat_map(declaration_catalog::declares)
            .collect();

        let mut baseline = HashMap::<String, Origin>::new();
        for file in &vanilla {
            for (ordinal, item) in file.items.iter().enumerate() {
                let key = item_key(item).map_err(MergePlannerError::Message)?;
                baseline.entry(key).or_insert_with(|| Origin {
                    owner: "Vanilla".into(),
                    path: file.path.clone(),
                    item: item.clone(),
                    ordinal,
                });
            }
        }

        let mut all = Vec::new();
        for module in &ordered_modules {
            for file in &module.files {
                for (ordinal, item) in file.items.iter().enumerate() {
                    all.push(Origin {
                        owner: module.name.clone(),
                        path: file.path.clone(),
                        item: item.clone(),
                        ordinal,
                    });
                }
            }
        }

        // Related loose files participate when they replace a vanilla path or
        // provide a declaration already affected by the selected modules. On
        // recursive replanning, retain the caller files already pulled in.
        let mut included_set = selected_set.clone();
        let mut included_names = selected_names.clone();
        for mod_name in &loose_order {
            if let Some(module) = expanded_modules
                .iter()
                .find(|module| eq_ignore_case(&module.name, mod_name))
            {
                included_set.insert(fold_case(&module.name));
                if !included_names
                    .iter()
                    .any(|name| eq_ignore_case(name, &module.name))
                {
                    included_names.push(module.name.clone());
                }
            }
        }
        let mut related_notices = Vec::<MergeNotice>::new();
        let mut affected_paths = HashSet::<String>::new();
        let mut affected_definitions = HashSet::<String>::new();
        let mut loose_definitions = HashMap::<String, Vec<String>>::new();
        for origin in &all {
            let path_key = format!(
                "{}\0{}",
                fold_case(&origin.owner),
                fold_case(&normalize_path(&origin.path))
            );
            let values = loose_definitions.entry(path_key).or_default();
            values.extend(
                declaration_catalog::defines(&origin.item)
                    .into_iter()
                    .filter(|symbol| !vanilla_definitions.contains(symbol)),
            );
        }
        let mut pending: VecDeque<String> = included_names.iter().cloned().collect();
        while let Some(mod_name) = pending.pop_front() {
            for origin in all.iter().filter(|origin| {
                eq_ignore_case(&origin.owner, &mod_name)
                    && is_participating(&selected_set, &loose_paths, &origin.owner, &origin.path)
            }) {
                let key = item_key(&origin.item).map_err(MergePlannerError::Message)?;
                if let Some(previous) = baseline.get(&key) {
                    affected_paths.insert(fold_case(&normalize_path(&previous.path)));
                }
                affected_definitions.extend(
                    declaration_catalog::defines(&origin.item)
                        .into_iter()
                        .filter(|symbol| !vanilla_definitions.contains(symbol)),
                );
            }
            for module in expanded_modules.iter().filter(|module| {
                !module.is_blob && !selected_set.contains(&fold_case(&module.name))
            }) {
                let mut candidate_paths = Vec::<String>::new();
                for file in &module.files {
                    if !candidate_paths
                        .iter()
                        .any(|path| eq_ignore_case(path, &file.path))
                    {
                        candidate_paths.push(file.path.clone());
                    }
                }
                for path in module.unparsed_paths.as_deref().unwrap_or_default() {
                    if !candidate_paths
                        .iter()
                        .any(|value| eq_ignore_case(value, path))
                    {
                        candidate_paths.push(path.clone());
                    }
                }
                for path in candidate_paths {
                    if is_participating(&selected_set, &loose_paths, &module.name, &path) {
                        continue;
                    }
                    let normalized = fold_case(&normalize_path(&path));
                    let same_path = affected_paths.contains(&normalized);
                    let definitions_key = format!("{}\0{}", fold_case(&module.name), normalized);
                    let provides_affected =
                        loose_definitions
                            .get(&definitions_key)
                            .is_some_and(|values| {
                                values
                                    .iter()
                                    .any(|symbol| affected_definitions.contains(symbol))
                            });
                    if !same_path && !provides_affected {
                        continue;
                    }
                    if module.is_mod_io {
                        return Err(MergePlannerError::Message(format!(
                            "A required traditional edit belongs to read-only mod.io source: {}",
                            module.name
                        )));
                    }
                    let inserted = loose_paths
                        .entry(fold_case(&module.name))
                        .or_default()
                        .insert(normalized.clone());
                    if inserted {
                        if included_set.insert(fold_case(&module.name)) {
                            included_names.push(module.name.clone());
                            loose_order.push(module.name.clone());
                        }
                        if !pending
                            .iter()
                            .any(|value| eq_ignore_case(value, &module.name))
                        {
                            pending.push_back(module.name.clone());
                        }
                        related_notices.push(MergeNotice {
                            code: "RelatedLooseFile".into(),
                            subject: module.name.clone(),
                            mods: vec![module.name.clone()],
                        });
                    }
                }
            }
        }
        for module in expanded_modules
            .iter()
            .filter(|module| included_set.contains(&fold_case(&module.name)))
        {
            let Some(unparsed_files) = module.unparsed_files.as_deref() else {
                continue;
            };
            let errors: Vec<&str> = unparsed_files
                .iter()
                .enumerate()
                .filter_map(|(index, file)| {
                    let path = module
                        .unparsed_paths
                        .as_deref()
                        .and_then(|paths| paths.get(index));
                    if selected_set.contains(&fold_case(&module.name))
                        || path.is_none()
                        || path.is_some_and(|path| {
                            is_participating(&selected_set, &loose_paths, &module.name, path)
                        })
                    {
                        Some(file.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            if !errors.is_empty() {
                return Err(MergePlannerError::Message(format!(
                    "Participating source could not be fully parsed: {}\n{}",
                    module.name,
                    errors.join("\n")
                )));
            }
        }

        let mut state = PlannerState::new(choices, body_comparisons);
        let mut groups: Vec<(String, Vec<Origin>)> = Vec::new();
        let mut group_positions = HashMap::<String, usize>::new();
        for origin in all.iter().filter(|origin| {
            is_participating(&selected_set, &loose_paths, &origin.owner, &origin.path)
        }) {
            let key = item_key(&origin.item).map_err(MergePlannerError::Message)?;
            let index = *group_positions.entry(key.clone()).or_insert_with(|| {
                let index = groups.len();
                groups.push((key.clone(), Vec::new()));
                index
            });
            groups[index].1.push(origin.clone());
        }

        let mut fragments = Vec::<Part>::new();
        for (group_key, mut entries) in groups {
            let original = baseline.get(&group_key).cloned();
            match entries.first().map(|entry| &entry.item) {
                Some(Item::ClassItem(_)) => {
                    let base_class = original.as_ref().and_then(|origin| match &origin.item {
                        Item::ClassItem(class) => Some(class.clone()),
                        _ => None,
                    });
                    if let Some(base) = &base_class {
                        if base.is_import {
                            for entry in &mut entries {
                                if let Item::ClassItem(class) = &mut entry.item {
                                    if class.is_import && class.parent.is_none() {
                                        *class = with_native_parent(class, base.parent.clone());
                                    }
                                }
                            }
                        }
                    }
                    let headers: Vec<Origin> = entries
                        .iter()
                        .map(|entry| {
                            let Item::ClassItem(class) = &entry.item else {
                                unreachable!()
                            };
                            let header = copy_class(class, Vec::new(), Vec::new(), Vec::new());
                            let mut value = entry.clone();
                            value.item = Item::ClassItem(header);
                            value
                        })
                        .collect();
                    let old_header = base_class.as_ref().map(|class| {
                        let header = copy_class(class, Vec::new(), Vec::new(), Vec::new());
                        Origin {
                            owner: "Vanilla".into(),
                            path: original
                                .as_ref()
                                .map(|value| value.path.clone())
                                .unwrap_or_default(),
                            item: Item::ClassItem(header),
                            ordinal: 0,
                        }
                    });
                    let selected_header = state.choose(
                        &format!("{group_key}/header"),
                        &headers,
                        old_header.as_ref(),
                    )?;
                    let Item::ClassItem(mut merged) = selected_header.item else {
                        unreachable!()
                    };
                    merged.fields.clear();
                    merged.methods.clear();
                    merged.defaults.clear();
                    merged.hints.clear();
                    merged.binary_defaults.clear();
                    merged.requires_binary_defaults = false;

                    let mut field_values = Vec::new();
                    let mut method_values = Vec::new();
                    for entry in &entries {
                        let Item::ClassItem(class) = &entry.item else {
                            continue;
                        };
                        for field in &class.fields {
                            for name in &field.names {
                                let mut value = entry.clone();
                                value.item = Item::FieldItem(single_field(field, name));
                                field_values.push(value);
                            }
                        }
                        for method in &class.methods {
                            let mut value = entry.clone();
                            value.item = Item::FunctionItem(method.clone());
                            method_values.push(value);
                        }
                    }
                    let original_fields = base_class
                        .as_ref()
                        .map(|class| {
                            class
                                .fields
                                .iter()
                                .flat_map(|field| {
                                    field
                                        .names
                                        .iter()
                                        .map(|name| Item::FieldItem(single_field(field, name)))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let original_methods = base_class
                        .as_ref()
                        .map(|class| {
                            class
                                .methods
                                .iter()
                                .cloned()
                                .map(Item::FunctionItem)
                                .collect()
                        })
                        .unwrap_or_default();
                    let merged_fields = state.merge_members(
                        &group_key,
                        "field",
                        field_values,
                        original_fields,
                        |item| match item {
                            Item::FieldItem(field) => {
                                field.names.first().cloned().unwrap_or_default()
                            }
                            _ => String::new(),
                        },
                        original
                            .as_ref()
                            .map(|value| value.path.as_str())
                            .unwrap_or_default(),
                    )?;
                    merged.fields = merged_fields
                        .into_iter()
                        .filter_map(|origin| match origin.item {
                            Item::FieldItem(field) => Some(field),
                            _ => None,
                        })
                        .collect();
                    let merged_methods = state.merge_members(
                        &group_key,
                        "method",
                        method_values,
                        original_methods,
                        |item| match item {
                            Item::FunctionItem(function) => function.name.clone(),
                            _ => String::new(),
                        },
                        original
                            .as_ref()
                            .map(|value| value.path.as_str())
                            .unwrap_or_default(),
                    )?;
                    merged.methods = merged_methods
                        .into_iter()
                        .filter_map(|origin| match origin.item {
                            Item::FunctionItem(function) => Some(function),
                            _ => None,
                        })
                        .collect();

                    merged.defaults = merge_class_defaults(
                        &mut state,
                        &group_key,
                        &entries,
                        base_class.as_ref(),
                        &merged.name,
                        original
                            .as_ref()
                            .map(|value| value.path.as_str())
                            .unwrap_or_default(),
                    )?;
                    merged.hints = merge_class_hints(
                        &mut state,
                        &group_key,
                        &entries,
                        base_class.as_ref(),
                        &merged.name,
                        original
                            .as_ref()
                            .map(|value| value.path.as_str())
                            .unwrap_or_default(),
                    )?;

                    let mut binary_defaults = Vec::<ScriptDefault>::new();
                    for entry in &entries {
                        if let Item::ClassItem(class) = &entry.item {
                            for value in &class.binary_defaults {
                                if let Some(previous) = binary_defaults
                                    .iter()
                                    .find(|candidate| candidate.property == value.property)
                                {
                                    if previous != value {
                                        return Err(MergePlannerError::Message(format!(
                                            "These mods give {}.{} different starting values. Use compatible versions of these mods; this merge cannot combine both values.",
                                            merged.name, value.property
                                        )));
                                    }
                                } else {
                                    binary_defaults.push(value.clone());
                                }
                            }
                        }
                    }
                    merged.binary_defaults = binary_defaults;
                    merged.requires_binary_defaults = entries.iter().any(|entry| {
                        matches!(&entry.item,
                        Item::ClassItem(class) if class.requires_binary_defaults)
                    });
                    fragments.push(Part {
                        id: group_key,
                        item: Item::ClassItem(merged),
                        owners: distinct_case_insensitive(
                            entries.iter().map(|entry| entry.owner.clone()),
                        ),
                        vanilla_path: original.map(|value| value.path),
                        source_owner: None,
                    });
                }
                Some(Item::EnumItem(_)) => {
                    let old = original.as_ref().and_then(|origin| match &origin.item {
                        Item::EnumItem(value) => Some(value.clone()),
                        _ => None,
                    });
                    let mut names = Vec::<String>::new();
                    if let Some(old) = &old {
                        names.extend(old.members.iter().map(|member| member.0.clone()));
                    }
                    for entry in &entries {
                        if let Item::EnumItem(value) = &entry.item {
                            for (name, _) in &value.members {
                                if !names.contains(name) {
                                    names.push(name.clone());
                                }
                            }
                        }
                    }
                    let mut members = Vec::new();
                    for name in names {
                        let mut options = Vec::new();
                        for entry in &entries {
                            if let Item::EnumItem(value) = &entry.item {
                                if let Some(member) =
                                    value.members.iter().find(|member| member.0 == name)
                                {
                                    let mut option = entry.clone();
                                    option.item = Item::EnumItem(EnumDecl {
                                        name: value.name.clone(),
                                        members: vec![member.clone()],
                                        lines: Vec::new(),
                                    });
                                    options.push(option);
                                }
                            }
                        }
                        let previous = old
                            .as_ref()
                            .and_then(|value| value.members.iter().find(|member| member.0 == name))
                            .map(|member| Origin {
                                owner: "Vanilla".into(),
                                path: original
                                    .as_ref()
                                    .map(|value| value.path.clone())
                                    .unwrap_or_default(),
                                item: Item::EnumItem(EnumDecl {
                                    name: old.as_ref().unwrap().name.clone(),
                                    members: vec![member.clone()],
                                    lines: Vec::new(),
                                }),
                                ordinal: 0,
                            });
                        let chosen = if options.is_empty() {
                            previous.clone().ok_or_else(|| {
                                MergePlannerError::Message(format!(
                                    "Enum member disappeared during merge: {name}"
                                ))
                            })?
                        } else {
                            state.choose(
                                &format!("{group_key}/{name}"),
                                &options,
                                previous.as_ref(),
                            )?
                        };
                        if let Item::EnumItem(value) = chosen.item {
                            members.push(value.members[0].clone());
                        }
                    }
                    let enum_name = entries
                        .iter()
                        .find_map(|entry| match &entry.item {
                            Item::EnumItem(value) => Some(value.name.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    fragments.push(Part {
                        id: group_key,
                        item: Item::EnumItem(EnumDecl {
                            name: enum_name,
                            members,
                            lines: Vec::new(),
                        }),
                        owners: distinct_case_insensitive(
                            entries.iter().map(|entry| entry.owner.clone()),
                        ),
                        vanilla_path: original.map(|value| value.path),
                        source_owner: None,
                    });
                }
                Some(Item::FunctionItem(function))
                    if function.annotation.as_ref().map(|value| value.kind)
                        == Some(AnnotationKind::WrapMethod) =>
                {
                    let mut default_order = entries;
                    default_order.sort_by(|left, right| {
                        let left_module = ordered_modules
                            .iter()
                            .find(|module| eq_ignore_case(&module.name, &left.owner));
                        let right_module = ordered_modules
                            .iter()
                            .find(|module| eq_ignore_case(&module.name, &right.owner));
                        let left_blob = left_module.is_some_and(|module| module.is_blob);
                        let right_blob = right_module.is_some_and(|module| module.is_blob);
                        left_blob
                            .cmp(&right_blob)
                            .then_with(|| {
                                if left_blob && right_blob {
                                    right_module
                                        .map(|module| module.order)
                                        .unwrap_or_default()
                                        .cmp(
                                            &left_module
                                                .map(|module| module.order)
                                                .unwrap_or_default(),
                                        )
                                } else {
                                    std::cmp::Ordering::Equal
                                }
                            })
                            .then_with(|| {
                                if left_blob || right_blob {
                                    std::cmp::Ordering::Equal
                                } else {
                                    ordinal_ignore_case_cmp(
                                        &left.path.replace('\\', "/"),
                                        &right.path.replace('\\', "/"),
                                    )
                                }
                            })
                            .then_with(|| left.ordinal.cmp(&right.ordinal))
                    });
                    let wrapper_id = |entry: &Origin| {
                        format!(
                            "{group_key}/{}/{}/{}",
                            entry.owner, entry.path, entry.ordinal
                        )
                    };
                    if let Some(order) = wrapper_order {
                        let mut rank = HashMap::new();
                        for (index, id) in order.iter().enumerate() {
                            rank.entry(id.clone()).or_insert(index);
                        }
                        default_order.sort_by_key(|entry| {
                            rank.get(&wrapper_id(entry)).copied().unwrap_or(usize::MAX)
                        });
                    }
                    for entry in default_order {
                        fragments.push(Part {
                            id: wrapper_id(&entry),
                            item: entry.item,
                            owners: vec![entry.owner],
                            vanilla_path: None,
                            source_owner: None,
                        });
                    }
                }
                Some(_) => {
                    let chosen = state.choose(&group_key, &entries, original.as_ref())?;
                    fragments.push(Part {
                        id: group_key,
                        item: chosen.item,
                        owners: distinct_case_insensitive(
                            entries.iter().map(|entry| entry.owner.clone()),
                        ),
                        vanilla_path: original.map(|value| value.path),
                        source_owner: Some(chosen.owner),
                    });
                }
                None => {}
            }
        }

        let mut compilation = HashSet::<String>::new();
        let mut notices = related_notices;
        let mut external_edges = Vec::<MergeEdge>::new();
        let mut definitions = HashMap::<String, Vec<usize>>::new();
        for (index, part) in fragments.iter().enumerate() {
            for symbol in declaration_catalog::defines(&part.item) {
                definitions.entry(symbol).or_default().push(index);
            }
        }
        let dependencies = |item: &Item| -> Result<Vec<String>, MergePlannerError> {
            let mut values = catalog
                .phase_dependencies(item)
                .map_err(MergePlannerError::Message)?;
            values.retain(|symbol| {
                !vanilla_definitions.contains(symbol)
                    || matches!(item, Item::FunctionItem(function)
                        if function.annotation.as_ref().map(|annotation| annotation.kind) == Some(AnnotationKind::WrapMethod)
                        && symbol == &format!("function:{}{}{}", function.annotation.as_ref().and_then(|annotation| annotation.class.as_deref()).unwrap_or(""),
                            if function.annotation.as_ref().and_then(|annotation| annotation.class.as_deref()).unwrap_or("").is_empty() { "" } else { "." }, function.name))
            });
            Ok(values)
        };

        for (index, part) in fragments.iter().enumerate() {
            if needs_binary_defaults(&part.item) {
                compilation.insert(part.id.clone());
                notices.push(MergeNotice {
                    code: "BinaryDefaults".into(),
                    subject: part.id.clone(),
                    mods: part.owners.clone(),
                });
            }
            if needs_compiled_event(&part.item) {
                compilation.insert(part.id.clone());
                notices.push(MergeNotice {
                    code: "AddedEvent".into(),
                    subject: part.id.clone(),
                    mods: part.owners.clone(),
                });
            }
            if catalog.wraps_native(&part.item) {
                compilation.insert(part.id.clone());
                notices.push(MergeNotice {
                    code: "NativeBinding".into(),
                    subject: part.id.clone(),
                    mods: part.owners.clone(),
                });
            }
            for symbol in dependencies(&part.item)? {
                let providers = catalog.providers(&symbol);
                let has_local_type =
                    symbol.starts_with("type:") && definitions.contains_key(&symbol);
                if has_local_type {
                    continue;
                }
                for provider in providers.into_iter().filter(|module| {
                    module.is_blob && !included_set.contains(&fold_case(&module.name))
                }) {
                    compilation.insert(part.id.clone());
                    external_edges.push(MergeEdge {
                        consumer: part.id.clone(),
                        provider: provider.name.clone(),
                        symbol: symbol.clone(),
                    });
                }
            }
            let _ = index;
        }

        // An external compiled module may link against a declaration being
        // replaced by the merge; that declaration must remain compiled.
        for consumer in expanded_modules
            .iter()
            .filter(|module| module.is_blob && !included_set.contains(&fold_case(&module.name)))
        {
            let mut used = Vec::new();
            let mut seen_used = HashSet::new();
            for item in consumer.files.iter().flat_map(|file| file.items.iter()) {
                for symbol in catalog.uses(item).map_err(MergePlannerError::Message)? {
                    if seen_used.insert(symbol.clone()) {
                        used.push(symbol);
                    }
                }
            }
            for symbol in consumer.linked_symbols.clone().unwrap_or_default() {
                if seen_used.insert(symbol.clone()) {
                    used.push(symbol);
                }
            }
            for symbol in used {
                let targets = if let Some(method) = symbol.strip_prefix("method:") {
                    consumer
                        .linked_symbols
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|key| key.strip_prefix("owner:"))
                        .map(|owner| catalog.resolve_method(owner, method))
                        .collect::<Vec<_>>()
                } else {
                    vec![symbol.clone()]
                };
                for target in targets {
                    if vanilla_definitions.contains(&target) {
                        continue;
                    }
                    if let Some(indices) = definitions.get(&target) {
                        for index in indices {
                            let provider = &fragments[*index];
                            compilation.insert(provider.id.clone());
                            external_edges.push(MergeEdge {
                                consumer: consumer.name.clone(),
                                provider: provider.id.clone(),
                                symbol: target.clone(),
                            });
                        }
                    }
                }
            }
        }

        // If a declaration must compile, callers of it must compile too.
        let mut dependents = HashMap::<String, HashSet<String>>::new();
        for part in &fragments {
            for symbol in dependencies(&part.item)? {
                if let Some(providers) = definitions.get(&symbol) {
                    for provider in providers {
                        let provider_id = &fragments[*provider].id;
                        if provider_id != &part.id {
                            dependents
                                .entry(provider_id.clone())
                                .or_default()
                                .insert(part.id.clone());
                        }
                    }
                }
            }
        }
        let mut queue: VecDeque<String> = compilation.iter().cloned().collect();
        while let Some(provider) = queue.pop_front() {
            if let Some(consumers) = dependents.get(&provider) {
                for consumer in consumers {
                    if compilation.insert(consumer.clone()) {
                        queue.push_back(consumer.clone());
                    }
                }
            }
        }

        let mut output = Vec::<PlannedFile>::new();
        let mut local_owners = HashMap::<String, String>::new();
        let mut vanilla_paths = HashSet::<String>::new();
        for part in &fragments {
            let compile = compilation.contains(&part.id);
            if let Some(path) = &part.vanilla_path {
                let normalized = fold_case(path);
                if !vanilla_paths.insert(normalized) {
                    continue;
                }
                let replacements: Vec<&Part> = fragments
                    .iter()
                    .filter(|candidate| {
                        candidate
                            .vanilla_path
                            .as_ref()
                            .is_some_and(|value| eq_ignore_case(value, path))
                    })
                    .collect();
                let binary: Vec<&Part> = replacements
                    .iter()
                    .copied()
                    .filter(|value| compilation.contains(&value.id))
                    .collect();
                if !binary.is_empty() {
                    output.push(PlannedFile {
                        path: path.clone(),
                        items: binary.iter().map(|value| value.item.clone()).collect(),
                        compile: true,
                        owners: distinct_case_insensitive(
                            binary.iter().flat_map(|value| value.owners.iter().cloned()),
                        ),
                    });
                }
                let loose: Vec<&Part> = replacements
                    .iter()
                    .copied()
                    .filter(|value| !compilation.contains(&value.id))
                    .collect();
                if !loose.is_empty() {
                    output.push(PlannedFile {
                        path: path.clone(),
                        items: loose.iter().map(|value| value.item.clone()).collect(),
                        compile: false,
                        owners: distinct_case_insensitive(
                            loose.iter().flat_map(|value| value.owners.iter().cloned()),
                        ),
                    });
                }
            } else {
                let path = local_path(&part.id, &part.item, output.len());
                output.push(PlannedFile {
                    path: path.clone(),
                    items: vec![part.item.clone()],
                    compile,
                    owners: part.owners.clone(),
                });
                local_owners.insert(
                    path,
                    part.source_owner
                        .clone()
                        .unwrap_or_else(|| part.owners.first().cloned().unwrap_or_default()),
                );
            }
        }
        output = combine_recovered_files(output, &local_owners);

        if let Some(overrides) = &normalized_overrides {
            let mut override_entries: Vec<_> = overrides.values().collect();
            override_entries
                .sort_by(|left, right| ordinal_ignore_case_cmp(&left.path, &right.path));
            for replacement in override_entries {
                if let Some(index) = output
                    .iter()
                    .position(|file| eq_ignore_case(&file.path, &replacement.path))
                {
                    let mut adjusted = replacement.clone();
                    for item in &mut adjusted.items {
                        if let Some(original) = output[index]
                            .items
                            .iter()
                            .find(|old| item_key(old).ok() == item_key(item).ok())
                        {
                            keep_metadata(item, original);
                        }
                    }
                    adjusted.compile |= output[index].compile;
                    output[index] = adjusted;
                } else {
                    output.push(replacement.clone());
                }
            }
        }

        // Compiling a complete file can pull additional declarations into the
        // blob. Propagate that decision through reverse source dependencies.
        for file in &mut output {
            if normalized_overrides
                .as_ref()
                .is_some_and(|overrides| overrides.contains_key(&fold_case(&file.path)))
            {
                if file.items.iter().any(|item| {
                    needs_binary_defaults(item)
                        || needs_compiled_event(item)
                        || catalog.wraps_native(item)
                }) {
                    file.compile = true;
                }
                for item in &file.items {
                    for symbol in dependencies(item)? {
                        let has_local_type =
                            symbol.starts_with("type:") && definitions.contains_key(&symbol);
                        if has_local_type {
                            continue;
                        }
                        for provider in catalog.providers(&symbol).into_iter().filter(|module| {
                            module.is_blob && !included_set.contains(&fold_case(&module.name))
                        }) {
                            file.compile = true;
                            external_edges.push(MergeEdge {
                                consumer: format!("file:{}", file.path),
                                provider: provider.name.clone(),
                                symbol: symbol.clone(),
                            });
                        }
                    }
                }
            }
        }
        let mut binary_definitions: HashSet<String> = output
            .iter()
            .filter(|file| file.compile)
            .flat_map(|file| file.items.iter())
            .flat_map(declaration_catalog::defines)
            .collect();
        let mut reverse = HashMap::<String, HashSet<usize>>::new();
        for (index, file) in output.iter().enumerate() {
            for item in &file.items {
                for symbol in dependencies(item)? {
                    reverse.entry(symbol).or_default().insert(index);
                }
            }
        }
        let mut queue: VecDeque<String> = binary_definitions.iter().cloned().collect();
        while let Some(symbol) = queue.pop_front() {
            if let Some(consumers) = reverse.get(&symbol) {
                for index in consumers {
                    if !output[*index].compile {
                        output[*index].compile = true;
                        for item in &output[*index].items {
                            for added in declaration_catalog::defines(item) {
                                if binary_definitions.insert(added.clone()) {
                                    queue.push_back(added);
                                }
                            }
                        }
                    }
                }
            }
        }

        validate_enum_values(&expanded_modules, &included_set, &vanilla, &output)?;
        let wrappers: Vec<MergeWrapper> = fragments.iter().filter_map(|part| {
            if matches!(&part.item, Item::FunctionItem(function) if function.annotation.as_ref().map(|value| value.kind) == Some(AnnotationKind::WrapMethod)) {
                Some(MergeWrapper { id: part.id.clone(), target: item_key(&part.item).ok().and_then(|key| key.strip_prefix("wrap:").map(|value| value.to_owned())).unwrap_or_default(),
                    mod_name: part.owners.first().cloned().unwrap_or_default() })
            } else { None }
        }).collect();
        if output.iter().flat_map(|file| file.items.iter()).any(|item|
            matches!(item, Item::FunctionItem(function) if function.annotation.as_ref().map(|value| value.kind) == Some(AnnotationKind::WrapMethod))) {
            notices.push(MergeNotice { code: "WrapperOrder".into(), subject: String::new(), mods: included_names.clone() });
        }

        // Restore omitted vanilla declarations in loose output files.
        for file in &mut output {
            if file.compile
                || normalized_overrides
                    .as_ref()
                    .is_some_and(|overrides| overrides.contains_key(&fold_case(&file.path)))
            {
                continue;
            }
            if let Some(original) = vanilla
                .iter()
                .find(|candidate| eq_ignore_case(&candidate.path, &file.path))
            {
                let mut items = file.items.clone();
                for item in &mut items {
                    let key = item_key(item).map_err(MergePlannerError::Message)?;
                    if let Item::ClassItem(class) = item {
                        if let Some(Item::ClassItem(previous)) =
                            baseline.get(&key).map(|value| &value.item)
                        {
                            *class = complete_loose_class(class.clone(), previous);
                        }
                    }
                }
                file.items = fill_missing_items(&original.items, &items)?;
            }
        }

        // Loose consumers of newly compiled declarations must be included,
        // then the entire plan is rebuilt. Replanning is monotonic because each
        // pass adds at least one previously excluded source path.
        let mut expanded_callers = false;
        for module in expanded_modules
            .iter()
            .filter(|module| !module.is_blob && !selected_set.contains(&fold_case(&module.name)))
        {
            for file in &module.files {
                if is_participating(&selected_set, &loose_paths, &module.name, &file.path) {
                    continue;
                }
                let depends_on_compiled = file
                    .items
                    .iter()
                    .map(&dependencies)
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .flatten()
                    .any(|symbol| binary_definitions.contains(&symbol));
                if !depends_on_compiled {
                    continue;
                }
                if module.is_mod_io {
                    return Err(MergePlannerError::Message(format!(
                        "A read-only mod.io source would depend on the merged blob: {}",
                        module.name
                    )));
                }
                let module_key = fold_case(&module.name);
                let path_key = fold_case(&normalize_path(&file.path));
                let inserted = loose_paths
                    .entry(module_key.clone())
                    .or_default()
                    .insert(path_key);
                if inserted {
                    expanded_callers = true;
                    if included_set.insert(module_key) {
                        included_names.push(module.name.clone());
                        loose_order.push(module.name.clone());
                    }
                }
            }
        }
        if expanded_callers {
            return Self::create_scoped(
                modules,
                selected,
                &vanilla,
                choices,
                wrapper_order,
                body_comparisons,
                file_overrides,
                loose_paths,
                loose_order,
            );
        }

        // Unparsed loose sources can only be checked conservatively. If an
        // uninspected file may reference a newly compiled declaration, abort.
        let binary_names: HashSet<String> = binary_definitions
            .iter()
            .filter(|symbol| !vanilla_definitions.contains(*symbol))
            .map(|symbol| {
                symbol
                    .rsplit(|character| character == ':' || character == '.')
                    .next()
                    .unwrap_or(symbol)
                    .to_owned()
            })
            .collect();
        for module in expanded_modules.iter().filter(|module| {
            !module.is_blob
                && module
                    .unparsed_files
                    .as_ref()
                    .is_some_and(|files| !files.is_empty())
        }) {
            let inspected: HashSet<String> = module
                .inspected_unparsed_paths
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|path| fold_case(&normalize_path(path)))
                .collect();
            let unknown = module.unparsed_paths.as_ref().map_or(true, |paths| {
                paths
                    .iter()
                    .any(|path| !inspected.contains(&fold_case(&normalize_path(path))))
            });
            let inspected_dependency = module
                .files
                .iter()
                .filter(|file| inspected.contains(&fold_case(&normalize_path(&file.path))))
                .map(|file| {
                    file.items
                        .iter()
                        .map(&dependencies)
                        .collect::<Result<Vec<_>, _>>()
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .flatten()
                .any(|symbol| binary_definitions.contains(&symbol));
            let identifier_match = module.unparsed_identifiers.as_ref().map_or(true, |names| {
                names.iter().any(|name| binary_names.contains(name))
            });
            if inspected_dependency || (unknown && !binary_names.is_empty() && identifier_match) {
                return Err(MergePlannerError::Message(format!(
                    "A possible loose-script consumer could not be preserved: {}\n{}",
                    module.name,
                    module
                        .unparsed_files
                        .as_deref()
                        .unwrap_or_default()
                        .join("\n")
                )));
            }
            notices.push(MergeNotice {
                code: "UnparsedLooseSource".into(),
                subject: module.name.clone(),
                mods: vec![module.name.clone()],
            });
        }

        for mod_name in &loose_order {
            if let Some(module) = expanded_modules
                .iter()
                .find(|module| eq_ignore_case(&module.name, mod_name))
            {
                let compiled_consumer = output.iter().any(|file| {
                    file.compile && file.owners.iter().any(|owner| owner == &module.name)
                });
                notices.push(MergeNotice {
                    code: if compiled_consumer {
                        "CompiledConsumer"
                    } else {
                        "RelatedLooseFile"
                    }
                    .into(),
                    subject: module.name.clone(),
                    mods: vec![module.name.clone()],
                });
            }
        }

        let source_files = all
            .iter()
            .filter(|origin| {
                is_participating(&selected_set, &loose_paths, &origin.owner, &origin.path)
            })
            .map(|origin| MergeSourceFile {
                mod_name: origin.owner.clone(),
                path: origin.path.clone(),
            })
            .fold(Vec::<MergeSourceFile>::new(), |mut values, value| {
                if !values.iter().any(|existing| {
                    existing.mod_name == value.mod_name && existing.path == value.path
                }) {
                    values.push(value);
                }
                values
            });
        Ok(MergePlan {
            files: output,
            conflicts: unique_conflicts(state.conflicts),
            notices,
            included_mods: included_names,
            external_edges: unique_edges(external_edges),
            wrappers: Some(wrappers),
            source_files: Some(source_files),
            decisions: Some(unique_conflicts(state.decisions)),
        })
    }
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn is_participating(
    selected: &HashSet<String>,
    loose_paths: &HashMap<String, HashSet<String>>,
    module: &str,
    path: &str,
) -> bool {
    selected.contains(&fold_case(module))
        || loose_paths
            .get(&fold_case(module))
            .is_some_and(|paths| paths.contains(&fold_case(&normalize_path(path))))
}

fn verified_body_comparison<'a>(
    comparisons: Option<&'a HashMap<(String, String), MergeBodyComparison>>,
    key: &str,
    entry: &Origin,
) -> Option<&'a MergeBodyComparison> {
    if !matches!(&entry.item, Item::FunctionItem(function) if function.annotation.is_none()) {
        return None;
    }
    let value = comparisons?.get(&(key.to_owned(), entry.owner.clone()))?;
    if value.input == canonical(&entry.item).ok()? {
        Some(value)
    } else {
        None
    }
}

fn source_text(item: &Item) -> Result<String, MergePlannerError> {
    write_source(std::slice::from_ref(item))
        .map_err(|error| MergePlannerError::Message(error.to_string()))
}

fn canonical(item: &Item) -> Result<String, MergePlannerError> {
    let mut value = source_text(item)?;
    if let Item::FunctionItem(function) = item {
        if let Some(flags) = function.compiled_flags {
            value.push_str("\ncompiled-flags:");
            value.push_str(&flags.to_string());
        }
    }
    Ok(value)
}

fn keep_metadata(edited: &mut Item, original: &Item) {
    match (edited, original) {
        (Item::ClassItem(class), Item::ClassItem(previous)) => {
            class.binary_defaults = previous.binary_defaults.clone();
            class.requires_binary_defaults = previous.requires_binary_defaults;
            for method in &mut class.methods {
                if let Some(old) = previous.methods.iter().find(|value| {
                    value.name == method.name && value.annotation == method.annotation
                }) {
                    let mut new_item = Item::FunctionItem(method.clone());
                    keep_metadata(&mut new_item, &Item::FunctionItem(old.clone()));
                    if let Item::FunctionItem(value) = new_item {
                        *method = value;
                    }
                }
            }
        }
        (Item::FunctionItem(function), Item::FunctionItem(previous)) => {
            if function.annotation == previous.annotation
                && function.specifiers == previous.specifiers
                && function.params == previous.params
                && function.return_type == previous.return_type
            {
                function.compiled_flags = previous.compiled_flags;
            }
        }
        _ => {}
    }
}

fn single_field(value: &FieldDecl, name: &str) -> FieldDecl {
    let mut result = value.clone();
    result.names = vec![name.to_owned()];
    result.line = 0;
    result
}

fn expand_fields(file: &SourceFile) -> SourceFile {
    let mut items = Vec::new();
    for item in &file.items {
        if let Item::FieldItem(field) = item {
            items.extend(
                field
                    .names
                    .iter()
                    .map(|name| Item::FieldItem(single_field(field, name))),
            );
        } else {
            items.push(item.clone());
        }
    }
    SourceFile::new(file.path.clone(), items)
}

fn copy_class(
    value: &ClassDecl,
    fields: Vec<FieldDecl>,
    methods: Vec<FunctionDecl>,
    defaults: Vec<DefaultAssignment>,
) -> ClassDecl {
    ClassDecl {
        name: value.name.clone(),
        line: 0,
        has_auto_state_default: false,
        parent: value.parent.clone(),
        state_machine_of: value.state_machine_of.clone(),
        is_import: value.is_import,
        is_abstract: value.is_abstract,
        is_state_machine: value.is_state_machine,
        is_struct: value.is_struct,
        fields,
        methods,
        defaults,
        hints: Vec::new(),
        binary_defaults: Vec::new(),
        requires_binary_defaults: false,
    }
}

fn with_native_parent(value: &ClassDecl, parent: Option<String>) -> ClassDecl {
    let mut result = copy_class(
        value,
        value.fields.clone(),
        value.methods.clone(),
        value.defaults.clone(),
    );
    result.parent = parent;
    result.hints = value.hints.clone();
    result.binary_defaults = value.binary_defaults.clone();
    result.requires_binary_defaults = value.requires_binary_defaults;
    result
}

fn class_with_default(name: &str, value: DefaultAssignment) -> Item {
    Item::ClassItem(ClassDecl {
        name: name.to_owned(),
        defaults: vec![value],
        ..Default::default()
    })
}

fn class_with_hint(name: &str, key: String, value: String) -> Item {
    Item::ClassItem(ClassDecl {
        name: name.to_owned(),
        hints: vec![(key, value)],
        ..Default::default()
    })
}

fn merge_class_defaults(
    state: &mut PlannerState<'_>,
    group_key: &str,
    entries: &[Origin],
    previous: Option<&ClassDecl>,
    class_name: &str,
    original_path: &str,
) -> Result<Vec<DefaultAssignment>, MergePlannerError> {
    let mut groups = Vec::<(String, Vec<Origin>)>::new();
    let mut positions = HashMap::<String, usize>::new();
    let mut counts_by_origin = HashMap::<(String, String, usize), HashMap<String, usize>>::new();
    for entry in entries {
        let Item::ClassItem(class) = &entry.item else {
            continue;
        };
        let counts = counts_by_origin
            .entry((entry.owner.clone(), entry.path.clone(), entry.ordinal))
            .or_default();
        for value in &class.defaults {
            let count = counts.entry(value.field.clone()).or_default();
            *count += 1;
            let key = if *count == 1 {
                value.field.clone()
            } else {
                format!("{}#{}", value.field, count)
            };
            let index = *positions.entry(key.clone()).or_insert_with(|| {
                let index = groups.len();
                groups.push((key.clone(), Vec::new()));
                index
            });
            let mut origin = entry.clone();
            origin.item = class_with_default(class_name, value.clone());
            groups[index].1.push(origin);
        }
    }
    let mut original_values = HashMap::<String, Origin>::new();
    if let Some(previous) = previous {
        let mut counts = HashMap::<String, usize>::new();
        for value in &previous.defaults {
            let count = counts.entry(value.field.clone()).or_default();
            *count += 1;
            let key = if *count == 1 {
                value.field.clone()
            } else {
                format!("{}#{}", value.field, count)
            };
            original_values.insert(
                key,
                Origin {
                    owner: "Vanilla".into(),
                    path: original_path.into(),
                    item: class_with_default(class_name, value.clone()),
                    ordinal: 0,
                },
            );
        }
    }
    let source_default_fields: HashSet<String> = entries
        .iter()
        .filter_map(|entry| match &entry.item {
            Item::ClassItem(class) => Some(
                class
                    .defaults
                    .iter()
                    .map(|value| value.field.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    let mut retained_defaults = HashMap::<String, ScriptDefault>::new();
    for entry in entries {
        if let Item::ClassItem(class) = &entry.item {
            for value in &class.binary_defaults {
                if !source_default_fields.contains(&value.property) {
                    retained_defaults
                        .entry(value.property.clone())
                        .or_insert_with(|| value.clone());
                }
            }
        }
    }
    let mut result = Vec::new();
    for (key, options) in groups {
        let retained_property = options.first().and_then(|option| match &option.item {
            Item::ClassItem(class) => class.defaults.first().map(|value| value.field.as_str()),
            _ => None,
        });
        if let Some(retained) =
            retained_property.and_then(|property| retained_defaults.get(property))
        {
            let previous_source = original_values
                .get(&key)
                .map(|value| canonical(&value.item))
                .transpose()?;
            let inherited_type = previous
                .and_then(|class| {
                    class
                        .fields
                        .iter()
                        .find(|field| {
                            !field.specifiers.is_import
                                && field.names.iter().any(|name| name == &retained.property)
                        })
                        .map(|field| type_ref_name(&field.type_ref))
                })
                .transpose()?;
            let mut incompatible = false;
            for option in &options {
                let Item::ClassItem(class) = &option.item else {
                    continue;
                };
                let Some(assignment) = class.defaults.first() else {
                    continue;
                };
                let matches_blob =
                    matches_retained_default(assignment, retained, inherited_type.as_deref())?;
                let matches_vanilla = previous_source
                    .as_ref()
                    .is_some_and(|old| canonical(&option.item).ok().as_ref() == Some(old));
                if !matches_blob && !matches_vanilla {
                    incompatible = true;
                }
            }
            if incompatible {
                return Err(MergePlannerError::Message(format!(
                    "These mods give {class_name}.{key} different starting values. Use compatible versions of these mods; this merge cannot combine both values."
                )));
            }
            // Preserve the blob's binary default when source has either the same
            // value or the unchanged vanilla declaration.
            continue;
        }
        let chosen = state.choose(
            &format!("{group_key}/default:{key}"),
            &options,
            original_values.get(&key),
        )?;
        if let Item::ClassItem(class) = chosen.item {
            if let Some(value) = class.defaults.into_iter().next() {
                result.push(value);
            }
        }
    }
    Ok(result)
}

fn matches_retained_default(
    assignment: &DefaultAssignment,
    retained: &ScriptDefault,
    inherited_type: Option<&str>,
) -> Result<bool, MergePlannerError> {
    let mut source = default_node(assignment)?;
    let mut binary = ScriptDefaultNode {
        key: String::new(),
        value: retained.value.clone(),
        children: retained.children.clone(),
    };
    if let Some(ty) = inherited_type {
        normalize_default_node(&mut source, ty);
        normalize_default_node(&mut binary, ty);
    }
    Ok(source == binary)
}

fn default_node(assignment: &DefaultAssignment) -> Result<ScriptDefaultNode, MergePlannerError> {
    let fallback = |expression: &wscompiler_core::ast::Expr| -> String {
        format!(
            "source-expression:{}",
            write_expression(expression).unwrap_or_default()
        )
    };
    DefaultValues::to_node(&assignment.value, Some(&fallback))
        .map_err(|error| MergePlannerError::Message(error.to_string()))
}

/// Match `ScopedScriptMember.NormalizeValue` for typed defaults. Container
/// values are stored as child nodes; nested arrays recursively normalize their
/// element values while struct children retain their serialized field names.
fn normalize_default_node(node: &mut ScriptDefaultNode, ty: &str) {
    if let Some(element) = ty
        .strip_prefix("array<")
        .and_then(|value| value.strip_suffix('>'))
    {
        for child in &mut node.children {
            normalize_default_node(child, element);
        }
        return;
    }

    let value = node.value.trim();
    match ty {
        "float" => {
            if let Ok(parsed) = value
                .trim_end_matches(|character| character == 'f' || character == 'F')
                .parse::<f32>()
            {
                node.value = format!("{:08X}", parsed.to_bits());
            }
        }
        "int" | "byte" => {
            if let Ok(parsed) = value.parse::<i64>() {
                node.value = parsed.to_string();
            }
        }
        "bool" => {
            if value.eq_ignore_ascii_case("true") {
                node.value = "true".into();
            } else if value.eq_ignore_ascii_case("false") {
                node.value = "false".into();
            }
        }
        _ => {}
    }
}

fn type_ref_name(value: &TypeRef) -> Result<String, MergePlannerError> {
    let name = if value.args.is_empty() {
        wscompiler_core::script_type_names::format_type(&value.name)
            .map_err(|error| MergePlannerError::Message(error.to_string()))?
    } else {
        let arguments = value
            .args
            .iter()
            .map(type_ref_name)
            .collect::<Result<Vec<_>, _>>()?;
        format!("{}<{}>", value.name, arguments.join(","))
    };
    Ok(name.replace(' ', ""))
}

fn merge_class_hints(
    state: &mut PlannerState<'_>,
    group_key: &str,
    entries: &[Origin],
    previous: Option<&ClassDecl>,
    class_name: &str,
    original_path: &str,
) -> Result<Vec<(String, String)>, MergePlannerError> {
    let mut groups = Vec::<(String, Vec<Origin>)>::new();
    let mut positions = HashMap::<String, usize>::new();
    for entry in entries {
        let Item::ClassItem(class) = &entry.item else {
            continue;
        };
        for (key, value) in &class.hints {
            let index = *positions.entry(key.clone()).or_insert_with(|| {
                let index = groups.len();
                groups.push((key.clone(), Vec::new()));
                index
            });
            let mut origin = entry.clone();
            origin.item = class_with_hint(class_name, key.clone(), value.clone());
            groups[index].1.push(origin);
        }
    }
    let original_values: HashMap<String, Origin> = previous
        .into_iter()
        .flat_map(|class| class.hints.iter())
        .map(|(key, value)| {
            (
                key.clone(),
                Origin {
                    owner: "Vanilla".into(),
                    path: original_path.into(),
                    item: class_with_hint(class_name, key.clone(), value.clone()),
                    ordinal: 0,
                },
            )
        })
        .collect();
    let mut result = Vec::new();
    for (key, options) in groups {
        let chosen = state.choose(
            &format!("{group_key}/hint:{key}"),
            &options,
            original_values.get(&key),
        )?;
        if let Item::ClassItem(class) = chosen.item {
            if let Some(value) = class.hints.into_iter().next() {
                result.push(value);
            }
        }
    }
    Ok(result)
}

fn needs_binary_defaults(item: &Item) -> bool {
    matches!(item, Item::ClassItem(class) if class.requires_binary_defaults || class.binary_defaults.iter().any(|value| !value.children.is_empty()))
}
fn needs_compiled_event(item: &Item) -> bool {
    matches!(item, Item::FunctionItem(function) if function.annotation.as_ref().map(|value| value.kind) == Some(AnnotationKind::AddMethod) && function.specifiers.is_event)
}

fn local_path(id: &str, item: &Item, ordinal: usize) -> String {
    let name = match item {
        Item::ClassItem(class) => Symbols::class_key(class),
        Item::FunctionItem(function) => format!(
            "{}{}{}",
            function
                .annotation
                .as_ref()
                .and_then(|value| value.class.as_deref())
                .filter(|owner| !owner.is_empty())
                .map(|owner| format!("{owner}."))
                .unwrap_or_default(),
            function.name,
            ""
        ),
        Item::EnumItem(value) => value.name.clone(),
        Item::FieldItem(value) => value.names.join("_"),
    };
    let safe = safe_file_component(&name, 80, true, false);
    let digest = hex_upper(&Sha256::digest(id.as_bytes()));
    let annotation = matches!(item, Item::FunctionItem(function) if function.annotation.is_some())
        || matches!(item, Item::FieldItem(field) if field.annotation.is_some());
    let folder = if annotation {
        "annotations"
    } else if matches!(item, Item::ClassItem(_)) {
        "types"
    } else if matches!(item, Item::EnumItem(_)) {
        "enums"
    } else {
        "functions"
    };
    let prefix = if annotation {
        format!("{ordinal:06}_")
    } else {
        String::new()
    };
    format!(
        "local/smrmerge/{folder}/{prefix}{safe}_{}.ws",
        &digest[..12]
    )
}

fn combine_recovered_files(
    files: Vec<PlannedFile>,
    owners: &HashMap<String, String>,
) -> Vec<PlannedFile> {
    let mut result: Vec<PlannedFile> = files
        .iter()
        .filter(|file| !owners.contains_key(&file.path))
        .cloned()
        .collect();
    for compile in [false, true] {
        let mut groups: Vec<(String, Vec<&PlannedFile>)> = Vec::new();
        for file in files
            .iter()
            .filter(|file| file.compile == compile && owners.contains_key(&file.path))
        {
            let owner = owners.get(&file.path).cloned().unwrap_or_default();
            if let Some((_, values)) = groups
                .iter_mut()
                .find(|(name, _)| eq_ignore_case(name, &owner))
            {
                values.push(file);
            } else {
                groups.push((owner, vec![file]));
            }
        }
        for (owner, group) in groups {
            let safe = safe_file_component(&owner, 80, false, true);
            let safe = if safe == owner {
                safe
            } else {
                let digest = hex_upper(&Sha256::digest(owner.as_bytes()));
                format!("{safe}_{}", &digest[..8])
            };
            let items = group
                .iter()
                .flat_map(|file| file.items.iter().cloned())
                .collect();
            let file_owners = distinct_case_insensitive(
                group.iter().flat_map(|file| file.owners.iter().cloned()),
            );
            result.push(PlannedFile {
                path: format!("local/{safe}{}.ws", if compile { ".compiled" } else { "" }),
                items,
                compile,
                owners: file_owners,
            });
        }
    }
    result
}

fn fill_missing_items(
    original: &[Item],
    supplied: &[Item],
) -> Result<Vec<Item>, MergePlannerError> {
    let mut numbered = Vec::<((String, usize), Item)>::new();
    let mut counts = HashMap::<String, usize>::new();
    for item in supplied {
        let key = item_key(item).map_err(MergePlannerError::Message)?;
        let count = counts.entry(key.clone()).or_default();
        *count += 1;
        numbered.push(((key, *count), item.clone()));
    }
    let mut result = Vec::new();
    let mut consumed = HashSet::<(String, usize)>::new();
    let mut counts = HashMap::<String, usize>::new();
    for item in original {
        let key = item_key(item).map_err(MergePlannerError::Message)?;
        let count = counts.entry(key.clone()).or_default();
        *count += 1;
        let identity = (key, *count);
        if let Some((_, replacement)) = numbered
            .iter()
            .find(|(candidate, _)| candidate == &identity)
        {
            result.push(replacement.clone());
            consumed.insert(identity);
        } else {
            result.push(item.clone());
        }
    }
    result.extend(numbered.into_iter().filter_map(|(identity, item)| {
        if consumed.contains(&identity) {
            None
        } else {
            Some(item)
        }
    }));
    Ok(result)
}

fn complete_loose_class(value: ClassDecl, original: &ClassDecl) -> ClassDecl {
    let original_fields: Vec<FieldDecl> = original
        .fields
        .iter()
        .flat_map(|field| field.names.iter().map(|name| single_field(field, name)))
        .collect();
    let fields = fill_missing_by(&original_fields, &value.fields, |field| {
        field.names.first().cloned().unwrap_or_default()
    });
    let methods = fill_missing_by(&original.methods, &value.methods, |method| {
        method.name.clone()
    });
    let defaults = fill_missing_by(&original.defaults, &value.defaults, |assignment| {
        assignment.field.clone()
    });
    let mut result = copy_class(&value, fields, methods, defaults);
    result.hints = fill_missing_by(&original.hints, &value.hints, |hint| hint.0.clone());
    result.binary_defaults = value.binary_defaults;
    result.requires_binary_defaults = value.requires_binary_defaults;
    result
}

fn fill_missing_by<T: Clone, F: Fn(&T) -> String>(
    original: &[T],
    supplied: &[T],
    key: F,
) -> Vec<T> {
    let mut numbered = Vec::<((String, usize), T)>::new();
    let mut counts = HashMap::<String, usize>::new();
    for value in supplied {
        let name = key(value);
        let count = counts.entry(name.clone()).or_default();
        *count += 1;
        numbered.push(((name, *count), value.clone()));
    }
    let mut result = Vec::new();
    let mut consumed = HashSet::<(String, usize)>::new();
    let mut counts = HashMap::<String, usize>::new();
    for value in original {
        let name = key(value);
        let count = counts.entry(name.clone()).or_default();
        *count += 1;
        let identity = (name, *count);
        if let Some((_, replacement)) = numbered
            .iter()
            .find(|(candidate, _)| candidate == &identity)
        {
            result.push(replacement.clone());
            consumed.insert(identity);
        } else {
            result.push(value.clone());
        }
    }
    result.extend(numbered.into_iter().filter_map(|(identity, value)| {
        if consumed.contains(&identity) {
            None
        } else {
            Some(value)
        }
    }));
    result
}

fn validate_enum_values(
    modules: &[MergeModule],
    included: &HashSet<String>,
    vanilla: &[SourceFile],
    output: &[PlannedFile],
) -> Result<(), MergePlannerError> {
    let originals: Vec<(String, Vec<EnumDecl>)> = modules
        .iter()
        .filter(|module| module.is_blob && included.contains(&fold_case(&module.name)))
        .map(|module| {
            (
                module.name.clone(),
                module
                    .files
                    .iter()
                    .flat_map(|file| file.items.iter())
                    .filter_map(|item| match item {
                        Item::EnumItem(value) => Some(value.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, values)| !values.is_empty())
        .collect();
    if originals.is_empty() {
        return Ok(());
    }
    let mut references: Vec<EnumDecl> = vanilla
        .iter()
        .flat_map(|file| file.items.iter())
        .filter_map(|item| match item {
            Item::EnumItem(value) => Some(value.clone()),
            _ => None,
        })
        .collect();
    references.extend(
        modules
            .iter()
            .flat_map(|module| module.files.iter())
            .flat_map(|file| file.items.iter())
            .filter_map(|item| match item {
                Item::EnumItem(value) if value.members.iter().all(|member| member.1.is_some()) => {
                    Some(value.clone())
                }
                _ => None,
            }),
    );
    let mut combined_declarations = references.clone();
    combined_declarations.extend(output.iter().flat_map(|file| file.items.iter()).filter_map(
        |item| match item {
            Item::EnumItem(value) => Some(value.clone()),
            _ => None,
        },
    ));
    let combined = EnumResolver::read_enums(&combined_declarations)
        .map_err(|error| MergePlannerError::Message(error.to_string()))?;
    for (_, enums) in originals {
        let mut previous_declarations = references.clone();
        previous_declarations.extend(enums.clone());
        let previous = EnumResolver::read_enums(&previous_declarations)
            .map_err(|error| MergePlannerError::Message(error.to_string()))?;
        for declaration in enums {
            let before = previous.get(&declaration.name);
            let after = combined.get(&declaration.name);
            for (member, _) in declaration
                .members
                .iter()
                .filter(|member| member.1.is_none())
            {
                let old = before.and_then(|values| {
                    values
                        .iter()
                        .find(|(_, name)| *name == member)
                        .map(|(number, _)| *number)
                });
                let new = after.and_then(|values| {
                    values
                        .iter()
                        .find(|(_, name)| *name == member)
                        .map(|(number, _)| *number)
                });
                if old.is_none() || new.is_none() || old != new {
                    return Err(MergePlannerError::EnumRenumbering(EnumRenumberingError {
                        enum_name: declaration.name.clone(),
                    }));
                }
            }
        }
    }
    Ok(())
}

fn unique_conflicts(values: Vec<MergeConflict>) -> Vec<MergeConflict> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        if seen.insert(value.key.clone()) {
            result.push(value);
        }
    }
    result
}
fn unique_edges(values: Vec<MergeEdge>) -> Vec<MergeEdge> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        if seen.insert(value.clone()) {
            result.push(value);
        }
    }
    result
}
fn distinct_case_insensitive(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        if insert_ignore_case(&mut seen, value.clone()) {
            result.push(value);
        }
    }
    result
}
fn insert_ignore_case(set: &mut HashSet<String>, value: String) -> bool {
    set.insert(fold_case(&value))
}

/// Approximate .NET StringComparer.OrdinalIgnoreCase's one-code-point
/// invariant casing. Full Unicode uppercase expansion (for example ß -> SS)
/// is deliberately not used because OrdinalIgnoreCase does not expand one
/// UTF-16 code unit into multiple characters.
fn fold_case(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(mapped), None) => mapped,
                _ => character,
            }
        })
        .collect()
}

fn eq_ignore_case(left: &str, right: &str) -> bool {
    fold_case(left) == fold_case(right)
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    fold_case(left)
        .encode_utf16()
        .cmp(fold_case(right).encode_utf16())
}

/// Sanitize by UTF-16 code unit, matching the C# `char` iteration used by
/// `RecoveredFileLayout` and `MergePlanner.LocalPath`. Supplementary-plane
/// characters therefore become two underscores, as their surrogate halves
/// are not letters/digits to `char.IsLetterOrDigit`.
fn safe_file_component(value: &str, max_units: usize, allow_dot: bool, allow_dash: bool) -> String {
    value
        .encode_utf16()
        .take(max_units)
        .map(|unit| {
            let character = char::from_u32(unit as u32);
            match character {
                Some(character)
                    if character.is_alphanumeric()
                        || character == '_'
                        || (allow_dot && character == '.')
                        || (allow_dash && character == '-') =>
                {
                    character
                }
                _ => '_',
            }
        })
        .collect()
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|value| format!("{value:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wscompiler_core::ast::{
        Annotation, ClassDecl, DefaultAssignment, EnumDecl, Expr, ExprKind, FieldDecl,
        FieldSpecifiers, FunctionSpecifiers, TypeRef,
    };

    fn module(name: &str, files: Vec<SourceFile>) -> MergeModule {
        MergeModule::new(name, files)
    }
    fn class_file(path: &str, class: ClassDecl) -> SourceFile {
        SourceFile::new(path, vec![Item::ClassItem(class)])
    }

    #[test]
    fn rejects_empty_selection_duplicate_modules_and_mod_io() {
        let vanilla = Vec::new();
        assert!(MergePlanner::create(
            &[module("A", vec![])],
            &[],
            &vanilla,
            None,
            None,
            None,
            None
        )
        .is_err());
        assert!(MergePlanner::create(
            &[module("A", vec![]), module("a", vec![])],
            &["A".into()],
            &vanilla,
            None,
            None,
            None,
            None
        )
        .is_err());
        let mut read_only = module("A", vec![]);
        read_only.is_mod_io = true;
        assert!(MergePlanner::create(
            &[read_only],
            &["A".into()],
            &vanilla,
            None,
            None,
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn merges_independent_class_fields_and_keeps_vanilla_members_for_loose_output() {
        let vanilla_class = ClassDecl {
            name: "CActor".into(),
            fields: vec![FieldDecl {
                names: vec!["Health".into()],
                type_ref: TypeRef::new("Int32"),
                specifiers: FieldSpecifiers::default(),
                annotation: None,
                initializer: None,
                line: 1,
                is_binding: false,
                binding: None,
            }],
            ..Default::default()
        };
        let mut added = ClassDecl {
            name: "CActor".into(),
            ..Default::default()
        };
        added.fields.push(FieldDecl {
            names: vec!["Armor".into()],
            type_ref: TypeRef::new("Int32"),
            specifiers: FieldSpecifiers::default(),
            annotation: None,
            initializer: None,
            line: 1,
            is_binding: false,
            binding: None,
        });
        let vanilla = vec![class_file("game.ws", vanilla_class)];
        let modules = vec![module("ModA", vec![class_file("mod.ws", added)])];
        let plan =
            MergePlanner::create(&modules, &["ModA".into()], &vanilla, None, None, None, None)
                .unwrap();
        assert_eq!(plan.files.len(), 1);
        let Item::ClassItem(class) = &plan.files[0].items[0] else {
            panic!()
        };
        assert_eq!(
            class
                .fields
                .iter()
                .map(|field| field.names[0].as_str())
                .collect::<Vec<_>>(),
            vec!["Health", "Armor"]
        );
    }

    #[test]
    fn related_loose_file_is_included_when_it_shares_an_affected_vanilla_path() {
        let run = Parser::parse_source("function Run() { return; }", false)
            .unwrap()
            .remove(0);
        let helper = Parser::parse_source("function Helper() { return; }", false)
            .unwrap()
            .remove(0);
        let vanilla = vec![SourceFile::new("scripts/game.ws", vec![run.clone()])];
        let selected = module(
            "Selected",
            vec![SourceFile::new("mods/selected.ws", vec![run])],
        );
        let related = module(
            "RelatedLoose",
            vec![SourceFile::new("scripts/game.ws", vec![helper])],
        );
        let plan = MergePlanner::create(
            &[selected, related],
            &["Selected".into()],
            &vanilla,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            plan.included_mods,
            vec!["Selected".to_owned(), "RelatedLoose".to_owned()]
        );
        assert!(plan
            .source_files
            .as_ref()
            .unwrap()
            .iter()
            .any(|file| file.mod_name == "RelatedLoose"));
        assert!(plan
            .notices
            .iter()
            .any(|notice| notice.code == "RelatedLooseFile"));
    }

    #[test]
    fn identical_function_bodies_are_deduplicated_but_recorded_as_decisions() {
        let function = |body: &str| {
            let items =
                Parser::parse_source(&format!("function Run() {{ {body} }}"), false).unwrap();
            items.into_iter().next().unwrap()
        };
        let modules = vec![
            module(
                "A",
                vec![SourceFile::new("a.ws", vec![function("return; ")])],
            ),
            module(
                "B",
                vec![SourceFile::new("b.ws", vec![function("return; ")])],
            ),
        ];
        let plan = MergePlanner::create(
            &modules,
            &["A".into(), "B".into()],
            &[],
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(plan
            .decisions
            .as_ref()
            .unwrap()
            .iter()
            .any(|value| value.key == "function:Run"));
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn different_function_bodies_create_a_conflict_and_choices_are_applied() {
        let function = |body: &str| {
            Parser::parse_source(&format!("function Run() {{ {body} }}"), false)
                .unwrap()
                .remove(0)
        };
        let modules = vec![
            module(
                "A",
                vec![SourceFile::new("a.ws", vec![function("return;")])],
            ),
            module("B", vec![SourceFile::new("b.ws", vec![function("break;")])]),
        ];
        let first = MergePlanner::create(
            &modules,
            &["A".into(), "B".into()],
            &[],
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let conflict = first
            .conflicts
            .iter()
            .find(|value| value.key == "function:Run")
            .unwrap();
        assert_eq!(conflict.options.len(), 2);
        let choice = HashMap::from([(
            "function:Run".to_owned(),
            MergeChoice {
                option: conflict.options[1].id.clone(),
                edited_source: None,
            },
        )]);
        let selected = MergePlanner::create(
            &modules,
            &["A".into(), "B".into()],
            &[],
            Some(&choice),
            None,
            None,
            None,
        )
        .unwrap();
        let chosen_source = selected
            .files
            .iter()
            .flat_map(|file| file.items.iter())
            .find(|item| item_key(item).ok().as_deref() == Some("function:Run"))
            .map(source_text)
            .unwrap()
            .unwrap();
        assert!(chosen_source.contains("break"));
    }

    #[test]
    fn enum_members_are_merged_independently() {
        let modules = vec![
            module(
                "A",
                vec![SourceFile::new(
                    "a.ws",
                    vec![Item::EnumItem(EnumDecl {
                        name: "E".into(),
                        members: vec![("A".into(), Some(0))],
                        lines: vec![],
                    })],
                )],
            ),
            module(
                "B",
                vec![SourceFile::new(
                    "b.ws",
                    vec![Item::EnumItem(EnumDecl {
                        name: "E".into(),
                        members: vec![("B".into(), Some(1))],
                        lines: vec![],
                    })],
                )],
            ),
        ];
        let plan = MergePlanner::create(
            &modules,
            &["A".into(), "B".into()],
            &[],
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let Item::EnumItem(value) = &plan.files[0].items[0] else {
            panic!()
        };
        assert_eq!(
            value.members,
            vec![("A".into(), Some(0)), ("B".into(), Some(1))]
        );
    }

    #[test]
    fn implicit_enum_renumbering_returns_a_typed_error() {
        let mut blob = module(
            "Blob",
            vec![SourceFile::new(
                "blob.ws",
                vec![Item::EnumItem(EnumDecl {
                    name: "E".into(),
                    members: vec![("First".into(), None), ("Second".into(), None)],
                    lines: vec![],
                })],
            )],
        );
        blob.is_blob = true;
        let output = vec![PlannedFile {
            path: "merged.wsblob".into(),
            items: vec![Item::EnumItem(EnumDecl {
                name: "E".into(),
                members: vec![("Second".into(), None), ("First".into(), None)],
                lines: vec![],
            })],
            compile: true,
            owners: vec!["Blob".into()],
        }];
        let included = HashSet::from(["BLOB".to_owned()]);
        let error = validate_enum_values(&[blob], &included, &[], &output).unwrap_err();
        assert!(
            matches!(error, MergePlannerError::EnumRenumbering(EnumRenumberingError { enum_name }) if enum_name == "E")
        );
    }

    #[test]
    fn reference_mods_include_external_edge_provider_and_signature_dependencies() {
        let vanilla = vec![SourceFile::new(
            "vanilla.ws",
            vec![Item::ClassItem(ClassDecl {
                name: "Base".into(),
                ..Default::default()
            })],
        )];
        let mut provider = module(
            "ExternalBlob",
            vec![SourceFile::new(
                "external.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "ExternalType".into(),
                    parent: Some("Base".into()),
                    ..Default::default()
                })],
            )],
        );
        provider.is_blob = true;
        let plan = MergePlan {
            external_edges: vec![MergeEdge {
                consumer: "function:Local.Run".into(),
                provider: "ExternalBlob".into(),
                symbol: "type:ExternalType".into(),
            }],
            ..Default::default()
        };
        let refs = reference_mods(&plan, &[provider], &vanilla).unwrap();
        assert_eq!(refs, vec!["ExternalBlob".to_owned()]);
    }

    #[test]
    fn loose_compilation_references_follow_declaration_dependencies_transitively() {
        let function = Parser::parse_source("function Run() { Helper(); }", false)
            .unwrap()
            .remove(0);
        let helper = Parser::parse_source("function Helper() { Other(); }", false)
            .unwrap()
            .remove(0);
        let other = Parser::parse_source("function Other() { return; }", false)
            .unwrap()
            .remove(0);
        let plan = MergePlan {
            files: vec![
                PlannedFile {
                    path: "compiled.ws".into(),
                    items: vec![function],
                    compile: true,
                    owners: vec!["A".into()],
                },
                PlannedFile {
                    path: "helper.ws".into(),
                    items: vec![helper],
                    compile: false,
                    owners: vec!["B".into()],
                },
                PlannedFile {
                    path: "other.ws".into(),
                    items: vec![other],
                    compile: false,
                    owners: vec!["C".into()],
                },
            ],
            ..Default::default()
        };
        let refs = loose_compilation_references(&plan, &[], &[]).unwrap();
        assert_eq!(
            refs.iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            vec!["helper.ws", "other.ws"]
        );
    }

    #[test]
    fn recursively_includes_loose_callers_until_compile_dependency_closure_stabilizes() {
        let base = ClassDecl {
            name: "CBase".into(),
            requires_binary_defaults: true,
            ..Default::default()
        };
        let child = ClassDecl {
            name: "CChild".into(),
            parent: Some("CBase".into()),
            ..Default::default()
        };
        let grandchild = ClassDecl {
            name: "CGrandchild".into(),
            parent: Some("CChild".into()),
            ..Default::default()
        };
        let modules = vec![
            module("Selected", vec![class_file("selected.ws", base)]),
            module("LooseChild", vec![class_file("child.ws", child)]),
            module(
                "LooseGrandchild",
                vec![class_file("grandchild.ws", grandchild)],
            ),
        ];
        let plan =
            MergePlanner::create(&modules, &["Selected".into()], &[], None, None, None, None)
                .unwrap();
        assert_eq!(
            plan.included_mods,
            vec!["Selected", "LooseChild", "LooseGrandchild"]
        );
        assert!(plan
            .source_files
            .as_ref()
            .unwrap()
            .iter()
            .any(|file| file.mod_name == "LooseChild"));
        assert!(plan
            .source_files
            .as_ref()
            .unwrap()
            .iter()
            .any(|file| file.mod_name == "LooseGrandchild"));
        assert!(plan
            .files
            .iter()
            .filter(|file| file.compile)
            .flat_map(|file| file.items.iter())
            .any(|item| matches!(item, Item::ClassItem(class) if class.name == "CGrandchild")));
    }

    #[test]
    fn expands_additional_caller_files_from_a_module_already_included_for_another_path() {
        let vanilla_run = Parser::parse_source("function Run() { return; }", false)
            .unwrap()
            .remove(0);
        let related_helper = Parser::parse_source("function Helper() { return; }", false)
            .unwrap()
            .remove(0);
        let base = ClassDecl {
            name: "CBase".into(),
            requires_binary_defaults: true,
            ..Default::default()
        };
        let child = ClassDecl {
            name: "CChild".into(),
            parent: Some("CBase".into()),
            ..Default::default()
        };
        let vanilla = vec![SourceFile::new(
            "scripts/game.ws",
            vec![vanilla_run.clone()],
        )];
        let selected = module(
            "Selected",
            vec![
                SourceFile::new("selected.ws", vec![vanilla_run]),
                class_file("base.ws", base),
            ],
        );
        let related = module(
            "Related",
            vec![
                SourceFile::new("scripts/game.ws", vec![related_helper]),
                class_file("caller.ws", child),
            ],
        );
        let plan = MergePlanner::create(
            &[selected, related],
            &["Selected".into()],
            &vanilla,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let sources = plan.source_files.as_ref().unwrap();
        assert!(sources
            .iter()
            .any(|file| file.mod_name == "Related" && file.path == "scripts/game.ws"));
        assert!(sources
            .iter()
            .any(|file| file.mod_name == "Related" && file.path == "caller.ws"));
    }

    #[test]
    fn recursive_loose_caller_expansion_rejects_read_only_mod_io_consumers() {
        let base = ClassDecl {
            name: "CBase".into(),
            requires_binary_defaults: true,
            ..Default::default()
        };
        let child = ClassDecl {
            name: "CChild".into(),
            parent: Some("CBase".into()),
            ..Default::default()
        };
        let mut read_only = module("ReadOnly", vec![class_file("child.ws", child)]);
        read_only.is_mod_io = true;
        let modules = vec![
            module("Selected", vec![class_file("base.ws", base)]),
            read_only,
        ];
        let error =
            MergePlanner::create(&modules, &["Selected".into()], &[], None, None, None, None)
                .unwrap_err();
        assert!(error
            .to_string()
            .contains("read-only mod.io source would depend on the merged blob"));
    }

    #[test]
    fn retained_defaults_compare_typed_float_integer_boolean_and_array_values() {
        let assignment = |kind| DefaultAssignment {
            field: "Value".into(),
            value: Expr { kind, line: 1 },
        };
        let retained_float = ScriptDefault {
            property: "Value".into(),
            value: "1.0f".into(),
            children: vec![],
        };
        assert!(matches_retained_default(
            &assignment(ExprKind::FloatLit {
                value: 1.0,
                text: "1.0".into()
            }),
            &retained_float,
            Some("float")
        )
        .unwrap());

        let retained_int = ScriptDefault {
            property: "Value".into(),
            value: "1".into(),
            children: vec![],
        };
        assert!(matches_retained_default(
            &assignment(ExprKind::IntLit(1)),
            &retained_int,
            Some("int")
        )
        .unwrap());

        let retained_bool = ScriptDefault {
            property: "Value".into(),
            value: "TRUE".into(),
            children: vec![],
        };
        assert!(matches_retained_default(
            &assignment(ExprKind::BoolLit(true)),
            &retained_bool,
            Some("bool")
        )
        .unwrap());

        let retained_array = ScriptDefault {
            property: "Value".into(),
            value: String::new(),
            children: vec![
                ScriptDefaultNode {
                    key: String::new(),
                    value: "1.0f".into(),
                    children: vec![],
                },
                ScriptDefaultNode {
                    key: String::new(),
                    value: "2.0".into(),
                    children: vec![],
                },
            ],
        };
        let array = assignment(ExprKind::DefaultArray(vec![
            Expr {
                kind: ExprKind::FloatLit {
                    value: 1.0,
                    text: "1".into(),
                },
                line: 1,
            },
            Expr {
                kind: ExprKind::FloatLit {
                    value: 2.0,
                    text: "2.0f".into(),
                },
                line: 1,
            },
        ]));
        assert!(matches_retained_default(&array, &retained_array, Some("array<float>")).unwrap());
    }

    #[test]
    fn source_type_names_are_normalized_recursively_for_default_fingerprints() {
        let ty = TypeRef::with_args(
            "array",
            vec![TypeRef::with_args(
                "map",
                vec![TypeRef::new("CName"), TypeRef::new("Float")],
            )],
        );
        assert_eq!(type_ref_name(&ty).unwrap(), "array<map<name,float>>");
    }

    #[test]
    fn ordinal_ignore_case_does_not_expand_sharp_s() {
        assert!(eq_ignore_case("Äctor", "äCTOR"));
        assert!(!eq_ignore_case("Straße", "STRASSE"));
        assert_eq!(
            ordinal_ignore_case_cmp("alpha", "ALPHA"),
            std::cmp::Ordering::Equal
        );
    }

    #[test]
    fn recovered_file_names_sanitize_utf16_code_units_like_dotnet_char() {
        assert_eq!(safe_file_component("A𝒜B", 80, true, false), "A__B");
        assert_eq!(safe_file_component("mod/name", 80, false, true), "mod_name");
        assert_eq!(
            safe_file_component(&"x".repeat(90), 80, true, false).len(),
            80
        );
    }

    #[test]
    fn wrapper_order_is_inner_first_and_stable() {
        let make_wrapper = |name: &str| {
            let mut function = FunctionDecl {
                name: name.into(),
                specifiers: FunctionSpecifiers::default(),
                params: vec![],
                return_type: None,
                body: None,
                annotation: Some(Annotation::new(
                    AnnotationKind::WrapMethod,
                    Some("C".into()),
                    1,
                )),
                compiled_flags: None,
                line: 0,
                uses_wrapped_method: false,
            };
            function.specifiers.is_import = false;
            Item::FunctionItem(function)
        };
        let modules = vec![
            module(
                "A",
                vec![SourceFile::new("a.ws", vec![make_wrapper("Run")])],
            ),
            module(
                "B",
                vec![SourceFile::new("b.ws", vec![make_wrapper("Run")])],
            ),
        ];
        let plan = MergePlanner::create(
            &modules,
            &["A".into(), "B".into()],
            &[],
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.wrappers.as_ref().unwrap().len(), 2);
        assert_eq!(plan.wrappers.as_ref().unwrap()[0].mod_name, "A");
        assert_eq!(plan.wrappers.as_ref().unwrap()[1].mod_name, "B");
        assert_eq!(plan.wrappers.as_ref().unwrap()[0].target, "C.Run");
    }
}
