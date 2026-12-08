//! Compiler reference loading and semantic preparation ported from
//! `WSCompiler.Core/Compilation.cs`.
//!
//! This module owns source/reference preparation. The Rust `assembler` module
//! consumes `PreparedCompilation` to generate `.rsblob` output; the original
//! C# pipeline remains the byte-for-byte compatibility reference.

use crate::assembler::{Assembler, AssemblyFailure};
use crate::ast::{Item, SourceFile};
use crate::blob_references;
use crate::compile_problem::{CompileProblem, Diagnostic};
use crate::default_values::DefaultValues;
use crate::duplicates::Duplicates;
use crate::extensions::Extensions;
use crate::incomplete_classes::IncompleteClasses;
use crate::name_collisions::NameCollisions;
use crate::parser::Parser;
use crate::rtti::Rtti;
use crate::symbols::{CompileException, Symbols};
use crate::text_decoding;
use crate::unknown_types::UnknownTypes;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// Cooperative cancellation token shared by CLI and egui operations.
/// Checks occur between file reads and compiler stages; individual parser and
/// assembler calls remain synchronous and finish their current unit of work.
static PROCESS_CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    process_signal: bool,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Token for the standalone CLI. Its state also observes the process-level
    /// SIGINT/console-control flag set by the binary's minimal signal handler.
    pub fn for_process() -> Self {
        PROCESS_CANCELLED.store(false, Ordering::SeqCst);
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            process_signal: true,
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
            || (self.process_signal && PROCESS_CANCELLED.load(Ordering::SeqCst))
    }
}

/// Signal-safe process cancellation flag used by the CLI executable.
pub fn cancel_process() {
    PROCESS_CANCELLED.store(true, Ordering::SeqCst);
}

/// End-to-end compiler result. A blob is present only after successful assembly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompilationResult {
    pub blob: Option<Vec<u8>>,
    pub diagnostics: Vec<Diagnostic>,
}

impl CompilationResult {
    pub fn success(&self) -> bool {
        self.blob.is_some() && !has_errors(&self.diagnostics)
    }
}

/// Declaration-only environment shared across repeated project compilations.
#[derive(Debug, Clone)]
pub struct CompilationReferences {
    pub baseline: Vec<SourceFile>,
    pub dependencies: Vec<SourceFile>,
    pub diagnostics: Vec<Diagnostic>,
    pub rtti: Rtti,
}

/// Result of all semantic checks before bytecode generation and blob assembly.
#[derive(Debug, Clone)]
pub struct PreparedCompilation {
    pub project: Vec<SourceFile>,
    pub symbols: Symbols,
    /// Warnings emitted by the C# pipeline as W001 after assembly.
    pub warnings: Vec<CompileProblem>,
}

#[derive(Debug, Clone, Default)]
pub struct PreparationResult {
    pub prepared: Option<PreparedCompilation>,
    pub diagnostics: Vec<Diagnostic>,
}

impl PreparationResult {
    pub fn success(&self) -> bool {
        self.prepared.is_some()
            && !self
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == "error")
    }
}

impl PreparedCompilation {
    /// Convert the deferred compiler warnings to the C# post-assembly W001
    /// diagnostic shape. The caller appends these in a finally-equivalent path
    /// after assembly, including when assembly reports errors.
    pub fn warning_diagnostics(&self) -> Vec<Diagnostic> {
        self.warnings
            .iter()
            .map(|problem| Diagnostic {
                severity: "warning".to_owned(),
                code: "W001".to_owned(),
                file: problem.file.clone(),
                line: problem.line,
                message: problem.text.clone(),
            })
            .collect()
    }
}

pub struct Compiler;

impl Compiler {
    /// Prepare a project directory against vanilla, optional mod references,
    /// and native RTTI. No output file is written by this operation.
    pub fn prepare_directory(
        scripts: impl AsRef<Path>,
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
    ) -> PreparationResult {
        Self::prepare_directory_with_cancel(
            scripts,
            vanilla,
            references,
            rtti_path,
            &CancellationToken::new(),
        )
    }

