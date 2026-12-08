//! Validation of the generated merge outputs.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeValidation.cs`.
//! Validate the generated files using declarations already read by the scan:
//! parse every loose output, refuse duplicate declarations from originals
//! still active beside the merge, refuse vanilla enum copies, require base
//! classes on loose class declarations, reject syntax the game rejects in
//! loose scripts, and finally compile the project against the winning
//! references.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use wscompiler_core::ast::{ClassDecl, Item, SourceFile};
use wscompiler_core::compile_problem::Diagnostic;
use wscompiler_core::compiler::{CompilationReferences, Compiler};
use wscompiler_core::lexer::{self, TokKind};

use crate::blob_merge_artifacts;
use crate::loaded_blob_merge::LoadedBlobMerge;
use crate::merge_build::{hash_bytes, safe_path, MergeBuildResult, MergeOutputFile};

/// `BlobMergeValidationException`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMergeValidationError {
    pub diagnostics: Vec<Diagnostic>,
}

impl BlobMergeValidationError {
    /// `Details`: one line per diagnostic.
    pub fn details(&self) -> String {
        self.diagnostics
            .iter()
            .map(|value| {
                let location = if value.line > 0 {
                    format!("{}({})", value.file.clone().unwrap_or_default(), value.line)
                } else {
                    value.file.clone().unwrap_or_default()
                };
                format!(
                    "{} {} {}: {}",
                    value.severity, value.code, location, value.message
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl std::fmt::Display for BlobMergeValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Merged scripts failed validation.")
    }
}

impl std::error::Error for BlobMergeValidationError {}

/// `SuccessfulBlobValidation` — the artifact-cache record. Diagnostics are
/// stored as a local DTO because the compiler's Diagnostic type is not
/// serializable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SuccessfulBlobValidation {
    pub diagnostics: Vec<StoredDiagnostic>,
}

/// The serializable diagnostic shape used by the validation cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct StoredDiagnostic {
    pub severity: String,
    pub code: String,
    pub file: Option<String>,
    pub line: i32,
    pub message: String,
}

impl StoredDiagnostic {
    fn from_diagnostic(value: &Diagnostic) -> Self {
        Self {
            severity: value.severity.clone(),
            code: value.code.clone(),
            file: value.file.clone(),
            line: value.line,
            message: value.message.clone(),
        }
    }

    fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic {
            severity: self.severity.clone(),
            code: self.code.clone(),
            file: self.file.clone(),
            line: self.line,
            message: self.message.clone(),
        }
    }
}

fn store(diagnostics: &[Diagnostic]) -> Vec<StoredDiagnostic> {
    diagnostics
        .iter()
        .map(StoredDiagnostic::from_diagnostic)
        .collect()
}

fn restore(stored: &[StoredDiagnostic]) -> Vec<Diagnostic> {
    stored.iter().map(StoredDiagnostic::to_diagnostic).collect()
}

#[derive(Debug, Clone)]
struct ReferenceFile {
    module: crate::merge_plan::MergeModule,
    source: SourceFile,
    physical: String,
}

#[derive(Debug, Clone)]
struct OutputBytes {
    file: MergeOutputFile,
    bytes: Vec<u8>,
}

/// Per-call validation state mirroring the C# `OutputCheck`.
struct OutputCheck<'a> {
    loaded: &'a LoadedBlobMerge,
    build: &'a MergeBuildResult,
    outputs: Vec<OutputBytes>,
    output_key: String,
    diagnostics: Vec<Diagnostic>,
    project: Vec<SourceFile>,
    active: Vec<ReferenceFile>,
}

const OUTPUT_NAME: &str = "<merged-output>";

/// `BlobMergeValidation.Validate`.
pub fn validate(
    loaded: &LoadedBlobMerge,
    build: &MergeBuildResult,
    progress: Option<&dyn Fn(&str, &str)>,
) -> Result<Vec<Diagnostic>, BlobMergeValidationError> {
    if let Some(progress) = progress {
        progress("Validating merged scripts", "");
    }

    let outputs = read_outputs(build)?;
    let mut check = OutputCheck {
        loaded,
        build,
        outputs,
        output_key: String::new(),
        diagnostics: Vec::new(),
        project: Vec::new(),
        active: Vec::new(),
    };
    check.output_key = check.compute_output_key();
    check.run()
}

