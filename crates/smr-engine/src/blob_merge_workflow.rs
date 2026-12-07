//! Blob-merge workflow execution.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeWorkflow.cs`. It
//! runs a blob merge from conflict decisions through validation and
//! installation of the result. The C# `Run` returns null on cancellation;
//! the Rust engine returns `Ok(None)`. The KDiff3 text-merge callback is
//! supplied by the host, exactly like the C# delegate.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use wscompiler_core::ast::SourceFile;

use crate::blob_comparison::{BlobMergeComparisonContext, BlobMergeComparisonFiles};
use crate::blob_merge_adoption::{BlobMergeAdoption, BlobMergeAdoptionContext};
use crate::blob_merge_builder::{compilation_key, BlobMergeBuilderError};
use wscompiler_core::compile_problem::Diagnostic;

/// The compile-error JSON shape written by `merge_build`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DiagnosticJson {
    severity: String,
    code: String,
    file: Option<String>,
    line: i32,
    message: String,
}
use crate::blob_merge_history::{BlobMergeHistory, SavedMergeFile};
use crate::blob_merge_planning::WrapperConflictFile;
use crate::blob_merge_transaction::AppliedBlobMerge;
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_build::{safe_path, MergeBuildResult};
use crate::merge_plan::{MergeChoice, MergeOption, MergePlan, PlannedFile};
use crate::workflow_contracts::TextMergeSource;

/// The text-merge callback: first source, second source, the common original,
/// the output path and whether file links should be followed. Zero means
/// success, mirroring the C# `Func<FileMerger.MergeSource, …, int>` delegate.
pub type TextMergeFn<'a> =
    &'a mut dyn FnMut(&TextMergeSource, &TextMergeSource, Option<&Path>, &Path, bool) -> i32;

/// `BlobMergeWorkflow.Run`: cancellation returns `Ok(None)`. The work
/// directory must be new; cleanup is attempted on exit. Validation errors are
/// reported through `BlobMergeWorkflowError` with the diagnostic details.
#[allow(clippy::too_many_arguments)]
pub fn run(
    loaded: &mut LoadedBlobMerge,
    selected: &HashSet<String>,
    work: &Path,
    state: &str,
    merge: TextMergeFn<'_>,
    progress: Option<&dyn Fn(&str)>,
    game_running: Option<&dyn Fn() -> bool>,
    stages: Option<&dyn Fn(&str, &str)>,
    conflicts: &[WrapperConflictFile],
    prepared_plan: Option<&MergePlan>,
    plan_cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
) -> Result<Option<AppliedBlobMerge>, BlobMergeWorkflowError> {
    let game_running = game_running.unwrap_or(&|| false);
    if game_running() {
        return Err(BlobMergeWorkflowError(
            "Close The Witcher 3 before applying or restoring a merge.".to_owned(),
        ));
    }

    if work.exists() {
        return Err(BlobMergeWorkflowError(
            "The temporary merge directory already exists.".to_owned(),
        ));
    }
    std::fs::create_dir_all(work)
        .map_err(|error| BlobMergeWorkflowError(format!("{}: {}", work.display(), error)))?;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut run = MergeRun::new(
            loaded,
            selected.clone(),
            work.to_path_buf(),
            state.to_owned(),
            merge,
            progress,
            game_running,
            stages,
            conflicts.to_vec(),
        );
        run.execute(prepared_plan, plan_cache)
    }));

    // Cleanup is attempted on exit; failures are harmless.
    if work.exists() {
        let _ = std::fs::remove_dir_all(work);
    }

    match result {
        Ok(inner) => inner,
        Err(panic) => Err(BlobMergeWorkflowError(format!(
            "The merge run failed: {}",
            panic_message(&panic)
        ))),
    }
}

fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown failure".to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeWorkflowError(pub String);

impl std::fmt::Display for BlobMergeWorkflowError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for BlobMergeWorkflowError {}

impl From<crate::blob_merge_validation::BlobMergeValidationError> for BlobMergeWorkflowError {
    fn from(error: crate::blob_merge_validation::BlobMergeValidationError) -> Self {
        BlobMergeWorkflowError(
            crate::blob_merge_validation::BlobMergeValidationError::details(&error),
        )
    }
}

