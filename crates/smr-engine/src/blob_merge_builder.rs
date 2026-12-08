//! Blob-merge build orchestration.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeBuilder.cs`. It
//! connects the loaded mods to the low-level `merge_build::build`: which
//! files to read, which originals to disable and which scripts the compiler
//! needs as references.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use wscompiler_core::ast::{ClassDecl, Item, SourceFile};

use crate::blob_merge_adoption::{BlobMergeAdoption, BlobMergeAdoptionContext};
use crate::blob_merge_transaction::AppliedBlobMerge;
use crate::blob_merge_workspace::BlobMergeSource;
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_build::{
    hash_bytes, hash_file, safe_path, MergeBuildResult, MergeBuildStage, MergeInputFile,
};
use crate::merge_plan::{MergePlan, PlannedFile};

/// `BlobMergeBuilder.Build`.
pub fn build(
    loaded: &LoadedBlobMerge,
    adoption: &BlobMergeAdoption,
    context: &BlobMergeAdoptionContext<'_>,
    plan: &MergePlan,
    choices: &HashMap<String, crate::merge_plan::MergeChoice>,
    output: &Path,
    progress: Option<&dyn Fn(&str, &str)>,
    cancellation: &wscompiler_core::CancellationToken,
) -> Result<MergeBuildResult, BlobMergeBuilderError> {
    if let Some(progress) = progress {
        progress("Checking merge inputs", "");
    }
    crate::blob_merge_workspace::verify_source_set(loaded)
        .map_err(|error| BlobMergeBuilderError(error.to_string()))?;

    let plan = adoption
        .output_plan(context, plan)
        .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
    let mut inputs = snapshot_inputs(loaded, adoption);

    for source in loaded.sources.iter().filter(|source| {
        plan.included_mods
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&source.name))
    }) {
        add_source_inputs(&mut inputs, loaded, &plan, source)?;
    }

    let reference_mods: HashSet<String> =
        crate::merge_planner::reference_mods(&plan, &loaded.modules, &loaded.vanilla)
            .map_err(|error| BlobMergeBuilderError(error.to_string()))?
            .into_iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
    remove_unused_source_inputs(&mut inputs, loaded, &plan, &reference_mods);
    add_disabled_reference_inputs(&mut inputs, loaded, &reference_mods);

    if plan.needs_compilation() {
        if let Some(progress) = progress {
            progress("Preparing required compilation", "");
        }
    }

    let references = compiler_references(
        loaded,
        &loaded
            .sources
            .iter()
            .filter(|source| reference_mods.contains(&source.name.to_ascii_lowercase()))
            .cloned()
            .collect::<Vec<_>>(),
    )?;
    let (placement_name, placement_priority) =
        crate::compiled_output_placement::for_merge(loaded, &plan)
            .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
    refuse_unowned_outputs(loaded, adoption, context, &plan)?;
    let cached_compilation = reusable_compilation(loaded, &plan);

    let mut unique_inputs: Vec<MergeInputFile> = Vec::new();
    for input in inputs {
        if !unique_inputs
            .iter()
            .any(|added| added.path.eq_ignore_ascii_case(&input.path))
        {
            unique_inputs.push(input);
        }
    }

    {
        fn noop(_stage: MergeBuildStage) {}
        let mut stage_callback: Box<dyn FnMut(MergeBuildStage)> = match progress {
            Some(callback) => Box::new(move |stage: MergeBuildStage| {
                callback(stage_text(stage), "");
            }),
            None => Box::new(noop),
        };
        crate::merge_build::build(
            &plan,
            choices,
            &loaded.vanilla_directory,
            &references.0,
            output,
            &loaded.mods_directory,
            &unique_inputs,
            placement_priority,
            loaded.settings_hash.clone(),
            cancellation,
            Some(&placement_name),
            plan.needs_compilation() && placement_priority.is_none(),
            Some(&loaded.loose_mod_name),
            loaded.inventory_path.is_some(),
            cached_compilation.as_ref(),
            Some(&references.1),
            Some(&mut stage_callback),
        )
        .map_err(|error| BlobMergeBuilderError(error.to_string()))
    }
}