    /// Cancellable directory preparation used by the CLI and desktop engine.
    pub fn prepare_directory_with_cancel(
        scripts: impl AsRef<Path>,
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
        cancellation: &CancellationToken,
    ) -> PreparationResult {
        let scripts = scripts.as_ref();
        let vanilla = vanilla.as_ref();
        let mut project_diagnostics = Vec::new();
        if cancellation.is_cancelled() {
            project_diagnostics.push(cancelled_diagnostic());
            return PreparationResult {
                prepared: None,
                diagnostics: project_diagnostics,
            };
        }
        let project =
            match read_scripts(scripts, false, &mut project_diagnostics, Some(cancellation)) {
                Ok(files) => files,
                Err(error) => {
                    project_diagnostics.push(io_diagnostic(error));
                    return PreparationResult {
                        prepared: None,
                        diagnostics: project_diagnostics,
                    };
                }
            };
        if cancellation.is_cancelled() {
            push_cancelled_once(&mut project_diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics: project_diagnostics,
            };
        }

        let environment = match Self::prepare_references_inner(
            vanilla,
            references,
            rtti_path,
            &[],
            Some(cancellation),
        ) {
            Ok(environment) => environment,
            Err(diagnostic) => CompilationReferences {
                baseline: Vec::new(),
                dependencies: Vec::new(),
                diagnostics: vec![diagnostic],
                rtti: Rtti::default(),
            },
        };
        if cancellation.is_cancelled() {
            project_diagnostics.extend(environment.diagnostics);
            push_cancelled_once(&mut project_diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics: project_diagnostics,
            };
        }

        let scripts_label = scripts.to_string_lossy().into_owned();
        Self::prepare_sources_named(
            project,
            &environment,
            &scripts_label,
            project_diagnostics,
            Some(cancellation),
        )
    }

    /// Load vanilla and dependency declarations once for repeated compiles.
    /// A failed reference parse is a warning for folder inputs (R001), while
    /// invalid reference paths and I/O failures remain errors.
    pub fn prepare_references(
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
        reference_sources: &[SourceFile],
    ) -> Result<CompilationReferences, Diagnostic> {
        Self::prepare_references_inner(vanilla, references, rtti_path, reference_sources, None)
    }

    pub fn prepare_references_with_cancel(
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
        reference_sources: &[SourceFile],
        cancellation: &CancellationToken,
    ) -> Result<CompilationReferences, Diagnostic> {
        Self::prepare_references_inner(
            vanilla,
            references,
            rtti_path,
            reference_sources,
            Some(cancellation),
        )
    }

    fn prepare_references_inner(
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
        reference_sources: &[SourceFile],
        cancellation: Option<&CancellationToken>,
    ) -> Result<CompilationReferences, Diagnostic> {
        let vanilla = vanilla.as_ref();
        let mut diagnostics = Vec::new();
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            diagnostics.push(cancelled_diagnostic());
            return Ok(CompilationReferences {
                baseline: Vec::new(),
                dependencies: reference_sources.to_vec(),
                diagnostics,
                rtti: Rtti::default(),
            });
        }
        let baseline =
            read_scripts(vanilla, true, &mut diagnostics, cancellation).map_err(io_diagnostic)?;
        if baseline.is_empty() && !has_errors(&diagnostics) {
            diagnostics.push(Diagnostic {
                severity: "error".to_owned(),
                code: "C002".to_owned(),
                file: Some(vanilla.to_string_lossy().into_owned()),
                line: 0,
                message: "No vanilla reference scripts were found.".to_owned(),
            });
        }