struct MergeRun<'a> {
    work: PathBuf,
    state: String,
    merge: TextMergeFn<'a>,
    progress: Option<&'a dyn Fn(&str)>,
    game_running: &'a dyn Fn() -> bool,
    stages: Option<&'a dyn Fn(&str, &str)>,
    conflicts: Vec<WrapperConflictFile>,
    choices: HashMap<String, MergeChoice>,
    overrides: HashMap<String, PlannedFile>,
    baselines: HashMap<String, PlannedFile>,
    loaded: &'a mut LoadedBlobMerge,
    selected: HashSet<String>,
    plan: MergePlan,
    comparison_context: Option<BlobMergeComparisonContext>,
    comparison_number: u32,
}

impl<'a> MergeRun<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        loaded: &'a mut LoadedBlobMerge,
        selected: HashSet<String>,
        work: PathBuf,
        state: String,
        merge: TextMergeFn<'a>,
        progress: Option<&'a dyn Fn(&str)>,
        game_running: &'a dyn Fn() -> bool,
        stages: Option<&'a dyn Fn(&str, &str)>,
        conflicts: Vec<WrapperConflictFile>,
    ) -> Self {
        Self {
            work,
            state,
            merge,
            progress,
            game_running,
            stages,
            conflicts,
            choices: HashMap::new(),
            overrides: HashMap::new(),
            baselines: HashMap::new(),
            loaded,
            selected,
            plan: MergePlan::default(),
            comparison_context: None,
            comparison_number: 0,
        }
    }

    fn adoption_context(&self) -> BlobMergeAdoptionContext<'_> {
        BlobMergeAdoptionContext {
            loose_mod_name: &self.loaded.loose_mod_name,
            mods_directory: Path::new(&self.loaded.mods_directory),
            inventory_path: self.loaded.inventory_path.as_deref().map(Path::new),
            modules: &self.loaded.modules,
            retained_adoptions: &self.loaded.retained_adoptions,
            previous_outputs: &self.loaded.previous_outputs,
        }
    }

    /// `MergeRun.Execute`.
    fn execute(
        &mut self,
        prepared_plan: Option<&MergePlan>,
        plan_cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    ) -> Result<Option<AppliedBlobMerge>, BlobMergeWorkflowError> {
        if !self.loaded.selected.is_empty() {
            self.selected = self.loaded.selected.clone();
        }
        self.plan = match prepared_plan {
            Some(plan) => plan.clone(),
            None => crate::blob_merge_planning::plan(
                self.loaded,
                &self.selected.iter().cloned().collect::<Vec<_>>(),
                None,
                None,
                None,
                plan_cache,
                self.stages,
            )
            .map_err(BlobMergeWorkflowError)?,
        };
        let mut adoption = BlobMergeAdoption::prepare(
            &self.adoption_context(),
            &self.plan,
            &BlobMergeAdoption::default(),
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        if let Some(stages) = self.stages {
            stages("Reading saved merge choices", "");
        }
        let history = crate::blob_merge_history::load(
            self.loaded,
            &adoption,
            &self.adoption_context(),
            &self.plan,
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;

        if !self.carry_over_saved_decisions(&history) {
            return Ok(None);
        }

        if !self.choices.is_empty() {
            self.plan = crate::blob_merge_planning::plan(
                self.loaded,
                &self.selected.iter().cloned().collect::<Vec<_>>(),
                Some(&self.choices),
                None,
                None,
                plan_cache,
                self.stages,
            )
            .map_err(BlobMergeWorkflowError)?;
        }

        if !self.resolve_conflicts(plan_cache) {
            return Ok(None);
        }

        if self.loaded.previous.is_some() && !self.keep_previous_edits(&history, plan_cache)? {
            return Ok(None);
        }

        if let Some(progress) = self.progress {
            progress(&self.loaded.loose_mod_name);
        }
        adoption = BlobMergeAdoption::prepare(&self.adoption_context(), &self.plan, &adoption)
            .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        self.plan = adoption
            .output_plan(&self.adoption_context(), &self.plan)
            .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;

        let applied = self.build_and_apply(&adoption, &history)?;
        Ok(Some(applied))
    }
}

impl<'a> MergeRun<'a> {
    /// `MergeRun.CarryOverSavedDecisions`: preserve earlier decisions when
    /// their inputs are unchanged. Merge changed inputs into the saved result
    /// so a rebuild keeps the user's previous work.
    fn carry_over_saved_decisions(&mut self, history: &BlobMergeHistory) -> bool {
        let decisions = self.plan.decisions.clone().unwrap_or_default();
        for decision in &decisions {
            let Some(saved) = history
                .decisions
                .iter()
                .find(|entry| entry.decision.key == decision.key)
            else {
                continue;
            };

            let previous_inputs = saved
                .decision
                .inputs
                .as_ref()
                .unwrap_or(&saved.decision.options);
            let changed: Vec<MergeOption> = decision
                .inputs
                .as_ref()
                .unwrap_or(&decision.options)
                .iter()
                .filter(|option| {
                    !previous_inputs.iter().any(|previous| {
                        previous.mod_name == option.mod_name && previous.source == option.source
                    })
                })
                .cloned()
                .collect();
            let manual = saved.decision.options.len() > 1
                || !saved
                    .decision
                    .options
                    .iter()
                    .any(|option| option.source == saved.source);

            if changed.is_empty() && !manual {
                continue;
            }

            let Some(updated) =
                self.compare_changed_inputs(decision, &saved.source, &changed, previous_inputs)
            else {
                return false;
            };

            self.choices.insert(
                decision.key.clone(),
                MergeChoice {
                    option: decision.options[0].id.clone(),
                    edited_source: Some(updated),
                },
            );
        }

        true
    }

    /// `MergeRun.CompareChangedInputs`.
    fn compare_changed_inputs(
        &mut self,
        decision: &crate::merge_plan::MergeConflict,
        current_name: &str,
        changed: &[MergeOption],
        previous_inputs: &[MergeOption],
    ) -> Option<String> {
        let mut current = decision
            .options
            .first()
            .map(|option| option.source.clone())
            .unwrap_or_default();

        for option in changed {
            if option.source == current_name {
                continue;
            }

            let baseline = previous_inputs
                .iter()
                .find(|previous| previous.mod_name == option.mod_name)
                .map(|previous| previous.source.clone())
                .or_else(|| decision.original.clone());
            let Some(updated) = self.compare(
                &current,
                "Current merge",
                option,
                baseline.as_deref(),
                &decision.key,
            ) else {
                return None;
            };

            current = updated;
        }

        Some(current)
    }

    /// `MergeRun.ResolveConflicts`: each answer can change the plan or reveal
    /// required inputs, so conflicts are rechecked after those changes.
    fn resolve_conflicts(
        &mut self,
        plan_cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    ) -> bool {
        loop {
            loop {
                let pending = self
                    .plan
                    .conflicts
                    .iter()
                    .find(|conflict| !self.choices.contains_key(&conflict.key))
                    .cloned();
                let Some(conflict) = pending else {
                    break;
                };
                if !self.resolve_conflict(&conflict, plan_cache) {
                    return false;
                }
            }

            if self.conflicts.is_empty() || !self.plan.needs_compilation() {
                return true;
            }

            let plan = crate::blob_merge_planning::prepare_minimal_selection_loaded(
                self.loaded,
                &self.conflicts,
                self.stages
                    .map(|stages| move |phase: &str, action: &str| stages(phase, action))
                    .as_ref()
                    .map(|callback| callback as &dyn Fn(&str, &str)),
                Some(&self.choices),
                Some(&self.overrides),
                None,
            );
            match plan {
                Ok(plan) => self.plan = plan,
                Err(error) => {
                    // Automatic removal cannot ask for KDiff3 decisions; the
                    // wrapper recovery path reports through the caller.
                    let _ = error;
                    return false;
                }
            }

            if self.loaded.selected == self.selected {
                return true;
            }
            self.selected = self.loaded.selected.clone();
        }
    }

    /// `MergeRun.ResolveConflict`.
    fn resolve_conflict(
        &mut self,
        conflict: &crate::merge_plan::MergeConflict,
        plan_cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    ) -> bool {
        let mut current = conflict.options[0].source.clone();
        let mut name = conflict.options[0].mod_name.clone();

        if let Some(progress) = self.progress {
            progress(&conflict.key);
        }

        for option in conflict.options.iter().skip(1) {
            let Some(edited) = self.compare(
                &current,
                &name,
                option,
                conflict.original.as_deref(),
                &conflict.key,
            ) else {
                return false;
            };

            current = edited;
            name = "Current merge".to_owned();
        }

        self.choices.insert(
            conflict.key.clone(),
            MergeChoice {
                option: conflict.options[0].id.clone(),
                edited_source: Some(current),
            },
        );
        match crate::blob_merge_planning::plan(
            self.loaded,
            &self.selected.iter().cloned().collect::<Vec<_>>(),
            Some(&self.choices),
            Some(&self.overrides),
            None,
            plan_cache,
            self.stages,
        ) {
            Ok(plan) => self.plan = plan,
            Err(_) => return false,
        }

        true
    }
}

impl<'a> MergeRun<'a> {
    /// `MergeRun.Compare`: write the comparison files and call the host's
    /// text-merge callback.
    fn compare(
        &mut self,
        current: &str,
        name: &str,
        option: &MergeOption,
        original: Option<&str>,
        key: &str,
    ) -> Option<String> {
        if let Some(progress) = self.progress {
            progress(&option.mod_name);
        }
        if let Some(stages) = self.stages {
            stages(
                "Merging script changes—waiting for KDiff3",
                &option.mod_name,
            );
        }
        if self.comparison_context.is_none() {
            let sources = self
                .loaded
                .vanilla
                .iter()
                .chain(
                    self.loaded
                        .modules
                        .iter()
                        .flat_map(|module| module.files.iter()),
                )
                .cloned()
                .collect::<Vec<_>>();
            self.comparison_context = Some(BlobMergeComparisonContext::new(&sources));
        }

        let comparison =
            BlobMergeComparisonFiles::new(&self.work, self.comparison_number, None).ok()?;
        self.comparison_number += 1;

        std::fs::write(comparison.first(), current).ok()?;
        std::fs::write(comparison.second(), &option.source).ok()?;
        let vanilla_path = if let Some(original) = original {
            std::fs::write(comparison.original(), original).ok()?;
            Some(comparison.original())
        } else {
            None
        };

        let label = self
            .comparison_context
            .as_ref()
            .map(|context| context.label(name, key))
            .unwrap_or_else(|| name.to_owned());
        let first_source = TextMergeSource {
            path: comparison.first(),
            mod_name: label,
        };
        let second_source = TextMergeSource {
            path: comparison.second(),
            mod_name: option.mod_name.clone(),
        };

        let outcome = (self.merge)(
            &first_source,
            &second_source,
            vanilla_path.as_deref(),
            &comparison.output(),
            false,
        );
        if outcome != 0 || !comparison.output().exists() {
            return None;
        }

        std::fs::read_to_string(comparison.output()).ok()
    }
}

impl<'a> MergeRun<'a> {
    /// `MergeRun.KeepPreviousEdits`: loose-file edits can be merged into the
    /// new result. An externally edited blob cannot be handled that way, so
    /// stop to preserve it.
    fn keep_previous_edits(
        &mut self,
        history: &BlobMergeHistory,
        plan_cache: &mut crate::merge_plan_persistence::PersistentExecutionPlanCache,
    ) -> Result<bool, BlobMergeWorkflowError> {
        let previous = self.loaded.previous.as_ref().unwrap();
        let manifest = previous.manifest.clone();
        let previous_workspace =
            crate::blob_merge_transaction::workspace_path(&self.state, &manifest.id);
        let prefix = format!("{}/content/scripts/", manifest.loose_mod);
        let mut edited_files: HashMap<String, SavedMergeFile> = HashMap::new();

        for output in manifest
            .outputs
            .iter()
            .filter(|output| output.path.to_ascii_lowercase().ends_with(".rsblob"))
        {
            if self.is_edited_output(&output.path, &output.sha256) {
                return Err(BlobMergeWorkflowError(
                    "The compiled merge was edited outside Script Merger. Preserve those changes before rebuilding it."
                        .to_owned(),
                ));
            }
        }

        for file in history.files.iter().filter(|file| file.manual) {
            edited_files.insert(file.path.clone(), file.clone());
        }

        for output in manifest.outputs.iter().filter(|output| {
            output.path.to_ascii_lowercase().ends_with(".ws")
                && self.is_edited_output(&output.path, &output.sha256)
        }) {
            let relative = output.path.replace('\\', "/")[prefix.len()..].to_owned();
            edited_files
                .entry(relative.clone())
                .or_insert_with(|| SavedMergeFile {
                    path: relative,
                    compile: false,
                    owners: output.mods.clone().unwrap_or_else(|| manifest.mods.clone()),
                    inputs: Vec::new(),
                    manual: false,
                });
        }

        for file in edited_files.values().cloned().collect::<Vec<_>>() {
            if !self.keep_edited_file(&file, &previous_workspace, &prefix)? {
                return Ok(false);
            }
        }

        if self.overrides.is_empty() {
            return Ok(true);
        }

        self.plan = crate::blob_merge_planning::plan(
            self.loaded,
            &self.selected.iter().cloned().collect::<Vec<_>>(),
            Some(&self.choices),
            Some(&self.overrides),
            None,
            plan_cache,
            self.stages,
        )
        .map_err(BlobMergeWorkflowError)?;

        Ok(self.resolve_conflicts(plan_cache))
    }

    /// `MergeRun.IsEditedOutput`.
    fn is_edited_output(&self, path: &str, recorded_hash: &str) -> bool {
        self.loaded
            .previous_outputs
            .get(path)
            .is_some_and(|hash| !hash.is_empty() && hash != recorded_hash)
    }

    /// `MergeRun.KeepEditedFile`.
    fn keep_edited_file(
        &mut self,
        file: &SavedMergeFile,
        previous_workspace: &Path,
        prefix: &str,
    ) -> Result<bool, BlobMergeWorkflowError> {
        let public_file = safe_path(
            Path::new(&self.loaded.mods_directory),
            format!("{prefix}{}", file.path),
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        let stored = safe_path(
            previous_workspace,
            format!(
                "{}/{}",
                if file.compile { "compiled" } else { "loose" },
                file.path
            ),
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        let actual = if public_file.exists() {
            std::fs::read_to_string(&public_file)
                .map_err(|error| BlobMergeWorkflowError(error.to_string()))?
        } else {
            std::fs::read_to_string(&stored)
                .map_err(|error| BlobMergeWorkflowError(error.to_string()))?
        };
        let next = self
            .plan
            .files
            .iter()
            .find(|planned| planned.path.eq_ignore_ascii_case(&file.path))
            .cloned()
            .unwrap_or_else(|| PlannedFile {
                path: file.path.clone(),
                items: Vec::new(),
                compile: file.compile,
                owners: file.owners.clone(),
            });
        let baseline = safe_path(
            previous_workspace,
            format!(
                "{}/{}",
                if file.manual { "base" } else { "loose" },
                file.path
            ),
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        let original = self.original_text(&baseline, &file.path);
        let next_source = next.source().map_err(BlobMergeWorkflowError)?;
        let edited = if original.as_deref() == Some(next_source.as_str()) {
            Some(actual)
        } else {
            self.compare(
                &actual,
                "Current merge",
                &MergeOption {
                    id: format!("file:{}", file.path),
                    mod_name: "Updated scripts".to_owned(),
                    source: next_source.clone(),
                },
                original.as_deref(),
                &format!("file:{}", file.path),
            )
        };

        let Some(edited) = edited else {
            return Ok(false);
        };

        let items = wscompiler_core::parser::Parser::parse_source(&edited, false)
            .map_err(|error| BlobMergeWorkflowError(error.message))?;
        self.overrides.insert(
            file.path.clone(),
            PlannedFile {
                path: file.path.clone(),
                items,
                compile: next.compile,
                owners: next.owners.clone(),
            },
        );
        self.baselines.insert(file.path.clone(), next);

        Ok(true)
    }

    /// `MergeRun.OriginalText`.
    fn original_text(&self, baseline: &Path, relative_path: &str) -> Option<String> {
        if let Ok(text) = std::fs::read_to_string(baseline) {
            return Some(text);
        }

        self.loaded
            .vanilla
            .iter()
            .find(|source| source.path.eq_ignore_ascii_case(relative_path))
            .map(|source| {
                wscompiler_core::recovery::write_source(&source.items).unwrap_or_default()
            })
    }
}

impl<'a> MergeRun<'a> {
    /// `MergeRun.BuildAndApply`: save recovery data before applying the
    /// build, and check that the game is closed again before writing to Mods.
    fn build_and_apply(
        &mut self,
        adoption: &BlobMergeAdoption,
        history: &BlobMergeHistory,
    ) -> Result<AppliedBlobMerge, BlobMergeWorkflowError> {
        let workspace = self.work.join("sources");
        let build_folder = self.work.join("output");

        if let Some(stages) = self.stages {
            stages("Saving merge recovery information", "");
        }
        crate::blob_merge_history::save(
            &workspace,
            self.loaded,
            adoption,
            &self.adoption_context(),
            &self.plan,
            &self.choices,
            Some(&self.baselines),
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;

        if self.plan.needs_compilation() {
            std::fs::write(
                workspace.join("compilation.key"),
                compilation_key(self.loaded, &self.plan),
            )
            .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        }

        let cancellation = wscompiler_core::CancellationToken::new();
        if let Some(stages) = self.stages {
            stages("DBG before build", "");
        }
        let output_merge = match crate::blob_merge_builder::build(
            self.loaded,
            adoption,
            &self.adoption_context(),
            &self.plan,
            &self.choices,
            &build_folder,
            self.stages,
            &cancellation,
        ) {
            Ok(output_merge) => output_merge,
            Err(error) => {
                let errors_path = build_folder.join("compile-errors.json");
                if errors_path.exists() {
                    if let Ok(text) = std::fs::read_to_string(&errors_path) {
                        if let Ok(diagnostics) = serde_json::from_str::<Vec<DiagnosticJson>>(&text)
                        {
                            return Err(BlobMergeWorkflowError(
                                crate::blob_merge_validation::BlobMergeValidationError {
                                    diagnostics: diagnostics
                                        .into_iter()
                                        .map(|value| Diagnostic {
                                            severity: value.severity,
                                            code: value.code,
                                            file: value.file,
                                            line: value.line,
                                            message: value.message,
                                        })
                                        .collect(),
                                }
                                .details(),
                            ));
                        }
                    }
                }
                return Err(BlobMergeWorkflowError(match error {
                    BlobMergeBuilderError(message) => message,
                }));
            }
        };

        if let Some(stages) = self.stages {
            stages("DBG before validate", "");
        }
        crate::blob_merge_validation::validate(self.loaded, &output_merge, self.stages)?;

        if (self.game_running)() {
            return Err(BlobMergeWorkflowError(
                "Close The Witcher 3 before applying or restoring a merge.".to_owned(),
            ));
        }

        if let Some(stages) = self.stages {
            stages("Applying merged scripts", "");
        }
        if let Some(stages) = self.stages {
            stages("DBG before apply", "");
        }
        let applied = crate::blob_merge_inventory::apply(
            self.loaded,
            adoption,
            &self.adoption_context(),
            &output_merge,
            &self.state,
            Some(&workspace.to_string_lossy()),
            &history.workspace_guards,
        )
        .map_err(|error| BlobMergeWorkflowError(error.to_string()))?;
        self.save_recovered_sources(&applied);
        crate::recovered_script_store::prune_for_inventory(&self.state, &HashMap::new());
        if let Some(stages) = self.stages {
            stages("Finishing merge", "");
        }

        Ok(applied)
    }

    /// `MergeRun.SaveRecoveredSources`.
    fn save_recovered_sources(&mut self, applied: &AppliedBlobMerge) {
        let included: Vec<&crate::blob_merge_workspace::BlobMergeSource> = self
            .loaded
            .sources
            .iter()
            .filter(|source| {
                source.blobs.len() == 1
                    && self
                        .plan
                        .included_mods
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&source.name))
            })
            .collect();

        for source in included {
            let Some(input) = applied
                .manifest
                .inputs
                .iter()
                .find(|entry| entry.path.eq_ignore_ascii_case(source.blobs[0].as_str()))
            else {
                continue;
            };

            let path = input
                .suppressed_path
                .clone()
                .unwrap_or_else(|| input.path.clone());
            if !Path::new(&path).exists() {
                continue;
            }

            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let files = self
                .loaded
                .modules
                .iter()
                .find(|module| module.name.eq_ignore_ascii_case(&source.name))
                .map(|module| module.files.clone())
                .unwrap_or_default();
            crate::recovered_script_store::save(
                &source.name,
                &bytes,
                &files,
                &self.loaded.vanilla,
                None,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_merge_workspace::BlobMergeSource;
    use crate::merge_plan::MergeModule;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-workflow-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn parse(text: &str) -> Vec<wscompiler_core::ast::Item> {
        wscompiler_core::parser::Parser::parse_source(text, false).unwrap()
    }

    fn setup(root: &Path) -> LoadedBlobMerge {
        setup_with(root, false)
    }

    fn setup_with(root: &Path, conflicting: bool) -> LoadedBlobMerge {
        let mods = root.join("Mods");
        for name in ["modA", "modB"] {
            let scripts = mods.join(name).join("content").join("scripts");
            std::fs::create_dir_all(scripts.join("game")).unwrap();
            let body = if conflicting {
                format!("var count{name}: int;")
            } else {
                String::new()
            };
            let function = if conflicting {
                "Clash"
            } else {
                &format!("From{name}")[..]
            };
            std::fs::write(
                scripts.join("game/shared.ws"),
                format!("class Shared {{ function {function}() {{ {body} }} }}"),
            )
            .unwrap();
        }
        let vanilla = root.join("Vanilla").join("content").join("scripts");
        std::fs::create_dir_all(vanilla.join("game")).unwrap();
        std::fs::write(
            vanilla.join("game/shared.ws"),
            "class Shared extends CObject { function Base() {} }",
        )
        .unwrap();

        let mut loaded = LoadedBlobMerge::default();
        loaded.vanilla_directory = root.join("Vanilla").to_string_lossy().into_owned();
        loaded.mods_directory = mods.to_string_lossy().into_owned();
        std::fs::create_dir_all(root.join("Data")).unwrap();
        std::fs::write(
            root.join("Data").join("MergeInventory.xml"),
            "<MergeInventory xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\"></MergeInventory>",
        )
        .unwrap();
        loaded.state_file = Some(
            root.join("Data")
                .join("MergeInventory.xml")
                .to_string_lossy()
                .into_owned(),
        );
        loaded.inventory_path = Some(
            root.join("Data")
                .join("MergeInventory.xml")
                .to_string_lossy()
                .into_owned(),
        );
        loaded.vanilla = vec![SourceFile::new(
            "game/shared.ws",
            parse("class Shared extends CObject { function Base() {} }"),
        )];
        for name in ["modA", "modB"] {
            let directory = mods.join(name).to_string_lossy().into_owned();
            loaded.sources.push(BlobMergeSource {
                name: name.to_owned(),
                directory: directory.clone(),
                is_mod_io: false,
                blobs: Vec::new(),
                is_existing_loose_merge: false,
                state_known: true,
            });
            let body = if conflicting {
                format!("var count{name}: int;")
            } else {
                String::new()
            };
            let function = if conflicting {
                "Clash"
            } else {
                &format!("From{name}")[..]
            };
            loaded.modules.push(MergeModule {
                name: name.to_owned(),
                files: vec![SourceFile::new(
                    "game/shared.ws",
                    parse(&format!(
                        "class Shared {{ function {function}() {{ {body} }} }}"
                    )),
                )],
                is_blob: false,
                is_mod_io: false,
                order: 0,
                linked_symbols: None,
                unparsed_files: None,
                unparsed_identifiers: None,
                unparsed_paths: None,
                inspected_unparsed_paths: None,
            });
            loaded.source_paths.insert(
                name.to_owned(),
                vec![mods
                    .join(name)
                    .join("content")
                    .join("scripts")
                    .join("game")
                    .join("shared.ws")
                    .to_string_lossy()
                    .into_owned()],
            );
        }
        loaded.selected.insert("modA".to_owned());
        loaded.selected.insert("modB".to_owned());

        // The verified snapshot, exactly as the load pipeline records it.
        for name in ["modA", "modB"] {
            let script = mods
                .join(name)
                .join("content")
                .join("scripts")
                .join("game")
                .join("shared.ws");
            loaded.snapshot.push(crate::merge_build::MergeInputFile {
                path: script.to_string_lossy().into_owned(),
                sha256: crate::merge_build::hash_file(&script).unwrap(),
                suppressed_path: None,
                read_path: None,
            });
        }
        let inventory_file = root.join("Data").join("MergeInventory.xml");
        loaded.snapshot.push(crate::merge_build::MergeInputFile {
            path: inventory_file.to_string_lossy().into_owned(),
            sha256: crate::merge_build::hash_file(&inventory_file).unwrap(),
            suppressed_path: None,
            read_path: None,
        });
        let vanilla_script = vanilla.join("game").join("shared.ws");
        loaded.snapshot.push(crate::merge_build::MergeInputFile {
            path: vanilla_script.to_string_lossy().into_owned(),
            sha256: crate::merge_build::hash_file(&vanilla_script).unwrap(),
            suppressed_path: None,
            read_path: None,
        });
        loaded.vanilla_paths = vec![vanilla_script.to_string_lossy().into_owned()];
        let mut folders: Vec<String> = ["modA", "modB"]
            .iter()
            .map(|name| mods.join(name).to_string_lossy().into_owned())
            .collect();
        folders.sort_by_key(|name| name.to_ascii_lowercase());
        loaded.conventional_folders = folders;
        loaded
    }

    #[test]
    fn run_refuses_an_existing_work_directory() {
        let root = unique_root("exists");
        let mut loaded = setup(&root);
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();

        let selected = loaded.selected.clone();
        let state = loaded.state_file.clone().unwrap();
        let error = run(
            &mut loaded,
            &selected,
            &work,
            &state,
            &mut |_, _, _, _, _| 0,
            None,
            None,
            None,
            &[],
            None,
            &mut crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
                root.join("plan-cache"),
            ),
        )
        .unwrap_err();
        assert!(error.0.contains("already exists"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn run_refuses_a_running_game() {
        let root = unique_root("game");
        let mut loaded = setup(&root);
        let work = root.join("work");

        let selected = loaded.selected.clone();
        let state = loaded.state_file.clone().unwrap();
        let error = run(
            &mut loaded,
            &selected,
            &work,
            &state,
            &mut |_, _, _, _, _| 0,
            None,
            Some(&|| true),
            None,
            &[],
            None,
            &mut crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
                root.join("plan-cache"),
            ),
        )
        .unwrap_err();
        assert!(error.0.contains("Close The Witcher 3"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn run_merges_two_loose_mods_and_applies_the_result() {
        let root = unique_root("apply");
        let mut loaded = setup(&root);
        let work = root.join("work");
        let state = loaded.state_file.clone().unwrap();

        // The host's text-merge callback concatenates the two sides.
        let selected = loaded.selected.clone();
        let applied = run(
            &mut loaded,
            &selected,
            &work,
            &state,
            &mut |first, second, _original, output, _follow| {
                let merged = format!(
                    "{}\n{}\n",
                    std::fs::read_to_string(&first.path).unwrap(),
                    std::fs::read_to_string(&second.path).unwrap()
                );
                std::fs::write(output, merged).unwrap();
                0
            },
            None,
            None,
            Some(&|phase: &str, _action: &str| eprintln!("STAGE: {phase}")),
            &[],
            None,
            &mut crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
                root.join("plan-cache"),
            ),
        )
        .unwrap()
        .expect("the merge applied");

        assert!(!applied.manifest.outputs.is_empty());
        // The work directory is cleaned up on exit.
        assert!(!work.exists());
        // The installed outputs exist under the managed loose mod.
        let loose = root.join("Mods");
        let outputs: Vec<_> = applied
            .manifest
            .outputs
            .iter()
            .filter(|output| output.path.ends_with(".ws"))
            .collect();
        for output in outputs {
            let installed = loose.join(&output.path);
            if !installed.exists() {
                let mut found = Vec::new();
                if let Ok(entries) = std::fs::read_dir(root.join("Mods")) {
                    for entry in entries.flatten() {
                        found.push(entry.file_name().to_string_lossy().into_owned());
                    }
                }
                panic!(
                    "missing installed output {}; mods folder: {:?}; outputs: {:?}",
                    output.path,
                    found,
                    applied
                        .manifest
                        .outputs
                        .iter()
                        .map(|o| o.path.clone())
                        .collect::<Vec<_>>()
                );
            }
        }

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn cancellation_stops_the_merge() {
        let root = unique_root("cancel");
        let mut loaded = setup_with(&root, true);
        let work = root.join("work");
        let state = loaded.state_file.clone().unwrap();

        let selected = loaded.selected.clone();
        let applied = run(
            &mut loaded,
            &selected,
            &work,
            &state,
            &mut |_first, _second, _original, _output, _follow| 1,
            None,
            None,
            None,
            &[],
            None,
            &mut crate::merge_plan_persistence::PersistentExecutionPlanCache::new(
                root.join("plan-cache"),
            ),
        )
        .unwrap();
        assert!(applied.is_none());

        std::fs::remove_dir_all(&root).unwrap();
    }
}