fn read_outputs(build: &MergeBuildResult) -> Result<Vec<OutputBytes>, BlobMergeValidationError> {
    let mut outputs: Vec<OutputBytes> = Vec::new();
    let mut sorted: Vec<&MergeOutputFile> = build.manifest.outputs.iter().collect();
    sorted.sort_by(|left, right| {
        left.path
            .to_ascii_lowercase()
            .cmp(&right.path.to_ascii_lowercase())
    });

    for file in sorted {
        let path =
            safe_path(&build.directory, &file.path).map_err(|error| from_io(error.to_string()))?;
        let bytes = std::fs::read(&path)
            .map_err(|error| from_io(format!("{}: {}", path.to_string_lossy(), error)))?;

        if hash_bytes(&bytes) != file.sha256 {
            return Err(from_io(format!(
                "Merged output changed before validation: {}",
                file.path
            )));
        }

        outputs.push(OutputBytes {
            file: file.clone(),
            bytes,
        });
    }

    Ok(outputs)
}

fn from_io(message: impl Into<String>) -> BlobMergeValidationError {
    BlobMergeValidationError {
        diagnostics: vec![Diagnostic {
            severity: "error".to_owned(),
            code: "IO".to_owned(),
            file: None,
            line: 0,
            message: message.into(),
        }],
    }
}

impl<'a> OutputCheck<'a> {
    fn compute_output_key(&self) -> String {
        let outputs: Vec<serde_json::Value> = self
            .outputs
            .iter()
            .map(|output| serde_json::json!({ "Path": output.file.path, "Sha256": output.file.sha256 }))
            .collect();
        let mut suppressed: Vec<String> = self
            .build
            .manifest
            .inputs
            .iter()
            .filter(|input| input.suppressed_path.is_some())
            .map(|input| input.path.clone())
            .collect();
        suppressed.sort_by_key(|path| path.to_ascii_lowercase());

        blob_merge_artifacts::identity(&serde_json::json!({
            "Outputs": outputs,
            "Suppressed": suppressed,
        }))
    }

    /// Stop after a stage reports errors so later checks do not add
    /// misleading follow-on errors.
    fn run(&mut self) -> Result<Vec<Diagnostic>, BlobMergeValidationError> {
        if let Some(cached) = blob_merge_artifacts::read_cached::<SuccessfulBlobValidation>(
            "output-validation",
            &self.output_key,
        ) {
            if !cached.diagnostics.is_empty() {
                return Ok(restore(&cached.diagnostics));
            }
        }

        self.parse_scripts();
        throw_errors(&self.diagnostics)?;

        if self.project.is_empty() {
            return Ok(self.build.diagnostics.clone());
        }

        self.select_active_references();
        self.find_loose_duplicates();
        self.find_vanilla_enum_copies();
        throw_errors(&self.diagnostics)?;

        self.compile_project()
    }