        let mut dependencies = reference_sources.to_vec();
        for path in references {
            if cancellation.is_some_and(CancellationToken::is_cancelled) {
                push_cancelled_once(&mut diagnostics);
                break;
            }
            if path.is_dir() {
                dependencies.extend(
                    read_scripts(path, true, &mut diagnostics, cancellation)
                        .map_err(io_diagnostic)?,
                );
            } else if path
                .extension()
                .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("rsblob"))
            {
                dependencies.push(blob_references::read(path).map_err(|error| Diagnostic {
                    severity: "error".to_owned(),
                    code: "IO001".to_owned(),
                    file: None,
                    line: 0,
                    message: error.to_string(),
                })?);
            } else if path
                .extension()
                .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("ws"))
                && path.is_file()
            {
                let bytes = fs::read(path).map_err(|error| Diagnostic {
                    severity: "error".to_owned(),
                    code: "IO001".to_owned(),
                    file: None,
                    line: 0,
                    message: error.to_string(),
                })?;
                let source = text_decoding::decode(&bytes);
                let items = Parser::parse_source(&source, true).map_err(|error| Diagnostic {
                    severity: "error".to_owned(),
                    code: "C006".to_owned(),
                    file: None,
                    line: error.line,
                    message: error.message,
                })?;
                dependencies.push(SourceFile::new(path.to_string_lossy().into_owned(), items));
            } else {
                diagnostics.push(Diagnostic {
                    severity: "error".to_owned(),
                    code: "C003".to_owned(),
                    file: Some(path.to_string_lossy().into_owned()),
                    line: 0,
                    message: "Reference must be a script folder, .ws file, or .rsblob file."
                        .to_owned(),
                });
            }
        }

        let rtti = if has_errors(&diagnostics)
            || cancellation.is_some_and(CancellationToken::is_cancelled)
        {
            if cancellation.is_some_and(CancellationToken::is_cancelled) {
                push_cancelled_once(&mut diagnostics);
            }
            Rtti::default()
        } else {
            load_rtti(rtti_path).map_err(|error| Diagnostic {
                severity: "error".to_owned(),
                code: "IO001".to_owned(),
                file: None,
                line: 0,
                message: error,
            })?
        };

        Ok(CompilationReferences {
            baseline,
            dependencies,
            diagnostics,
            rtti,
        })
    }

    /// Construct a prepared reference environment from already parsed sources.
    pub fn prepare_references_from_sources(
        baseline: Vec<SourceFile>,
        dependencies: Vec<SourceFile>,
        rtti: Rtti,
    ) -> CompilationReferences {
        let mut diagnostics = Vec::new();
        if baseline.is_empty() {
            diagnostics.push(Diagnostic {
                severity: "error".to_owned(),
                code: "C002".to_owned(),
                file: None,
                line: 0,
                message: "No vanilla reference scripts were found.".to_owned(),
            });
        }
        CompilationReferences {
            baseline,
            dependencies,
            diagnostics,
            rtti,
        }
    }

    /// Run the compiler's declaration and semantic stages. The returned
    /// `PreparedCompilation` can be passed to `Assembler::assemble_prepared`.
    pub fn prepare_sources(
        project: Vec<SourceFile>,
        environment: &CompilationReferences,
    ) -> PreparationResult {
        Self::prepare_sources_named(project, environment, "recovered sources", Vec::new(), None)
    }

    pub fn prepare_sources_with_cancel(
        project: Vec<SourceFile>,
        environment: &CompilationReferences,
        cancellation: &CancellationToken,
    ) -> PreparationResult {
        Self::prepare_sources_named(
            project,
            environment,
            "recovered sources",
            Vec::new(),
            Some(cancellation),
        )
    }

    fn prepare_sources_named(
        project: Vec<SourceFile>,
        environment: &CompilationReferences,
        scripts_label: &str,
        mut diagnostics: Vec<Diagnostic>,
        cancellation: Option<&CancellationToken>,
    ) -> PreparationResult {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        for problem in Duplicates::check(&project) {
            diagnostics.push(problem_diagnostic("error", "C009", problem));
        }
        if !project.iter().any(|file| !file.items.is_empty()) {
            diagnostics.push(Diagnostic {
                severity: "error".to_owned(),
                code: "C001".to_owned(),
                file: Some(scripts_label.to_owned()),
                line: 0,
                message: "No WitcherScript declarations were found.".to_owned(),
            });
        }
        diagnostics.extend(environment.diagnostics.clone());
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        if has_errors(&diagnostics) {
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        let baseline = &environment.baseline;
        let dependencies = &environment.dependencies;
        let rtti = &environment.rtti;
        let mut symbols = Symbols::default();

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        symbols.add_enums(baseline, true);
        symbols.add_rtti_enums(rtti);
        if let Err(error) = symbols.extend_enums(dependencies, None::<fn(&SourceFile, i32, String)>)
        {
            diagnostics.push(compile_exception_diagnostic(error));
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        let mut enum_problems = Vec::new();
        if let Err(error) = symbols.extend_enums(
            &project,
            Some(|file: &SourceFile, line: i32, message: String| {
                enum_problems.push(CompileProblem::new(Some(file.path.clone()), line, message));
            }),
        ) {
            diagnostics.push(compile_exception_diagnostic(error));
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        diagnostics.extend(
            enum_problems
                .into_iter()
                .map(|problem| problem_diagnostic("error", "C010", problem)),
        );
        if has_errors(&diagnostics) {
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        symbols.add_type_names(&project);
        symbols.add_type_names(baseline);
        symbols.add_type_names(dependencies);

        // Preserve omitted base-class declarations for lookup without emitting
        // those reference classes in the eventual project blob.
        let mut reference_parents = HashMap::<String, String>::new();
        for file in baseline.iter().chain(dependencies.iter()) {
            for item in &file.items {
                let Item::ClassItem(declaration) = item else {
                    continue;
                };
                if let Some(parent) = &declaration.parent {
                    reference_parents
                        .entry(Symbols::class_key(declaration))
                        .or_insert_with(|| parent.clone());
                }
            }
        }
        for file in &project {
            for item in &file.items {
                let Item::ClassItem(declaration) = item else {
                    continue;
                };
                if declaration.parent.is_none()
                    && declaration.state_machine_of.is_none()
                    && !declaration.is_struct
                {
                    if let Some(parent) = reference_parents.get(&Symbols::class_key(declaration)) {
                        if let Some(class) =
                            symbols.classes.get_mut(&Symbols::class_key(declaration))
                        {
                            class.parent = Some(parent.clone());
                        }
                    }
                }
            }
        }

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        symbols.add_rtti_classes(rtti);
        symbols.resolve_state_parents();

        match UnknownTypes::check(&symbols, &project) {
            Ok(problems) => diagnostics.extend(
                problems
                    .into_iter()
                    .map(|problem| problem_diagnostic("error", "C011", problem)),
            ),
            Err(error) => diagnostics.push(compile_exception_diagnostic(error)),
        }
        if has_errors(&diagnostics) {
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        symbols.add_members(&project, |file, message| {
            diagnostics.push(Diagnostic {
                severity: "error".to_owned(),
                code: "C004".to_owned(),
                file: Some(file.path.clone()),
                line: 1,
                message,
            });
        });
        symbols.add_members(baseline, |file, message| {
            diagnostics.push(Diagnostic {
                severity: "warning".to_owned(),
                code: "R002".to_owned(),
                file: Some(file.path.clone()),
                line: 1,
                message,
            });
        });
        symbols.add_members(dependencies, |file, message| {
            diagnostics.push(Diagnostic {
                severity: "error".to_owned(),
                code: "R003".to_owned(),
                file: Some(file.path.clone()),
                line: 1,
                message,
            });
        });
        symbols.add_rtti_properties(rtti);
        symbols.add_rtti_functions(rtti);
        if has_errors(&diagnostics) {
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        match Extensions::check(&symbols, &project) {
            Ok(problems) => diagnostics.extend(
                problems
                    .into_iter()
                    .map(|problem| problem_diagnostic("error", "C012", problem)),
            ),
            Err(error) => diagnostics.push(compile_exception_diagnostic(error)),
        }
        if has_errors(&diagnostics) {
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        let (default_errors, default_warnings) = DefaultValues::check(&symbols, &project);
        diagnostics.extend(
            default_errors
                .into_iter()
                .map(|problem| problem_diagnostic("error", "C013", problem)),
        );
        if has_errors(&diagnostics) {
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }

        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(&mut diagnostics);
            return PreparationResult {
                prepared: None,
                diagnostics,
            };
        }
        let mut all_references = baseline.clone();
        all_references.extend(dependencies.iter().cloned());
        let mut warnings = IncompleteClasses::check(&symbols, &project, &all_references);
        warnings.extend(DefaultValues::auto_states(
            &symbols,
            &project,
            &all_references,
        ));
        warnings.extend(default_warnings);

        PreparationResult {
            prepared: Some(PreparedCompilation {
                project,
                symbols,
                warnings,
            }),
            diagnostics,
        }
    }

    /// Compile a scripts directory through parsing, semantic preparation, code generation and `.rsblob` assembly.
    pub fn compile_directory(
        scripts: impl AsRef<Path>,
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
    ) -> CompilationResult {
        Self::compile_directory_with_cancel(
            scripts,
            vanilla,
            references,
            rtti_path,
            &CancellationToken::new(),
        )
    }

    pub fn compile_directory_with_cancel(
        scripts: impl AsRef<Path>,
        vanilla: impl AsRef<Path>,
        references: &[PathBuf],
        rtti_path: Option<&Path>,
        cancellation: &CancellationToken,
    ) -> CompilationResult {
        let preparation = Self::prepare_directory_with_cancel(
            scripts,
            vanilla,
            references,
            rtti_path,
            cancellation,
        );
        Self::assemble_preparation(preparation, cancellation)
    }

    /// Compile already parsed project sources against a reusable declaration environment.
    pub fn compile_sources(
        project: Vec<SourceFile>,
        environment: &CompilationReferences,
    ) -> CompilationResult {
        let preparation = Self::prepare_sources(project, environment);
        Self::assemble_preparation(preparation, &CancellationToken::new())
    }

    pub fn compile_sources_with_cancel(
        project: Vec<SourceFile>,
        environment: &CompilationReferences,
        cancellation: &CancellationToken,
    ) -> CompilationResult {
        let preparation = Self::prepare_sources_with_cancel(project, environment, cancellation);
        Self::assemble_preparation(preparation, cancellation)
    }

    fn assemble_preparation(
        preparation: PreparationResult,
        cancellation: &CancellationToken,
    ) -> CompilationResult {
        let mut diagnostics = preparation.diagnostics;
        let Some(prepared) = preparation.prepared else {
            return CompilationResult {
                blob: None,
                diagnostics,
            };
        };
        if cancellation.is_cancelled() {
            push_cancelled_once(&mut diagnostics);
            return CompilationResult {
                blob: None,
                diagnostics,
            };
        }

        match Assembler::assemble_prepared(&prepared) {
            Ok(assembled) => {
                diagnostics.extend(warning_diagnostics(&assembled.warnings));
                if cancellation.is_cancelled() {
                    push_cancelled_once(&mut diagnostics);
                    return CompilationResult {
                        blob: None,
                        diagnostics,
                    };
                }
                match NameCollisions::find(&assembled.bytes, &prepared.symbols) {
                    Ok(collisions) => diagnostics.extend(collisions),
                    Err(error) => diagnostics.push(Diagnostic {
                        severity: "error".to_owned(),
                        code: "IO001".to_owned(),
                        file: None,
                        line: 0,
                        message: error.to_string(),
                    }),
                }
                let blob = if has_errors(&diagnostics) {
                    None
                } else {
                    Some(assembled.bytes)
                };
                CompilationResult { blob, diagnostics }
            }
            Err(AssemblyFailure { problems, warnings }) => {
                // The C# appends the deferred W001 warnings in a `finally`
                // that runs before the CompileFailedException catch, so the
                // warnings precede the C005 errors in the diagnostic list.
                diagnostics.extend(warning_diagnostics(&warnings));
                diagnostics.extend(
                    problems
                        .into_iter()
                        .map(|problem| problem_diagnostic("error", "C005", problem)),
                );
                CompilationResult {
                    blob: None,
                    diagnostics,
                }
            }
        }
    }
}

fn warning_diagnostics(warnings: &[CompileProblem]) -> Vec<Diagnostic> {
    warnings
        .iter()
        .map(|problem| Diagnostic {
            severity: "warning".to_owned(),
            code: "W001".to_owned(),
            file: problem.file.clone(),
            line: problem.line,
            message: problem.text.clone(),
        })
        .collect()
}

fn cancelled_diagnostic() -> Diagnostic {
    Diagnostic {
        severity: "error".to_owned(),
        code: "CANCEL".to_owned(),
        file: None,
        line: 0,
        message: "Compilation cancelled.".to_owned(),
    }
}

fn push_cancelled_once(diagnostics: &mut Vec<Diagnostic>) {
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "CANCEL")
    {
        diagnostics.push(cancelled_diagnostic());
    }
}

fn load_rtti(path: Option<&Path>) -> Result<Rtti, String> {
    match path {
        None => Rtti::load_built_in().map_err(|error| error.to_string()),
        Some(path) => Rtti::load_path(path).map_err(|error| error.to_string()),
    }
}

fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == "error")
}

fn problem_diagnostic(severity: &str, code: &str, problem: CompileProblem) -> Diagnostic {
    Diagnostic {
        severity: severity.to_owned(),
        code: code.to_owned(),
        file: problem.file,
        line: problem.line,
        message: problem.text,
    }
}

fn compile_exception_diagnostic(error: CompileException) -> Diagnostic {
    Diagnostic {
        severity: "error".to_owned(),
        code: "C007".to_owned(),
        file: None,
        line: error.line,
        message: error.message,
    }
}

fn io_diagnostic(error: io::Error) -> Diagnostic {
    Diagnostic {
        severity: "error".to_owned(),
        code: "IO001".to_owned(),
        file: None,
        line: 0,
        message: error.to_string(),
    }
}

/// Read `.ws` files recursively. Successful files and diagnostics are both
/// returned in stable path order, independent of directory enumeration order.
fn read_scripts(
    directory: &Path,
    declarations_only: bool,
    diagnostics: &mut Vec<Diagnostic>,
    cancellation: Option<&CancellationToken>,
) -> io::Result<Vec<SourceFile>> {
    if !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Script directory not found: {}", directory.display()),
        ));
    }

    let mut paths = Vec::new();
    if let Err(error) = collect_script_paths(directory, &mut paths, cancellation) {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(diagnostics);
            return Ok(Vec::new());
        }
        return Err(error);
    }
    paths.sort_by(|left, right| ordinal_ignore_case_key(left).cmp(&ordinal_ignore_case_key(right)));

    let mut files = Vec::new();
    let mut problems = Vec::new();
    for path in paths {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            push_cancelled_once(diagnostics);
            break;
        }
        let relative = path
            .strip_prefix(directory)
            .unwrap_or(path.as_path())
            .to_string_lossy()
            .into_owned();
        match fs::read(&path) {
            Ok(bytes) => {
                let source = text_decoding::decode(&bytes);
                match Parser::parse_source(&source, declarations_only) {
                    Ok(items) => files.push(SourceFile::new(relative, items)),
                    Err(error) => problems.push(Diagnostic {
                        severity: (if declarations_only {
                            "warning"
                        } else {
                            "error"
                        })
                        .to_owned(),
                        code: (if declarations_only { "R001" } else { "C006" }).to_owned(),
                        file: Some(path.to_string_lossy().into_owned()),
                        line: error.line,
                        message: error.message,
                    }),
                }
            }
            Err(error) => problems.push(Diagnostic {
                severity: "error".to_owned(),
                code: "IO002".to_owned(),
                file: Some(path.to_string_lossy().into_owned()),
                line: 0,
                message: error.to_string(),
            }),
        }
    }

    problems.sort_by(|left, right| {
        let left_file = left.file.as_deref().unwrap_or("");
        let right_file = right.file.as_deref().unwrap_or("");
        ordinal_ignore_case_str(left_file, right_file).then(left.line.cmp(&right.line))
    });
    diagnostics.extend(problems);
    Ok(files)
}