/// The C# `MergeBuilder` stage messages, mapped through the stage enum.
pub fn stage_text(stage: MergeBuildStage) -> &'static str {
    match stage {
        MergeBuildStage::VerifyInputs => "Checking merge inputs",
        MergeBuildStage::WriteLooseScripts => "Writing merged loose scripts",
        MergeBuildStage::ReuseCompiledScripts => "Reusing unchanged compiled scripts",
        MergeBuildStage::CompileScripts => "Compiling required scripts",
        _ => "Preparing merge inventory",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeBuilderError(pub String);

impl std::fmt::Display for BlobMergeBuilderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for BlobMergeBuilderError {}

/// `BlobMergeBuilder.SnapshotInputs`: the verified snapshot inputs without
/// redirected reads and without outputs the adoption already owns.
fn snapshot_inputs(loaded: &LoadedBlobMerge, adoption: &BlobMergeAdoption) -> Vec<MergeInputFile> {
    let adopted_outputs: HashSet<String> = adoption
        .merges
        .iter()
        .map(|merge| {
            Path::new(&loaded.mods_directory)
                .join(&loaded.loose_mod_name)
                .join("content")
                .join("scripts")
                .join(&merge.relative_path)
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase()
        })
        .collect();

    loaded
        .snapshot
        .iter()
        .filter(|input| {
            input.read_path.is_none()
                && !adopted_outputs.contains(&input.path.replace('\\', "/").to_ascii_lowercase())
        })
        .cloned()
        .collect()
}

/// `BlobMergeBuilder.AddSourceInputs`.
fn add_source_inputs(
    inputs: &mut Vec<MergeInputFile>,
    loaded: &LoadedBlobMerge,
    plan: &MergePlan,
    source: &BlobMergeSource,
) -> Result<(), BlobMergeBuilderError> {
    let scripts = Path::new(&source.directory).join("content").join("scripts");

    if source.is_mod_io {
        return Err(BlobMergeBuilderError(
            "Mod.io sources are read-only and cannot be merged.".to_owned(),
        ));
    }

    let paths = recorded_paths(loaded, plan, source, &scripts);

    if source.blobs.is_empty() {
        inputs.retain(|input| {
            !crate::blob_merge_workspace::is_inside(&scripts.to_string_lossy(), &input.path)
                || paths
                    .iter()
                    .any(|path| path.eq_ignore_ascii_case(&input.path))
        });
    }

    for path in paths {
        let read_path = loaded.read_path(&path);
        let snapshot_input = inputs
            .iter()
            .find(|input| input.path.eq_ignore_ascii_case(&path))
            .cloned();
        let hash = match snapshot_input {
            Some(input) => input.sha256,
            None => {
                hash_file(&read_path).map_err(|error| BlobMergeBuilderError(error.to_string()))?
            }
        };

        inputs.retain(|input| !input.path.eq_ignore_ascii_case(&path));
        let suppress = must_suppress(loaded, plan, source, &path);

        inputs.push(MergeInputFile {
            path: path.clone(),
            sha256: hash,
            suppressed_path: if suppress {
                Some(format!("{}.smr-disabled", path))
            } else {
                None
            },
            read_path: if read_path.eq_ignore_ascii_case(&path) {
                None
            } else {
                Some(read_path)
            },
        });
    }

    Ok(())
}

/// `BlobMergeBuilder.RecordedPaths`: a blob represents the mod's whole
/// compiled source; for loose mods, record only the files used by this plan.
fn recorded_paths(
    loaded: &LoadedBlobMerge,
    plan: &MergePlan,
    source: &BlobMergeSource,
    scripts: &Path,
) -> Vec<String> {
    if !source.blobs.is_empty() || plan.source_files.is_none() {
        let loose_scripts: Vec<String> = loaded
            .source_paths
            .get(&source.name)
            .map(|paths| {
                paths
                    .iter()
                    .filter(|path| path.to_ascii_lowercase().ends_with(".ws"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        return source
            .blobs
            .iter()
            .chain(loose_scripts.iter())
            .cloned()
            .collect();
    }

    let source_files = plan.source_files.as_ref().unwrap();
    let mut paths: Vec<String> = source_files
        .iter()
        .filter(|file| file.mod_name.eq_ignore_ascii_case(&source.name))
        .map(|file| {
            safe_path(scripts, &file.path)
                .unwrap_or_else(|_| scripts.join(&file.path))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    paths.sort_by_key(|path| path.to_ascii_lowercase());
    paths.dedup();
    paths
}

/// `BlobMergeBuilder.RemoveUnusedSourceInputs`.
fn remove_unused_source_inputs(
    inputs: &mut Vec<MergeInputFile>,
    loaded: &LoadedBlobMerge,
    plan: &MergePlan,
    reference_mods: &HashSet<String>,
) {
    let unused: Vec<&BlobMergeSource> = loaded
        .sources
        .iter()
        .filter(|source| {
            !plan
                .included_mods
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&source.name))
                && !reference_mods.contains(&source.name.to_ascii_lowercase())
        })
        .collect();

    inputs.retain(|input| {
        !unused
            .iter()
            .any(|source| crate::blob_merge_workspace::is_inside(&source.directory, &input.path))
    });
}

/// `BlobMergeBuilder.AddDisabledReferenceInputs`: reference files disabled by
/// an earlier merge still affect compilation and need to be tracked.
fn add_disabled_reference_inputs(
    inputs: &mut Vec<MergeInputFile>,
    loaded: &LoadedBlobMerge,
    reference_mods: &HashSet<String>,
) {
    let references: Vec<&BlobMergeSource> = loaded
        .sources
        .iter()
        .filter(|source| reference_mods.contains(&source.name.to_ascii_lowercase()))
        .collect();

    for input in loaded
        .snapshot
        .iter()
        .filter(|input| input.read_path.is_some())
    {
        let is_recorded = inputs
            .iter()
            .any(|added| added.path.eq_ignore_ascii_case(&input.path));
        let is_in_reference = references
            .iter()
            .any(|source| crate::blob_merge_workspace::is_inside(&source.directory, &input.path));

        if !is_recorded && is_in_reference {
            inputs.push(input.clone());
        }
    }
}

/// `BlobMergeBuilder.RefuseUnownedOutputs`: only replace files recorded as
/// outputs of this merge or an ordinary merge it includes.
fn refuse_unowned_outputs(
    loaded: &LoadedBlobMerge,
    adoption: &BlobMergeAdoption,
    context: &BlobMergeAdoptionContext<'_>,
    plan: &MergePlan,
) -> Result<(), BlobMergeBuilderError> {
    let replaceable_outputs = adoption.replaceable_outputs(context);

    for file in plan.files.iter().filter(|file| !file.compile) {
        let path = format!("{}/content/scripts/{}", loaded.loose_mod_name, file.path);
        // The C# looks the path up with its separators converted to the OS
        // form; the inventory keys are written that way too.
        let candidate = path.replace('/', std::path::MAIN_SEPARATOR_STR);

        if replaceable_outputs.contains_key(&candidate.to_ascii_lowercase()) {
            continue;
        }

        let physical_path = safe_path(&loaded.mods_directory, &path)
            .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
        if physical_path.exists() || physical_path.is_dir() {
            return Err(BlobMergeBuilderError(format!(
                "An existing merge already owns {0}. Remove that merge before rebuilding.",
                path
            )));
        }
    }

    Ok(())
}

/// `BlobMergeBuilder.ReusableCompilation`: reuse the previous blob only when
/// its saved compile key still matches this plan.
fn reusable_compilation(loaded: &LoadedBlobMerge, plan: &MergePlan) -> Option<MergeInputFile> {
    if !plan.needs_compilation() {
        return None;
    }
    let previous = loaded.previous.as_ref()?;

    let key_path = crate::blob_merge_transaction::workspace_path(
        loaded.state_file.as_deref()?,
        &previous.manifest.id,
    )
    .join("compilation.key");
    let blob = previous
        .manifest
        .outputs
        .iter()
        .find(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"))?;

    let blob_path = safe_path(&loaded.mods_directory, &blob.path).ok()?;

    if !blob_path.exists()
        || !key_path.exists()
        || std::fs::read_to_string(&key_path).unwrap_or_default() != compilation_key(loaded, plan)
    {
        return None;
    }

    Some(MergeInputFile {
        path: blob_path.to_string_lossy().into_owned(),
        sha256: blob.sha256.clone(),
        suppressed_path: None,
        read_path: None,
    })
}

/// `BlobMergeBuilder.MustSuppress`: disable the original blobs so their
/// definitions do not run alongside the merged result. Loose files can stay
/// active when the new file overrides the same path; annotations and added
/// files need explicit disabling.
pub fn must_suppress(
    loaded: &LoadedBlobMerge,
    plan: &MergePlan,
    source: &BlobMergeSource,
    path: &str,
) -> bool {
    if path.to_ascii_lowercase().ends_with(".rsblob") {
        return true;
    }

    let scripts = Path::new(&source.directory).join("content").join("scripts");
    let relative = normalized_path(
        &Path::new(path)
            .strip_prefix(&scripts)
            .map(|relative| relative.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_owned()),
    );

    if plan
        .files
        .iter()
        .any(|file| !file.compile && is_same_script(&file.path, &relative))
    {
        return false;
    }

    if !source.blobs.is_empty() {
        return true;
    }

    let original = loaded
        .modules
        .iter()
        .find(|module| module.name.eq_ignore_ascii_case(&source.name))
        .and_then(|module| {
            module
                .files
                .iter()
                .find(|file| is_same_script(&file.path, &relative))
        });

    if original.is_some_and(|file| file.items.iter().any(is_annotated)) {
        return true;
    }

    !loaded
        .vanilla
        .iter()
        .any(|file| is_same_script(&file.path, &relative))
}

/// `BlobMergeBuilder.IsAnnotated`.
pub fn is_annotated(item: &Item) -> bool {
    match item {
        Item::ClassItem(class) => {
            class
                .methods
                .iter()
                .any(|method| method.annotation.is_some())
                || class.fields.iter().any(|field| field.annotation.is_some())
        }
        Item::FunctionItem(function) => function.annotation.is_some(),
        Item::FieldItem(field) => field.annotation.is_some(),
        _ => false,
    }
}

/// `BlobMergeBuilder.CompilationKey`: the identity of everything a rebuild
/// would compile. The C# hashes the compiler assembly location for the
/// engine identity; the Rust engine uses its engine fingerprint (a documented
/// platform difference).
pub fn compilation_key(loaded: &LoadedBlobMerge, plan: &MergePlan) -> String {
    let references: HashSet<String> =
        crate::merge_planner::reference_mods(plan, &loaded.modules, &loaded.vanilla)
            .unwrap_or_default()
            .into_iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
    let required_loose: HashSet<String> =
        crate::merge_planner::loose_compilation_references(plan, &loaded.modules, &loaded.vanilla)
            .unwrap_or_default()
            .into_iter()
            .map(|file| file.path)
            .collect();

    let compiled_files: Vec<serde_json::Value> = plan
        .files
        .iter()
        .filter(|file| file.compile || required_loose.contains(&file.path))
        .map(|file| {
            let types: Vec<serde_json::Value> = file
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::ClassItem(class) => Some(class_json(class)),
                    _ => None,
                })
                .collect();
            let functions: Vec<serde_json::Value> = file
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::FunctionItem(function) => Some(serde_json::json!({
                        "Name": function.name,
                        "CompiledFlags": function.compiled_flags,
                    })),
                    _ => None,
                })
                .collect();
            serde_json::json!({
                "Path": file.path,
                "Source": file.source().unwrap_or_default(),
                "Types": types,
                "Functions": functions,
            })
        })
        .collect();

    let compile_inputs: Vec<serde_json::Value> = loaded
        .snapshot
        .iter()
        .filter(|input| {
            crate::blob_merge_workspace::is_inside(&loaded.vanilla_directory, &input.path)
                || loaded.sources.iter().any(|source| {
                    references.contains(&source.name.to_ascii_lowercase())
                        && crate::blob_merge_workspace::is_inside(&source.directory, &input.path)
                })
        })
        .map(|input| serde_json::json!({ "Path": input.path, "Sha256": input.sha256 }))
        .collect();

    let source = serde_json::json!({
        "Compiler": crate::blob_merge_check_cache::engine_fingerprint(),
        "Files": compiled_files,
        "Inputs": compile_inputs,
    });

    hash_bytes(serde_json::to_vec(&source).unwrap_or_default().as_slice())
}

fn class_json(class: &ClassDecl) -> serde_json::Value {
    let functions: Vec<serde_json::Value> = class
        .methods
        .iter()
        .map(|method| {
            serde_json::json!({ "Name": method.name, "CompiledFlags": method.compiled_flags })
        })
        .collect();
    serde_json::json!({
        "RequiresBinaryDefaults": class.requires_binary_defaults,
        "BinaryDefaults": class
            .binary_defaults
            .iter()
            .map(|default| default.property.clone())
            .collect::<Vec<_>>(),
        "Functions": functions,
    })
}

/// `BlobMergeBuilder.CompilerReferences`: disabled files and saved ordinary
/// merges may have no active path to read; pass their parsed source directly.
pub fn compiler_references(
    loaded: &LoadedBlobMerge,
    sources: &[BlobMergeSource],
) -> Result<(Vec<PathBuf>, Vec<SourceFile>), BlobMergeBuilderError> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut declarations: Vec<SourceFile> = Vec::new();

    for source in sources {
        let scripts = Path::new(&source.directory).join("content").join("scripts");

        if !source.blobs.is_empty() {
            for blob in &source.blobs {
                let read_path = loaded.read_path(blob);
                if read_path.eq_ignore_ascii_case(blob) {
                    paths.push(PathBuf::from(blob));
                } else {
                    let bytes = std::fs::read(&read_path)
                        .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
                    let declaration =
                        wscompiler_core::blob_references::read_bytes(&bytes, blob.clone())
                            .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
                    declarations.push(declaration);
                }
            }
        } else if source.is_existing_loose_merge || has_disabled_files(loaded, source) {
            if let Some(module) = loaded
                .modules
                .iter()
                .find(|module| module.name.eq_ignore_ascii_case(&source.name))
            {
                for file in &module.files {
                    let text = wscompiler_core::recovery::write_source(&file.items)
                        .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
                    let items = wscompiler_core::parser::Parser::parse_source(&text, true)
                        .map_err(|error| BlobMergeBuilderError(error.message))?;
                    declarations.push(SourceFile::new(file.path.clone(), items));
                }
            }
        } else if scripts.is_dir() {
            paths.push(scripts);
        }
    }

    Ok((paths, declarations))
}

fn has_disabled_files(loaded: &LoadedBlobMerge, source: &BlobMergeSource) -> bool {
    let prefix = format!(
        "{}/",
        source.directory.replace('\\', "/").trim_end_matches('/')
    );
    loaded.source_reads.keys().any(|path| {
        path.replace('\\', "/")
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    })
}

fn is_same_path(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

fn is_same_script(left: &str, right: &str) -> bool {
    is_same_path(&normalized_path(left), &normalized_path(right))
}

fn normalized_path(path: &str) -> String {
    path.replace('\\', "/")
}

/// The `SavedMergeFile` inputs used by the compiled plan, for callers that
/// need to verify the source set before building.
pub fn verify_inputs_before_build(
    loaded: &LoadedBlobMerge,
    plan: &MergePlan,
) -> Result<(), BlobMergeBuilderError> {
    let inputs: Vec<MergeInputFile> = loaded.snapshot.clone();
    crate::merge_build::verify_inputs(&inputs)
        .map_err(|error| BlobMergeBuilderError(error.to_string()))?;
    let _ = plan;
    Ok(())
}

/// `PlannedFile` path access helper used by tests.
pub fn planned_paths(plan: &MergePlan) -> Vec<String> {
    plan.files.iter().map(|file| file.path.clone()).collect()
}

/// Reference to a planned file for override construction.
pub fn planned_file_path(file: &PlannedFile) -> &str {
    &file.path
}

/// The unused `AppliedBlobMerge` import guard: previous-merge reuse reads the
/// applied record through `ReusableCompilation`.
pub fn previous_manifest_id(previous: Option<&AppliedBlobMerge>) -> Option<String> {
    previous.map(|applied| applied.manifest.id.clone())
}

/// Public alias for `is_same_path` used by sibling modules.
pub fn paths_equal(left: &str, right: &str) -> bool {
    is_same_path(left, right)
}

/// Public alias for `verify_source_set_inputs` compatibility.
pub fn verify_snapshot_inputs(loaded: &LoadedBlobMerge) -> Result<(), BlobMergeBuilderError> {
    crate::merge_build::verify_inputs(&loaded.snapshot)
        .map_err(|error| BlobMergeBuilderError(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::merge_plan::MergeModule;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-builder-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn loose_source(name: &str, directory: &str) -> BlobMergeSource {
        BlobMergeSource {
            name: name.to_owned(),
            directory: directory.to_owned(),
            is_mod_io: false,
            blobs: Vec::new(),
            is_existing_loose_merge: false,
            state_known: true,
        }
    }

    #[test]
    fn stage_text_maps_the_build_stages() {
        assert_eq!(
            stage_text(MergeBuildStage::VerifyInputs),
            "Checking merge inputs"
        );
        assert_eq!(
            stage_text(MergeBuildStage::WriteLooseScripts),
            "Writing merged loose scripts"
        );
        assert_eq!(
            stage_text(MergeBuildStage::ReuseCompiledScripts),
            "Reusing unchanged compiled scripts"
        );
        assert_eq!(
            stage_text(MergeBuildStage::CompileScripts),
            "Compiling required scripts"
        );
        assert_eq!(
            stage_text(MergeBuildStage::SaveManifest),
            "Preparing merge inventory"
        );
    }

    #[test]
    fn must_suppress_follows_blobs_overrides_and_annotations() {
        let root = unique_root("suppress");
        let directory = root.join("modA");
        let scripts = directory.join("content").join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();

        let mut loaded = LoadedBlobMerge::default();
        loaded.vanilla = vec![SourceFile::new(
            "game/plain.ws",
            wscompiler_core::parser::Parser::parse_source("class Plain {}", false).unwrap(),
        )];
        loaded.modules = vec![MergeModule {
            name: "modA".to_owned(),
            files: vec![
                SourceFile::new(
                    "game/plain.ws",
                    wscompiler_core::parser::Parser::parse_source("class Plain {}", false).unwrap(),
                ),
                SourceFile::new(
                    "game/annotated.ws",
                    wscompiler_core::parser::Parser::parse_source(
                        "@addMethod(CR4Player) function Added() {}",
                        false,
                    )
                    .unwrap(),
                ),
            ],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }];
        loaded.source_paths.insert(
            "modA".to_owned(),
            vec![
                scripts.join("game/plain.ws").to_string_lossy().into_owned(),
                scripts
                    .join("game/annotated.ws")
                    .to_string_lossy()
                    .into_owned(),
                scripts.join("game/added.ws").to_string_lossy().into_owned(),
            ],
        );
        let source = loose_source("modA", &directory.to_string_lossy());

        // Compiled outputs are always suppressed.
        assert!(must_suppress(
            &loaded,
            &MergePlan::default(),
            &source,
            "modA/content/precompiled.rsblob"
        ));

        // A loose file the plan rewrites stays active.
        let mut plan = MergePlan::default();
        plan.files.push(crate::merge_plan::PlannedFile {
            path: "game/plain.ws".to_owned(),
            items: Vec::new(),
            compile: false,
            owners: vec!["modA".to_owned()],
        });
        assert!(!must_suppress(
            &loaded,
            &plan,
            &source,
            &scripts.join("game/plain.ws").to_string_lossy()
        ));

        // An annotated original needs explicit disabling.
        assert!(must_suppress(
            &loaded,
            &plan,
            &source,
            &scripts.join("game/annotated.ws").to_string_lossy()
        ));

        // A file the vanilla tree does not know needs explicit disabling.
        assert!(must_suppress(
            &loaded,
            &plan,
            &source,
            &scripts.join("game/added.ws").to_string_lossy()
        ));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn compiler_references_read_blobs_and_loose_directories() {
        let root = unique_root("references");
        let directory = root.join("modA");
        let scripts = directory.join("content").join("scripts");
        std::fs::create_dir_all(scripts.join("game")).unwrap();
        std::fs::write(scripts.join("game/a.ws"), b"class A {}").unwrap();

        // A plain loose source contributes its scripts directory.
        let loaded = LoadedBlobMerge::default();
        let (paths, declarations) = compiler_references(
            &loaded,
            &[loose_source("modA", &directory.to_string_lossy())],
        )
        .unwrap();
        assert_eq!(paths.len(), 1);
        assert!(paths[0].ends_with("content/scripts"));
        assert!(declarations.is_empty());

        // An existing loose merge contributes its parsed declarations.
        let mut loaded = LoadedBlobMerge::default();
        loaded.modules = vec![MergeModule {
            name: "modA".to_owned(),
            files: vec![SourceFile::new(
                "game/a.ws",
                wscompiler_core::parser::Parser::parse_source("class A extends CObject {}", false)
                    .unwrap(),
            )],
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        }];
        let mut source = loose_source("modA", &directory.to_string_lossy());
        source.is_existing_loose_merge = true;
        let (paths, declarations) = compiler_references(&loaded, &[source]).unwrap();
        assert!(paths.is_empty());
        assert_eq!(declarations.len(), 1);
        assert!(declarations[0]
            .items
            .iter()
            .any(|item| matches!(item, Item::ClassItem(_))));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn snapshot_inputs_exclude_redirected_reads_and_adopted_outputs() {
        let mut loaded = LoadedBlobMerge::default();
        loaded.snapshot = vec![
            MergeInputFile::new("game/a.ws", "hash1"),
            MergeInputFile::new("game/b.ws", "hash2"),
        ];
        loaded.snapshot[1].read_path = Some("saved/b.ws".to_owned());

        let adoption = BlobMergeAdoption::default();
        assert_eq!(snapshot_inputs(&loaded, &adoption).len(), 1);
    }

    #[test]
    fn compilation_key_reacts_to_plan_and_input_changes() {
        let root = unique_root("key");
        let mut loaded = LoadedBlobMerge::default();
        loaded.vanilla_directory = root.to_string_lossy().into_owned();
        loaded.snapshot = vec![MergeInputFile::new(
            root.join("game/a.ws").to_string_lossy(),
            "hash1",
        )];
        let mut plan = MergePlan::default();
        plan.files.push(crate::merge_plan::PlannedFile {
            path: "game/a.ws".to_owned(),
            items: wscompiler_core::parser::Parser::parse_source("class A {}", false).unwrap(),
            compile: true,
            owners: vec!["modA".to_owned()],
        });

        let key = compilation_key(&loaded, &plan);
        assert!(!key.is_empty());

        // The key includes the written source text of every compiled file.
        let mut changed = plan.clone();
        changed.files[0].items =
            wscompiler_core::parser::Parser::parse_source("class A { var x: int; }", false)
                .unwrap();
        assert_ne!(key, compilation_key(&loaded, &changed));
        changed.files[0].items =
            wscompiler_core::parser::Parser::parse_source("class A { function Run() {} }", false)
                .unwrap();
        assert_ne!(
            compilation_key(&loaded, &changed),
            compilation_key(&loaded, &plan)
        );

        let mut other_inputs = LoadedBlobMerge::default();
        other_inputs.vanilla_directory = loaded.vanilla_directory.clone();
        other_inputs.snapshot = vec![MergeInputFile::new(
            root.join("game/a.ws").to_string_lossy(),
            "hash2",
        )];
        assert_ne!(key, compilation_key(&other_inputs, &plan));

        std::fs::remove_dir_all(&root).unwrap();
    }
}