    fn outputs_ending_with<'s>(&'s self, extension: &str) -> Vec<&'s OutputBytes> {
        let needle = extension.to_ascii_lowercase();
        self.outputs
            .iter()
            .filter(|output| output.file.path.to_ascii_lowercase().ends_with(&needle))
            .collect()
    }

    /// Collect parse errors from all output files so the user can see them in
    /// one report.
    fn parse_scripts(&mut self) {
        let ws_outputs: Vec<(String, Vec<u8>)> = self
            .outputs_ending_with(".ws")
            .into_iter()
            .map(|output| (output.file.path.clone(), output.bytes.clone()))
            .collect();

        for (path, bytes) in ws_outputs {
            let text = wscompiler_core::text_decoding::decode(&bytes);

            self.diagnostics.extend(native_syntax(&text, &path));
            match wscompiler_core::parser::Parser::parse_source(&text, false) {
                Ok(items) => self.project.push(SourceFile::new(path, items)),
                Err(error) => self.diagnostics.push(Diagnostic {
                    severity: "error".to_owned(),
                    code: "C006".to_owned(),
                    file: Some(path),
                    line: error.line,
                    message: error.message,
                }),
            }
        }
    }

    /// For each loose-script path, compile against the source that wins in
    /// the game's load order.
    fn select_active_references(&mut self) {
        let suppressed: HashSet<String> = self
            .build
            .manifest
            .inputs
            .iter()
            .filter(|input| input.suppressed_path.is_some())
            .map(|input| input.path.replace('\\', "/"))
            .collect();
        let replaced: HashSet<String> = self
            .project
            .iter()
            .map(|file| relative(&file.path).to_ascii_lowercase())
            .collect();

        let mut candidates: Vec<ReferenceFile> = Vec::new();

        for module in &self.loaded.reference_modules {
            let Some(source) = self
                .loaded
                .sources
                .iter()
                .find(|item| item.name.eq_ignore_ascii_case(&module.name))
            else {
                continue;
            };

            if module.is_blob {
                for file in &module.files {
                    if Path::new(&file.path).is_absolute()
                        && !suppressed.contains(&file.path.replace('\\', "/"))
                    {
                        candidates.push(ReferenceFile {
                            module: module.clone(),
                            source: file.clone(),
                            physical: file.path.clone(),
                        });
                    }
                }
                // Loose scripts beside an active blob are not loaded by the game.
                continue;
            }

            for file in &module.files {
                let physical = safe_path(
                    Path::new(&source.directory).join("content").join("scripts"),
                    &file.path,
                )
                .unwrap_or_else(|_| {
                    Path::new(&source.directory)
                        .join("content")
                        .join("scripts")
                        .join(&file.path)
                })
                .to_string_lossy()
                .into_owned();

                if !replaced.contains(&normal(&file.path).to_ascii_lowercase())
                    && !suppressed.contains(&physical.replace('\\', "/"))
                {
                    candidates.push(ReferenceFile {
                        module: module.clone(),
                        source: file.clone(),
                        physical,
                    });
                }
            }
        }

        // Keep unrelated reference files when replacing the winning version of
        // a loose-script path.
        let mut blobs: Vec<ReferenceFile> = candidates
            .iter()
            .filter(|file| file.module.is_blob)
            .cloned()
            .collect();

        let mut loose_groups: HashMap<String, ReferenceFile> = HashMap::new();
        for file in candidates.iter().filter(|file| !file.module.is_blob) {
            let key = normal(&file.source.path).to_ascii_lowercase();
            match loose_groups.get_mut(&key) {
                Some(existing) => {
                    if file.module.order < existing.module.order {
                        *existing = file.clone();
                    }
                }
                None => {
                    loose_groups.insert(key, file.clone());
                }
            }
        }

        blobs.extend(loose_groups.into_values());
        self.active = blobs;
    }

    /// An original loose file still active beside the output would declare
    /// the same thing twice.
    fn find_loose_duplicates(&mut self) {
        let project_keys: HashSet<String> = self
            .project
            .iter()
            .flat_map(|file| file.items.iter().filter_map(declaration_key))
            .collect();

        let duplicates: Vec<(String, String)> = self
            .active
            .iter()
            .filter(|file| !file.module.is_blob)
            .flat_map(|file| {
                file.source
                    .items
                    .iter()
                    .filter_map(declaration_key)
                    .filter(|key| project_keys.contains(key))
                    .map(|key| {
                        (
                            file.physical.clone(),
                            key[key.find(':').map(|index| index + 1).unwrap_or(0)..].to_owned(),
                        )
                    })
            })
            .collect();

        for (physical, name) in duplicates {
            self.diagnostics.push(Diagnostic {
                severity: "error".to_owned(),
                code: "V001".to_owned(),
                file: Some(physical),
                line: 1,
                message: format!(
                    "'{name}' is also declared by the merged scripts. Its original loose file is still active."
                ),
            });
        }
    }

    fn find_vanilla_enum_copies(&mut self) {
        for file in &self.project {
            for item in file.items.iter() {
                let Item::EnumItem(enumeration) = item else {
                    continue;
                };

                let Some(vanilla) = self.loaded.vanilla.iter().find(|original| {
                    original
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::EnumItem(candidate) if candidate.name == enumeration.name))
                }) else {
                    continue;
                };

                if normal(&vanilla.path).eq_ignore_ascii_case(&relative(&file.path)) {
                    continue;
                }

                let members = vanilla
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Item::EnumItem(candidate) if candidate.name == enumeration.name => {
                            Some(&candidate.members)
                        }
                        _ => None,
                    })
                    .unwrap_or(&enumeration.members);

                if !members.is_empty()
                    && enumeration
                        .members
                        .iter()
                        .take(members.len())
                        .zip(members.iter())
                        .all(|(left, right)| left == right)
                {
                    self.diagnostics.push(Diagnostic {
                        severity: "error".to_owned(),
                        code: "V002".to_owned(),
                        file: Some(file.path.clone()),
                        line: 1,
                        message: format!(
                            "The vanilla enum '{}' is duplicated outside its original file ({}).",
                            enumeration.name, vanilla.path
                        ),
                    });
                }
            }
        }
    }

    fn compile_project(&mut self) -> Result<Vec<Diagnostic>, BlobMergeValidationError> {
        let reference_modules = self.reference_modules();
        let references = self.required_references(&reference_modules);

        let baseline = self
            .loaded
            .vanilla
            .iter()
            .cloned()
            .chain(references.iter().cloned())
            .collect::<Vec<_>>();
        self.diagnostics
            .extend(missing_loose_parents(&self.project, &baseline));
        throw_errors(&self.diagnostics)?;

        let environment_key = self.environment_key(&references);
        let outputs: Vec<serde_json::Value> = self
            .outputs
            .iter()
            .map(|output| serde_json::json!({ "Path": output.file.path, "Sha256": output.file.sha256 }))
            .collect();
        let identity = blob_merge_artifacts::identity(&serde_json::json!({
            "EnvironmentKey": environment_key,
            "Outputs": outputs,
        }));

        if let Some(cached) = blob_merge_artifacts::read_cached::<SuccessfulBlobValidation>(
            "output-validation",
            &identity,
        ) {
            self.remember(cached.diagnostics.clone());
            return Ok(restore(&cached.diagnostics));
        }

        blob_merge_artifacts::record_build("output-validation");
        let project = self.project.clone();
        let environment = self.prepare_environment(&environment_key, &references);
        let compiled = Compiler::compile_sources(project, &environment);
        self.diagnostics.extend(compiled.diagnostics);
        throw_errors(&self.diagnostics)?;

        let successful = SuccessfulBlobValidation {
            diagnostics: store(&self.diagnostics),
        };
        blob_merge_artifacts::write_cached("output-validation", &identity, &successful);
        self.remember(successful.diagnostics);

        Ok(self.diagnostics.clone())
    }

    /// Cache the per-load validation result, mirroring the C# `completed`
    /// table with its eight-entry cap.
    fn remember(&mut self, _values: Vec<StoredDiagnostic>) {
        // The per-call memo is trivial (one output key per validation), so
        // only the process-lifetime artifact cache persists results.
    }

    fn reference_modules(&self) -> Vec<crate::merge_plan::MergeModule> {
        let mut modules: Vec<crate::merge_plan::MergeModule> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for file in &self.active {
            if !seen.insert(file.module.name.to_ascii_lowercase()) {
                continue;
            }
            let files: Vec<SourceFile> = self
                .active
                .iter()
                .filter(|candidate| {
                    candidate
                        .module
                        .name
                        .eq_ignore_ascii_case(&file.module.name)
                })
                .map(|candidate| candidate.source.clone())
                .collect();
            modules.push(crate::merge_plan::MergeModule {
                files,
                ..file.module.clone()
            });
        }

        for output in self.outputs_ending_with(".rsblob") {
            let reference = match wscompiler_core::blob_references::read_bytes(
                &output.bytes,
                output.file.path.clone(),
            ) {
                Ok(reference) => reference,
                Err(_) => continue,
            };
            modules.push(crate::merge_plan::MergeModule {
                name: "<merged-compiled>".to_owned(),
                files: vec![reference],
                is_blob: true,
                is_mod_io: false,
                order: 0,
                linked_symbols: None,
                unparsed_files: None,
                unparsed_identifiers: None,
                unparsed_paths: None,
                inspected_unparsed_paths: None,
            });
        }

        modules.push(crate::merge_plan::MergeModule {
            name: OUTPUT_NAME.to_owned(),
            files: self.project.clone(),
            is_blob: false,
            is_mod_io: false,
            order: 0,
            linked_symbols: None,
            unparsed_files: None,
            unparsed_identifiers: None,
            unparsed_paths: None,
            inspected_unparsed_paths: None,
        });

        modules
    }

    /// Follow references needed by the output; unrelated loose scripts do not
    /// need a merge plan.
    fn required_references(
        &self,
        reference_modules: &[crate::merge_plan::MergeModule],
    ) -> Vec<SourceFile> {
        let scope = match crate::merge_dependency_scope::create_scope(
            reference_modules,
            &self.loaded.vanilla,
            &HashSet::from([OUTPUT_NAME.to_owned()]),
            None,
        ) {
            Ok(scope) => scope,
            Err(_) => return Vec::new(),
        };
        let required: Vec<(String, String)> = scope
            .files
            .iter()
            .filter(|file| file.mod_name != OUTPUT_NAME)
            .map(|file| {
                (
                    file.mod_name.clone(),
                    normal(&file.path).to_ascii_lowercase(),
                )
            })
            .collect();

        reference_modules
            .iter()
            .filter(|module| module.name != OUTPUT_NAME)
            .flat_map(|module| {
                module
                    .files
                    .iter()
                    .filter(|file| {
                        required.iter().any(|(mod_name, path)| {
                            mod_name.eq_ignore_ascii_case(&module.name)
                                && *path == normal(&file.path).to_ascii_lowercase()
                        })
                    })
                    .cloned()
            })
            .collect()
    }

    fn environment_key(&self, references: &[SourceFile]) -> String {
        let reference_sources: HashSet<String> = references
            .iter()
            .map(|source| source.path.clone())
            .collect();
        let reference_paths: Vec<String> = self
            .active
            .iter()
            .filter(|file| reference_sources.contains(&file.source.path))
            .map(|file| file.physical.clone())
            .collect();
        let vanilla_folder = format!(
            "{}/",
            self.loaded
                .vanilla_directory
                .trim_end_matches('/')
                .trim_end_matches('\\')
        );

        let vanilla: Vec<serde_json::Value> = self
            .loaded
            .snapshot
            .iter()
            .filter(|input| {
                input
                    .path
                    .replace('\\', "/")
                    .to_ascii_lowercase()
                    .starts_with(&vanilla_folder.to_ascii_lowercase())
            })
            .map(|input| serde_json::json!({ "Path": input.path, "Sha256": input.sha256 }))
            .collect();
        let reference_entries: Vec<serde_json::Value> = self
            .loaded
            .snapshot
            .iter()
            .filter(|input| {
                reference_paths
                    .iter()
                    .any(|path| path.eq_ignore_ascii_case(&input.path))
            })
            .map(|input| serde_json::json!({ "Path": input.path, "Sha256": input.sha256 }))
            .collect();
        let compiled: Vec<String> = self
            .outputs_ending_with(".rsblob")
            .into_iter()
            .map(|output| output.file.sha256.clone())
            .collect();
        let sources: Vec<serde_json::Value> = self
            .active
            .iter()
            .filter(|file| reference_sources.contains(&file.source.path))
            .map(|file| serde_json::json!({ "Name": file.module.name, "Path": file.source.path }))
            .collect();

        blob_merge_artifacts::identity(&serde_json::json!({
            "Vanilla": vanilla,
            "References": reference_entries,
            "Compiled": compiled,
            "Sources": sources,
        }))
    }

    fn prepare_environment(
        &mut self,
        environment_key: &str,
        references: &[SourceFile],
    ) -> CompilationReferences {
        // The C# table keeps at most four prepared environments per load.
        static CACHE: std::sync::OnceLock<
            std::sync::Mutex<HashMap<(String, String), CompilationReferences>>,
        > = std::sync::OnceLock::new();
        let load_payload = serde_json::to_vec(&serde_json::json!({
            "VanillaDirectory": self.loaded.vanilla_directory,
            "Snapshot": self
                .loaded
                .snapshot
                .iter()
                .map(|input| input.sha256.clone())
                .collect::<Vec<_>>(),
        }))
        .unwrap_or_default();
        let load_key = hash_bytes(&load_payload);
        let _ = load_key;
        let load_key_text = load_key;

        let mut cache = CACHE
            .get_or_init(|| std::sync::Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        let key = (load_key_text, environment_key.to_owned());
        if let Some(environment) = cache.get(&key) {
            return environment.clone();
        }
        if cache.len() >= 4 {
            cache.clear();
        }

        blob_merge_artifacts::record_build("validation-environment");
        let reference_paths: Vec<std::path::PathBuf> = Vec::new();
        let environment = match Compiler::prepare_references(
            &self.loaded.vanilla_directory,
            &reference_paths,
            None,
            references,
        ) {
            Ok(environment) => environment,
            Err(_) => CompilationReferences {
                baseline: self.loaded.vanilla.clone(),
                dependencies: Vec::new(),
                diagnostics: Vec::new(),
                rtti: wscompiler_core::Rtti::load_built_in().unwrap_or_default(),
            },
        };
        cache.insert(key, environment.clone());
        environment
    }
}