fn collect_script_paths(
    directory: &Path,
    paths: &mut Vec<PathBuf>,
    cancellation: Option<&CancellationToken>,
) -> io::Result<()> {
    if cancellation.is_some_and(CancellationToken::is_cancelled) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Compilation cancelled.",
        ));
    }
    for entry in fs::read_dir(directory)? {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Compilation cancelled.",
            ));
        }
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_script_paths(&path, paths, cancellation)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("ws"))
        {
            paths.push(path);
        }
    }
    Ok(())
}

fn ordinal_ignore_case_key(path: &Path) -> Vec<u16> {
    ordinal_ignore_case_utf16(&path.to_string_lossy())
}

fn ordinal_ignore_case_str(left: &str, right: &str) -> std::cmp::Ordering {
    ordinal_ignore_case_utf16(left).cmp(&ordinal_ignore_case_utf16(right))
}

/// Approximate .NET OrdinalIgnoreCase by applying only one-code-point Unicode
/// uppercase mappings, then comparing UTF-16 units. Expanding mappings are
/// deliberately left unchanged rather than changing string length.
fn ordinal_ignore_case_utf16(value: &str) -> Vec<u16> {
    let mut result = Vec::new();
    for character in value.chars() {
        let mut uppercase = character.to_uppercase();
        let first = uppercase.next().unwrap_or(character);
        let mapped = if uppercase.next().is_none() {
            first
        } else {
            character
        };
        let mut units = [0_u16; 2];
        result.extend_from_slice(mapped.encode_utf16(&mut units));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::ClassDecl;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("smr-{label}-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn reference_environment_requires_vanilla_declarations() {
        let root = temporary_directory("empty-vanilla");
        fs::create_dir_all(&root).unwrap();
        let result = Compiler::prepare_references(&root, &[], None, &[]).unwrap();
        assert!(result.baseline.is_empty());
        assert_eq!(result.diagnostics[0].code, "C002");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reads_nested_scripts_in_stable_relative_path_order() {
        let root = temporary_directory("script-order");
        fs::create_dir_all(root.join("z")).unwrap();
        fs::create_dir_all(root.join("A")).unwrap();
        fs::write(root.join("z/last.ws"), "enum ELast { A }").unwrap();
        fs::write(root.join("A/first.ws"), "enum EFirst { A }").unwrap();
        let mut diagnostics = Vec::new();
        let files = read_scripts(&root, true, &mut diagnostics, None).unwrap();
        assert!(diagnostics.is_empty());
        assert_eq!(files[0].path, "A/first.ws");
        assert_eq!(files[1].path, "z/last.ws");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stops_semantic_preparation_when_duplicate_declarations_exist() {
        let baseline = vec![SourceFile::new(
            "vanilla.ws",
            vec![Item::ClassItem(ClassDecl {
                name: "CObject".to_owned(),
                ..ClassDecl::default()
            })],
        )];
        let environment =
            Compiler::prepare_references_from_sources(baseline, Vec::new(), Rtti::default());
        let project = vec![
            SourceFile::new(
                "a.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "CRepeated".to_owned(),
                    ..ClassDecl::default()
                })],
            ),
            SourceFile::new(
                "b.ws",
                vec![Item::ClassItem(ClassDecl {
                    name: "CRepeated".to_owned(),
                    ..ClassDecl::default()
                })],
            ),
        ];
        let result = Compiler::prepare_sources(project, &environment);
        assert!(result.prepared.is_none());
        assert!(result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "C009"));
    }

    #[test]
    fn compiles_a_small_enum_only_project_through_blob_assembly() {
        let root = temporary_directory("end-to-end-compile");
        let scripts = root.join("mod");
        let vanilla = root.join("vanilla");
        fs::create_dir_all(&scripts).unwrap();
        fs::create_dir_all(&vanilla).unwrap();
        fs::write(
            scripts.join("project.ws"),
            "enum EProject { First, Second }",
        )
        .unwrap();
        fs::write(vanilla.join("base.ws"), "enum EVanilla { Existing }").unwrap();

        let result = Compiler::compile_directory(&scripts, &vanilla, &[], None);
        assert!(result.success(), "diagnostics: {:?}", result.diagnostics);
        let blob = result.blob.expect("successful compile must produce a blob");
        assert!(blob.len() > 16);
        assert!(crate::script_blob::ScriptBlob::from_bytes(&blob, "compiled.rsblob").is_ok());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pre_cancelled_directory_compile_returns_cancel_diagnostic_without_blob() {
        let token = CancellationToken::new();
        token.cancel();
        let result = Compiler::compile_directory_with_cancel(
            "missing-project",
            "missing-vanilla",
            &[],
            None,
            &token,
        );
        assert!(result.blob.is_none());
        assert!(result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "CANCEL"));
    }

    #[test]
    fn compilation_result_success_requires_blob_and_no_errors() {
        let success = CompilationResult {
            blob: Some(vec![1, 2, 3]),
            diagnostics: Vec::new(),
        };
        assert!(success.success());
        let failed = CompilationResult {
            blob: Some(vec![1]),
            diagnostics: vec![Diagnostic {
                severity: "error".to_owned(),
                code: "C005".to_owned(),
                file: None,
                line: 0,
                message: "bad".to_owned(),
            }],
        };
        assert!(!failed.success());
    }

    #[test]
    fn warning_problems_are_kept_separate_until_codegen() {
        let prepared = PreparedCompilation {
            project: Vec::new(),
            symbols: Symbols::default(),
            warnings: vec![CompileProblem::new(
                Some("test.ws".to_owned()),
                3,
                "warning",
            )],
        };
        assert_eq!(prepared.warnings[0].line, 3);
        assert_eq!(prepared.warning_diagnostics()[0].code, "W001");
    }
}