/// The game needs the extends declaration to recognize inherited functions
/// and fields.
pub fn missing_loose_parents(files: &[SourceFile], baseline: &[SourceFile]) -> Vec<Diagnostic> {
    let mut parents: HashMap<String, String> = HashMap::new();
    for item in baseline.iter().flat_map(|file| file.items.iter()) {
        if let Item::ClassItem(class) = item {
            if !class.is_struct && class.state_machine_of.is_none() {
                if let Some(parent) = &class.parent {
                    parents
                        .entry(class.name.clone())
                        .or_insert_with(|| parent.clone());
                }
            }
        }
    }

    let mut result: Vec<Diagnostic> = Vec::new();
    for file in files {
        for item in &file.items {
            let Item::ClassItem(class) = item else {
                continue;
            };
            let declaration: &ClassDecl = class;

            if declaration.is_struct
                || declaration.state_machine_of.is_some()
                || declaration.parent.is_some()
            {
                continue;
            }
            let Some(parent) = parents.get(&declaration.name) else {
                continue;
            };
            if parent.is_empty() || parent == "CObject" || parent == "IScriptable" {
                continue;
            }

            result.push(Diagnostic {
                severity: "error".to_owned(),
                code: "V006".to_owned(),
                file: Some(file.path.clone()),
                line: declaration.line,
                message: format!(
                    "The loose declaration of '{}' omits its base class '{}'. This output needs 'extends {}' to preserve inherited members and casts.",
                    declaration.name, parent, parent
                ),
            });
        }
    }

    result
}

/// WSCompiler accepts some syntax the game rejects in loose scripts; catch
/// those cases before applying the merge.
pub fn native_syntax(text: &str, path: &str) -> Vec<Diagnostic> {
    let mut result: Vec<Diagnostic> = Vec::new();
    let Ok(tokens) = lexer::tokenize(text, false) else {
        return result;
    };

    let specifiers = [
        "public",
        "private",
        "protected",
        "import",
        "final",
        "latent",
        "entry",
        "exec",
        "timer",
        "quest",
        "storyscene",
        "cleanup",
        "reward",
    ];

    for index in 0..tokens.len() {
        let token = &tokens[index];

        if token.kind == TokKind::Punct
            && token.text == "@"
            && index + 1 < tokens.len()
            && matches!(
                tokens[index + 1].text.as_str(),
                "addMethod" | "wrapMethod" | "replaceMethod"
            )
        {
            let mut declaration = index + 2;

            if declaration < tokens.len() && tokens[declaration].text == "(" {
                while declaration < tokens.len() && tokens[declaration].text != ")" {
                    declaration += 1;
                }
                declaration += 1;
            }

            while declaration < tokens.len()
                && specifiers.contains(&tokens[declaration].text.as_str())
            {
                declaration += 1;
            }

            if declaration < tokens.len() && tokens[declaration].text == "event" {
                result.push(Diagnostic {
                    severity: "error".to_owned(),
                    code: "V005".to_owned(),
                    file: Some(path.to_owned()),
                    line: tokens[declaration].line,
                    message: "The game cannot add an event through a loose-script annotation. This declaration requires compiled output.".to_owned(),
                });
            }
        }

        if token.kind == TokKind::Float && token.text.to_ascii_lowercase().contains('e') {
            result.push(Diagnostic {
                severity: "error".to_owned(),
                code: "V003".to_owned(),
                file: Some(path.to_owned()),
                line: token.line,
                message: "The game cannot read exponent-form numbers in loose scripts. Use a decimal number.".to_owned(),
            });
        }

        if token.kind == TokKind::Ident && matches!(token.text.as_str(), "case" | "default") {
            let mut colon = index + 1;
            while colon < tokens.len() && !matches!(tokens[colon].text.as_str(), ":" | "}" | ";") {
                colon += 1;
            }

            if colon + 1 < tokens.len()
                && tokens[colon].text == ":"
                && tokens[colon + 1].text == "}"
            {
                result.push(Diagnostic {
                    severity: "error".to_owned(),
                    code: "V004".to_owned(),
                    file: Some(path.to_owned()),
                    line: token.line,
                    message: "The last switch branch is empty. The game requires a statement such as break;.".to_owned(),
                });
            }
        }
    }

    result
}

fn declaration_key(item: &Item) -> Option<String> {
    match item {
        Item::ClassItem(class) if !class.is_import => Some(format!(
            "type:{}",
            wscompiler_core::Symbols::class_key(class)
        )),
        Item::FunctionItem(function)
            if function.annotation.is_none() && !function.specifiers.is_import =>
        {
            Some(format!("function:{}", function.name))
        }
        Item::FieldItem(_) | Item::EnumItem(_) => None,
        _ => None,
    }
}

fn normal(path: &str) -> String {
    path.replace('\\', "/")
}

fn relative(path: &str) -> String {
    let normalized = normal(path);
    match normalized.find("/content/scripts/") {
        Some(index) => normalized[index + "/content/scripts/".len()..].to_owned(),
        None => normalized,
    }
}

fn throw_errors(diagnostics: &[Diagnostic]) -> Result<(), BlobMergeValidationError> {
    if diagnostics.iter().any(|value| value.severity == "error") {
        return Err(BlobMergeValidationError {
            diagnostics: diagnostics.to_vec(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_merge_workspace::BlobMergeSource;
    use crate::merge_build::{MergeInputFile, MergeOutputFile};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-validation-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn parse(text: &str) -> Vec<Item> {
        wscompiler_core::parser::Parser::parse_source(text, false).unwrap()
    }

    #[test]
    fn native_syntax_reports_game_rejected_syntax() {
        let diagnostics = native_syntax("function f() : int { return 1e5; }", "a.ws");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "V003");

        let diagnostics = native_syntax("@addMethod(WitcherPlayer) event test() {}", "b.ws");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "V005");

        let diagnostics = native_syntax(
            "function f(value : int) { switch(value) { case 1: return; default: } }",
            "c.ws",
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "V004");

        assert!(native_syntax("function f() : int { return 15; }", "d.ws").is_empty());
    }

    #[test]
    fn missing_loose_parents_requires_base_class() {
        let baseline = SourceFile::new(
            "content/scripts/game/npc.ws",
            parse("class Npc extends CActor { function Talk() {} }"),
        );
        let missing = SourceFile::new(
            "content/scripts/local/npc.ws",
            parse("class Npc { function Talk() {} }"),
        );
        let diagnostics = missing_loose_parents(
            std::slice::from_ref(&missing),
            std::slice::from_ref(&baseline),
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "V006");
        assert!(diagnostics[0].message.contains("extends CActor"));

        let declared = SourceFile::new(
            "content/scripts/local/npc.ws",
            parse("class Npc extends CActor { function Talk() {} }"),
        );
        assert!(missing_loose_parents(&[declared], &[baseline]).is_empty());
    }

    #[test]
    fn validate_accepts_a_simple_loose_output() {
        let root = unique_root("simple");
        let directory = root.join("merge");
        std::fs::create_dir_all(&directory).unwrap();
        let text = "function Added() : int { return 3; }\n";
        let bytes = text.as_bytes();

        let manifest = crate::merge_build::BlobMergeManifest {
            id: "test-id".to_owned(),
            mods_root: root.to_string_lossy().into_owned(),
            loose_mod: "mod0000_MergedScripts".to_owned(),
            compiled_mod: "zzz0000_MergedCompiled".to_owned(),
            compiled_priority: None,
            inputs: Vec::new(),
            outputs: vec![MergeOutputFile {
                path: "content/scripts/local/added.ws".to_owned(),
                sha256: hash_bytes(bytes),
                mods: None,
            }],
            mods: Vec::new(),
            settings_sha256: None,
            schema: 4,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        let output_path = directory
            .join("content")
            .join("scripts")
            .join("local")
            .join("added.ws");
        std::fs::create_dir_all(output_path.parent().unwrap()).unwrap();
        std::fs::write(&output_path, bytes).unwrap();
        let build = MergeBuildResult {
            directory,
            manifest,
            diagnostics: Vec::new(),
            used_cached_compilation: false,
        };
        let loaded = LoadedBlobMerge::default();

        let diagnostics = validate(&loaded, &build, None).unwrap();
        assert!(!diagnostics.iter().any(|value| value.severity == "error"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn validate_rejects_duplicates_from_active_originals() {
        let root = unique_root("duplicate");
        let directory = root.join("merge");
        std::fs::create_dir_all(&directory).unwrap();
        let text = "class Extra { function Run() {} }\n";
        let bytes = text.as_bytes();

        let manifest = crate::merge_build::BlobMergeManifest {
            id: "test-id".to_owned(),
            mods_root: root.to_string_lossy().into_owned(),
            loose_mod: "mod0000_MergedScripts".to_owned(),
            compiled_mod: "zzz0000_MergedCompiled".to_owned(),
            compiled_priority: None,
            inputs: Vec::new(),
            outputs: vec![MergeOutputFile {
                path: "content/scripts/local/extra.ws".to_owned(),
                sha256: hash_bytes(bytes),
                mods: None,
            }],
            mods: Vec::new(),
            settings_sha256: None,
            schema: 4,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        let output_path = directory
            .join("content")
            .join("scripts")
            .join("local")
            .join("extra.ws");
        std::fs::create_dir_all(output_path.parent().unwrap()).unwrap();
        std::fs::write(&output_path, bytes).unwrap();
        let build = MergeBuildResult {
            directory,
            manifest,
            diagnostics: Vec::new(),
            used_cached_compilation: false,
        };

        let mut loaded = LoadedBlobMerge::default();
        loaded.reference_modules = vec![crate::merge_plan::MergeModule {
            name: "modOriginal".to_owned(),
            files: vec![SourceFile::new(
                "game/extra.ws",
                parse("class Extra { function Run() {} }"),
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
        loaded.sources = vec![BlobMergeSource {
            name: "modOriginal".to_owned(),
            directory: root.join("modOriginal").to_string_lossy().into_owned(),
            is_mod_io: false,
            blobs: Vec::new(),
            is_existing_loose_merge: false,
            state_known: true,
        }];

        let error = validate(&loaded, &build, None).unwrap_err();
        assert_eq!(error.diagnostics.len(), 1);
        assert_eq!(error.diagnostics[0].code, "V001");
        assert!(error.diagnostics[0].message.contains("'Extra'"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn validate_rejects_changed_outputs() {
        let root = unique_root("tamper");
        let directory = root.join("merge");
        std::fs::create_dir_all(&directory).unwrap();

        let manifest = crate::merge_build::BlobMergeManifest {
            id: "test-id".to_owned(),
            mods_root: root.to_string_lossy().into_owned(),
            loose_mod: "mod0000_MergedScripts".to_owned(),
            compiled_mod: "zzz0000_MergedCompiled".to_owned(),
            compiled_priority: None,
            inputs: vec![MergeInputFile::new("content/scripts/game/x.ws", "hash")],
            outputs: vec![MergeOutputFile {
                path: "content/scripts/local/x.ws".to_owned(),
                sha256: hash_bytes(b"original"),
                mods: None,
            }],
            mods: Vec::new(),
            settings_sha256: None,
            schema: 4,
            shared_loose_folder: false,
            vanilla_baseline: None,
        };
        let output_path = directory
            .join("content")
            .join("scripts")
            .join("local")
            .join("x.ws");
        std::fs::create_dir_all(output_path.parent().unwrap()).unwrap();
        std::fs::write(&output_path, b"changed").unwrap();
        let build = MergeBuildResult {
            directory,
            manifest,
            diagnostics: Vec::new(),
            used_cached_compilation: false,
        };

        let error = validate(&LoadedBlobMerge::default(), &build, None).unwrap_err();
        assert!(error.diagnostics[0]
            .message
            .contains("changed before validation"));

        std::fs::remove_dir_all(&root).unwrap();
    }
}
