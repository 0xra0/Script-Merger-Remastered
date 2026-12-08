//! Rust port of the WSCompiler command-line contracts.
//!
//! This crate ports option validation, portable settings persistence, command
//! selection and machine-readable result formatting from `WSCompiler.Cli`.
//! Actual `compile` execution remains gated on the not-yet-complete Rust
//! code-generation and assembler backend; this crate never reports a
//! pre-assembly check as a successful full compile.

// See the note in `wscompiler-core`: wide ported signatures are deliberate.
#![allow(clippy::type_complexity)]
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use wscompiler_core::{CancellationToken, Compiler, Diagnostic};

pub const VERSION: &str = concat!("WSCompiler ", env!("CARGO_PKG_VERSION"));

pub const HELP: &str = r#"WitcherScript compiler for Remastered 5.x

WSCompiler compile --scripts <folder> [--vanilla <scripts-folder>]
    [--out <folder|file.rsblob>] [--overwrite] [--json]
    [--reference <scripts-folder|file.ws|file.rsblob>]...
    [--rtti <dump.xml|slim.txt|slim.txt.gz>]
WSCompiler check --scripts <folder> [--vanilla <scripts-folder>]
    [--reference <path>]... [--rtti <file>] [--json]
WSCompiler config --vanilla <scripts-folder>
WSCompiler config

compile writes precompiled.rsblob in the current working directory by default.
--out accepts a folder or an explicit .rsblob filename.
--overwrite replaces an existing output only after successful compilation.
check runs the same compilation checks without writing a blob.
config saves the default vanilla path beside WSCompiler.exe in WSCompiler.settings.json.
config without options displays that path. --vanilla overrides it for one command.

--reference adds declarations only; reference code is never included in output.
References are read in the supplied order. No installed mods are autodetected.
--rtti overrides the embedded native declarations; vanilla scripts are still required.
--json writes one machine-readable result and diagnostics, without progress text.

Example (PowerShell; replace the example folders with your script folders):
  .\WSCompiler.exe compile --scripts "My Mod\scripts" --vanilla "Vanilla Scripts" --out build

Folder inputs contain loose .ws files. Pass a precompiled mod's .rsblob explicitly.
No game launch or deployment. Only config saves settings.
Exit codes: 0 success; 1 compilation/input failure; 2 command/output error; 130 cancelled.
--help / --version / compile --help / check --help / config --help"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError(pub String);

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for CliError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileOptions {
    pub scripts: PathBuf,
    pub vanilla: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub rtti: Option<PathBuf>,
    pub overwrite: bool,
    pub references: Vec<PathBuf>,
}

impl CompileOptions {
    /// Parse the full argv slice, including the leading `compile` or `check`
    /// command, using the supplied working directory for `GetFullPath` parity.
    pub fn parse(args: &[String], check_only: bool, current_dir: &Path) -> Result<Self, CliError> {
        let (scripts, vanilla, output, rtti, overwrite, references) =
            parse_option_cursor(args, check_only, current_dir)?;
        let scripts =
            scripts.ok_or_else(|| CliError("--scripts <folder> is required.".to_owned()))?;

        let output = if check_only {
            None
        } else {
            let mut output = output.unwrap_or_else(|| full_path(current_dir, "precompiled.rsblob"));
            let ends_with_rsblob = output
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".rsblob");
            if output.is_dir() || !ends_with_rsblob {
                output.push("precompiled.rsblob");
            }

            if references
                .iter()
                .any(|path| ordinal_ignore_case_path_eq(path, &output))
            {
                return Err(CliError(
                    "Output cannot replace a reference input.".to_owned(),
                ));
            }

            if output.is_file() && !overwrite {
                return Err(CliError(format!(
                    "Output already exists: {}. Rerun with --overwrite to replace it.",
                    output.display()
                )));
            }
            Some(output)
        };

        Ok(Self {
            scripts,
            vanilla,
            output,
            rtti,
            overwrite,
            references,
        })
    }
}

// Cursor-based implementation of the original C# option loop. Kept separate
// from the public wrapper to make value consumption explicit and testable.
fn parse_option_cursor(
    args: &[String],
    check_only: bool,
    current_dir: &Path,
) -> Result<
    (
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
        bool,
        Vec<PathBuf>,
    ),
    CliError,
> {
    let mut scripts = None;
    let mut vanilla = None;
    let mut output = None;
    let mut rtti = None;
    let mut overwrite = false;
    let mut references = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 1;

    while i < args.len() {
        let option = &args[i];
        if option != "--reference" && !seen.insert(option.as_str()) {
            return Err(CliError(format!("Repeated option: {option}")));
        }
        i += 1;

        if option == "--json" {
            continue;
        }
        if check_only && (option == "--out" || option == "--overwrite") {
            return Err(CliError(format!(
                "{option} applies to compile. The check command never writes a blob."
            )));
        }
        if option == "--overwrite" {
            overwrite = true;
            continue;
        }
        if !matches!(
            option.as_str(),
            "--scripts" | "--vanilla" | "--out" | "--reference" | "--rtti"
        ) {
            return Err(CliError(format!("Unknown option: {option}")));
        }
        if i >= args.len() || args[i].starts_with("--") || args[i].trim().is_empty() {
            return Err(CliError(format!("Missing value for {option}")));
        }
        let value = full_path(current_dir, &args[i]);
        match option.as_str() {
            "--scripts" => scripts = Some(value),
            "--vanilla" => vanilla = Some(value),
            "--out" => output = Some(value),
            "--reference" => references.push(value),
            "--rtti" => rtti = Some(value),
            _ => unreachable!(),
        }
        i += 1;
    }

    Ok((scripts, vanilla, output, rtti, overwrite, references))
}

fn full_path(current_dir: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    let base = if current_dir.is_absolute() {
        current_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(current_dir)
    };
    normalize_path(if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    })
}

/// Lexically normalize an absolute path without requiring the target to exist,
/// matching `Path.GetFullPath` rather than `canonicalize`/symlink resolution.
fn normalize_path(path: PathBuf) -> PathBuf {
    let mut normalized = PathBuf::new();
    let mut unresolved_parents = 0usize;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if normalized.file_name().is_some() {
                    normalized.pop();
                } else if !normalized.has_root() {
                    unresolved_parents += 1;
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    for _ in 0..unresolved_parents {
        normalized.push("..");
    }
    normalized
}

fn ordinal_ignore_case_path_eq(left: &Path, right: &Path) -> bool {
    ordinal_ignore_case(left.to_string_lossy().as_ref())
        == ordinal_ignore_case(right.to_string_lossy().as_ref())
}

fn ordinal_ignore_case(value: &str) -> Vec<u16> {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Help,
    Version,
    Config { vanilla: Option<PathBuf> },
    Compile { options: CompileOptions, json: bool },
    Check { options: CompileOptions, json: bool },
}

pub fn parse_command(args: &[String], current_dir: &Path) -> Result<CliCommand, CliError> {
    if args.is_empty()
        || (args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h" | "help"))
        || (args.len() == 2
            && matches!(args[0].as_str(), "compile" | "check" | "config")
            && matches!(args[1].as_str(), "--help" | "-h"))
    {
        return Ok(CliCommand::Help);
    }
    if args.len() == 1 && args[0] == "--version" {
        return Ok(CliCommand::Version);
    }

    let json = args.iter().any(|argument| argument == "--json");
    match args.first().map(String::as_str) {
        Some("config") => {
            if args.len() == 3 && args[1] == "--vanilla" && !args[2].starts_with("--") {
                Ok(CliCommand::Config {
                    vanilla: Some(full_path(current_dir, &args[2])),
                })
            } else if args.len() == 1 {
                Ok(CliCommand::Config { vanilla: None })
            } else {
                Err(CliError(
                    "Use config --vanilla <scripts-folder> to save the default, or config to display it."
                        .to_owned(),
                ))
            }
        }
        Some("compile") | Some("check") => {
            let check_only = args[0] == "check";
            let options = CompileOptions::parse(args, check_only, current_dir)?;
            if check_only {
                Ok(CliCommand::Check { options, json })
            } else {
                Ok(CliCommand::Compile { options, json })
            }
        }
        _ => Err(CliError(
            "Expected compile, check or config. Use --help for examples.".to_owned(),
        )),
    }
}

#[derive(Debug)]
pub enum SettingsError {
    Io(io::Error),
    Invalid(String),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl Error for SettingsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

pub struct CompilerSettings;

impl CompilerSettings {
    pub const FILE_NAME: &'static str = "WSCompiler.settings.json";

    pub fn file_path(base_directory: &Path) -> PathBuf {
        base_directory.join(Self::FILE_NAME)
    }

    pub fn beside_executable() -> io::Result<PathBuf> {
        let executable = std::env::current_exe()?;
        let directory = executable.parent().unwrap_or_else(|| Path::new("."));
        Ok(Self::file_path(directory))
    }

    pub fn load_vanilla(settings_path: &Path) -> Result<Option<PathBuf>, SettingsError> {
        if !settings_path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(settings_path).map_err(SettingsError::Io)?;
        let text = wscompiler_core::text_decoding::decode(&bytes);
        let parsed: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
            SettingsError::Invalid(format!(
                "Cannot read settings: {}. Run config --vanilla <scripts-folder> to save a new default, or pass --vanilla.",
                settings_path.display()
            ))
        })?;

        if parsed.is_null() {
            return Ok(None);
        }
        let Some(object) = parsed.as_object() else {
            return Err(SettingsError::Invalid(format!(
                "Cannot read settings: {}. Run config --vanilla <scripts-folder> to save a new default, or pass --vanilla.",
                settings_path.display()
            )));
        };
        match object.get("vanilla") {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(value)) if value.trim().is_empty() => Ok(None),
            Some(serde_json::Value::String(value)) => Ok(Some(PathBuf::from(value))),
            Some(_) => Err(SettingsError::Invalid(format!(
                "Cannot read settings: {}. Run config --vanilla <scripts-folder> to save a new default, or pass --vanilla.",
                settings_path.display()
            ))),
        }
    }

    pub fn save_vanilla(settings_path: &Path, directory: &Path) -> Result<PathBuf, SettingsError> {
        let current_dir = std::env::current_dir().map_err(SettingsError::Io)?;
        let vanilla = normalize_path(if directory.is_absolute() {
            directory.to_path_buf()
        } else {
            current_dir.join(directory)
        });
        if !vanilla.is_dir() {
            return Err(SettingsError::Invalid(format!(
                "Vanilla scripts folder does not exist: {}",
                vanilla.display()
            )));
        }
        // System.Text.Json's default encoder escapes non-Basic-Latin and
        // HTML-sensitive characters. Keep this tiny settings document byte-
        // compatible rather than relying on serde_json's different defaults.
        let contents = format!(
            "{{\n  \"vanilla\": {}\n}}",
            json_string(&vanilla.to_string_lossy())
        );
        fs::write(settings_path, contents).map_err(SettingsError::Io)?;
        Ok(vanilla)
    }
}

/// Encode strings using the conservative escaping policy of
/// `System.Text.Json`'s default JavaScript encoder (Basic Latin plus the
/// HTML-sensitive set). This matters for paths and diagnostics containing
/// Cyrillic or other non-ASCII text.
fn json_string(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\u{8}' => output.push_str("\\b"),
            '\t' => output.push_str("\\t"),
            '\n' => output.push_str("\\n"),
            '\u{c}' => output.push_str("\\f"),
            '\r' => output.push_str("\\r"),
            character if character.is_control() => {
                output.push_str(&format!("\\u{:04X}", character as u32));
            }
            character
                if !character.is_ascii()
                    || matches!(character, '\'' | '&' | '+' | '<' | '>' | '`') =>
            {
                let mut units = [0_u16; 2];
                for unit in character.encode_utf16(&mut units).iter() {
                    output.push_str(&format!("\\u{unit:04X}"));
                }
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

/// Exact top-level JSON shape written by `Program.WriteResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct CliResult {
    pub success: bool,
    pub output: Option<String>,
    pub bytes: i32,
    pub seconds: f64,
    pub diagnostics: Vec<Diagnostic>,
}

impl CliResult {
    pub fn to_json_line(&self) -> String {
        let success = serde_json::to_string(&self.success).expect("bool is JSON serializable");
        let output = if self.success {
            self.output
                .as_deref()
                .map(json_string)
                .unwrap_or_else(|| "null".to_owned())
        } else {
            "null".to_owned()
        };
        let bytes = serde_json::to_string(&self.bytes).expect("usize is JSON serializable");
        let seconds = serde_json::to_string(&self.seconds).unwrap_or_else(|_| "null".to_owned());
        let diagnostics = self
            .diagnostics
            .iter()
            .map(|diagnostic| {
                let severity = json_string(&diagnostic.severity);
                let code = json_string(&diagnostic.code);
                let file = diagnostic
                    .file
                    .as_deref()
                    .map(json_string)
                    .unwrap_or_else(|| "null".to_owned());
                let line = diagnostic.line.to_string();
                let message = json_string(&diagnostic.message);
                format!(
                    "{{\"severity\":{severity},\"code\":{code},\"file\":{file},\"line\":{line},\"message\":{message}}}"
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"success\":{success},\"output\":{output},\"bytes\":{bytes},\"seconds\":{seconds},\"diagnostics\":[{diagnostics}]}}"
        )
    }

    pub fn console_diagnostic(diagnostic: &Diagnostic) -> String {
        format!(
            "{}({}): {} {}: {}",
            diagnostic.file.as_deref().unwrap_or("compiler"),
            diagnostic.line,
            diagnostic.severity,
            diagnostic.code,
            diagnostic.message
        )
    }
}

/// Captured process output from one CLI invocation. The binary entry point writes
/// these lines to stdout/stderr and exits with `exit_code`; tests and the egui
/// application can use the same command contract without owning process I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRunResult {
    pub exit_code: i32,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

/// Execute the command using the current working directory and a settings file
/// beside the current executable. This is the portable equivalent of
/// `CommandLine.Run(args)` in the original C# CLI.
pub fn run(args: &[String]) -> CliRunResult {
    let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let settings_path = CompilerSettings::beside_executable()
        .unwrap_or_else(|_| CompilerSettings::file_path(&current_dir));
    run_with_context(
        args,
        &current_dir,
        &settings_path,
        &CancellationToken::for_process(),
    )
}

/// Testable/embeddable command runner. Cancellation is cooperative and shared
/// with the compiler core; no output replacement occurs after cancellation.
pub fn run_with_context(
    args: &[String],
    current_dir: &Path,
    settings_path: &Path,
    cancellation: &CancellationToken,
) -> CliRunResult {
    let json = args.iter().any(|argument| argument == "--json");
    let started = Instant::now();
    let command = match parse_command(args, current_dir) {
        Ok(command) => command,
        Err(error) => return cli_error(json, error.0, started.elapsed().as_secs_f64()),
    };

    match command {
        CliCommand::Help => CliRunResult {
            exit_code: 0,
            stdout: vec![VERSION.to_owned(), HELP.to_owned()],
            stderr: Vec::new(),
        },
        CliCommand::Version => CliRunResult {
            exit_code: 0,
            stdout: vec![VERSION.to_owned()],
            stderr: Vec::new(),
        },
        CliCommand::Config { vanilla } => {
            if let Some(directory) = vanilla {
                if let Err(error) = CompilerSettings::save_vanilla(settings_path, &directory) {
                    return cli_error(json, error.to_string(), started.elapsed().as_secs_f64());
                }
            }
            match CompilerSettings::load_vanilla(settings_path) {
                Ok(vanilla) => CliRunResult {
                    exit_code: 0,
                    stdout: config_summary(settings_path, vanilla.as_deref())
                        .lines()
                        .map(str::to_owned)
                        .collect(),
                    stderr: Vec::new(),
                },
                Err(error) => cli_error(json, error.to_string(), started.elapsed().as_secs_f64()),
            }
        }
        CliCommand::Compile { options, json } => run_compile_or_check(
            options,
            false,
            json,
            current_dir,
            settings_path,
            cancellation,
            started,
        ),
        CliCommand::Check { options, json } => run_compile_or_check(
            options,
            true,
            json,
            current_dir,
            settings_path,
            cancellation,
            started,
        ),
    }
}

fn run_compile_or_check(
    options: CompileOptions,
    check_only: bool,
    json: bool,
    _current_dir: &Path,
    settings_path: &Path,
    cancellation: &CancellationToken,
    started: Instant,
) -> CliRunResult {
    let vanilla = match options.vanilla.clone() {
        Some(path) => Some(path),
        None => match CompilerSettings::load_vanilla(settings_path) {
            Ok(path) => path,
            Err(error) => {
                return cli_error(json, error.to_string(), started.elapsed().as_secs_f64())
            }
        },
    };
    let Some(vanilla) = vanilla else {
        return cli_error(
            json,
            "Provide --vanilla <scripts-folder>, or save a default with config --vanilla <scripts-folder>.".to_owned(),
            started.elapsed().as_secs_f64(),
        );
    };

    let mut stdout = Vec::new();
    if !json {
        stdout.push(
            if check_only {
                "Checking scripts..."
            } else {
                "Compiling..."
            }
            .to_owned(),
        );
    }

    let result = Compiler::compile_directory_with_cancel(
        &options.scripts,
        &vanilla,
        &options.references,
        options.rtti.as_deref(),
        cancellation,
    );

    if result
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "CANCEL")
    {
        let elapsed = started.elapsed().as_secs_f64();
        let cli_result = CliResult {
            success: false,
            output: None,
            bytes: 0,
            seconds: elapsed,
            diagnostics: result.diagnostics,
        };
        if json {
            stdout.push(cli_result.to_json_line());
        } else {
            let mut stderr = cli_result
                .diagnostics
                .iter()
                .map(CliResult::console_diagnostic)
                .collect::<Vec<_>>();
            stdout.push("Cancelled; output was not replaced.".to_owned());
            let (errors, warnings) = diagnostic_counts(&cli_result.diagnostics);
            stdout.push(format!("{errors} error(s), {warnings} warning(s)."));
            return CliRunResult {
                exit_code: 130,
                stdout,
                stderr: std::mem::take(&mut stderr),
            };
        }
        return CliRunResult {
            exit_code: 130,
            stdout,
            stderr: Vec::new(),
        };
    }

    if result.success() && !check_only {
        let output = options
            .output
            .as_ref()
            .expect("compile options always have an output path");
        let bytes = result
            .blob
            .as_deref()
            .expect("successful compilation has a blob");
        if let Err(error) = write_output(output, bytes, options.overwrite) {
            return cli_error(json, error.to_string(), started.elapsed().as_secs_f64());
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    let blob_length = result.blob.as_ref().map_or(0, Vec::len);
    let output = if check_only {
        None
    } else {
        options
            .output
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
    };
    let cli_result = CliResult {
        success: result.success(),
        output,
        bytes: i32::try_from(blob_length).unwrap_or(i32::MAX),
        seconds: elapsed,
        diagnostics: result.diagnostics,
    };

    if json {
        stdout.push(cli_result.to_json_line());
        return CliRunResult {
            exit_code: if cli_result.success { 0 } else { 1 },
            stdout,
            stderr: Vec::new(),
        };
    }

    let stderr = cli_result
        .diagnostics
        .iter()
        .map(CliResult::console_diagnostic)
        .collect();
    let summary = if !cli_result.success {
        if check_only {
            "Check failed; no output was written.".to_owned()
        } else {
            "Compilation failed; output was not replaced.".to_owned()
        }
    } else if check_only {
        format!("Check passed in {:.3}s; no output was written.", elapsed)
    } else {
        format!(
            "Compiled {} bytes in {:.3}s: {}",
            format_grouped(blob_length),
            elapsed,
            options
                .output
                .as_ref()
                .expect("compile output path")
                .display()
        )
    };
    stdout.push(summary);
    let (errors, warnings) = diagnostic_counts(&cli_result.diagnostics);
    stdout.push(format!("{errors} error(s), {warnings} warning(s)."));
    CliRunResult {
        exit_code: if cli_result.success { 0 } else { 1 },
        stdout,
        stderr,
    }
}

fn diagnostic_counts(diagnostics: &[Diagnostic]) -> (usize, usize) {
    diagnostics
        .iter()
        .fold((0, 0), |(errors, warnings), diagnostic| {
            match diagnostic.severity.as_str() {
                "error" => (errors + 1, warnings),
                "warning" => (errors, warnings + 1),
                _ => (errors, warnings),
            }
        })
}

fn format_grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut output = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            output.push(',');
        }
        output.push(character);
    }
    output
}

fn cli_error(json: bool, message: String, seconds: f64) -> CliRunResult {
    let diagnostic = Diagnostic {
        severity: "error".to_owned(),
        code: "CLI001".to_owned(),
        file: None,
        line: 0,
        message,
    };
    if json {
        CliRunResult {
            exit_code: 2,
            stdout: vec![CliResult {
                success: false,
                output: None,
                bytes: 0,
                seconds,
                diagnostics: vec![diagnostic],
            }
            .to_json_line()],
            stderr: Vec::new(),
        }
    } else {
        CliRunResult {
            exit_code: 2,
            stdout: vec![
                "Command failed; no output was written. Use --help for examples.".to_owned(),
                "1 error(s), 0 warning(s).".to_owned(),
            ],
            stderr: vec![CliResult::console_diagnostic(&diagnostic)],
        }
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write to a same-directory temporary file and commit only after the complete
/// byte stream has been flushed. Existing output is preserved on failed writes.
pub fn write_output(output: &Path, bytes: &[u8], overwrite: bool) -> io::Result<()> {
    let directory = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)?;
    let (temporary, mut file) = create_temporary_file(directory)?;
    let write_result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = match write_result {
        Ok(()) => commit_temporary_file(&temporary, output, overwrite),
        Err(error) => Err(error),
    };
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_temporary_file(directory: &Path) -> io::Result<(PathBuf, File)> {
    for _ in 0..64 {
        let path = temporary_sibling(directory, "tmp");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Could not allocate a temporary compiler output file.",
    ))
}

fn temporary_sibling(directory: &Path, suffix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    directory.join(format!(
        ".wscompiler-{}-{nanos}-{counter}.{suffix}",
        std::process::id()
    ))
}

#[cfg(unix)]
fn commit_temporary_file(temporary: &Path, output: &Path, overwrite: bool) -> io::Result<()> {
    if overwrite {
        fs::rename(temporary, output)
    } else {
        fs::hard_link(temporary, output)?;
        let _ = fs::remove_file(temporary);
        Ok(())
    }
}

#[cfg(windows)]
fn commit_temporary_file(temporary: &Path, output: &Path, overwrite: bool) -> io::Result<()> {
    if !overwrite {
        // On Windows rename fails if the destination already exists, matching
        // File.Move(..., overwrite: false) without requiring filesystem hard links.
        return fs::rename(temporary, output);
    }
    if !output.exists() {
        return fs::rename(temporary, output);
    }
    let directory = output.parent().unwrap_or_else(|| Path::new("."));
    let backup = temporary_sibling(directory, "bak");
    fs::rename(output, &backup)?;
    match fs::rename(temporary, output) {
        Ok(()) => {
            let _ = fs::remove_file(backup);
            Ok(())
        }
        Err(error) => {
            let _ = fs::rename(&backup, output);
            Err(error)
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn commit_temporary_file(temporary: &Path, output: &Path, overwrite: bool) -> io::Result<()> {
    if !overwrite {
        fs::hard_link(temporary, output)?;
        let _ = fs::remove_file(temporary);
        return Ok(());
    }
    let directory = output.parent().unwrap_or_else(|| Path::new("."));
    if !output.exists() {
        return fs::rename(temporary, output);
    }
    let backup = temporary_sibling(directory, "bak");
    fs::rename(output, &backup)?;
    match fs::rename(temporary, output) {
        Ok(()) => {
            let _ = fs::remove_file(backup);
            Ok(())
        }
        Err(error) => {
            let _ = fs::rename(&backup, output);
            Err(error)
        }
    }
}

/// Text emitted by the original `config` command after loading/saving settings.
pub fn config_summary(settings_path: &Path, vanilla: Option<&Path>) -> String {
    format!(
        "Default vanilla scripts: {}\nSettings: {}",
        vanilla
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Not set".to_owned()),
        settings_path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("wscompiler-{label}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_paths_and_allows_multiple_reference_inputs() {
        let root = temp_dir("options");
        let parsed = CompileOptions::parse(
            &args(&[
                "compile",
                "--scripts",
                "mod/scripts",
                "--reference",
                "ref-a",
                "--reference",
                "ref-b",
                "--json",
            ]),
            false,
            &root,
        )
        .unwrap();
        assert_eq!(parsed.scripts, root.join("mod/scripts"));
        assert_eq!(
            parsed.references,
            vec![root.join("ref-a"), root.join("ref-b")]
        );
        assert_eq!(parsed.output, Some(root.join("precompiled.rsblob")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_duplicate_options_but_not_repeated_references() {
        let root = temp_dir("duplicates");
        let duplicate = CompileOptions::parse(
            &args(&["compile", "--scripts", "a", "--scripts", "b"]),
            false,
            &root,
        );
        assert_eq!(duplicate.unwrap_err().0, "Repeated option: --scripts");
        let repeated_json = CompileOptions::parse(
            &args(&["compile", "--scripts", "a", "--json", "--json"]),
            false,
            &root,
        );
        assert_eq!(repeated_json.unwrap_err().0, "Repeated option: --json");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn check_rejects_output_mutation_flags() {
        let root = temp_dir("check-flags");
        let error = CompileOptions::parse(
            &args(&["check", "--scripts", "a", "--out", "b.rsblob"]),
            true,
            &root,
        )
        .unwrap_err();
        assert!(error.0.contains("The check command never writes a blob"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn output_directory_is_converted_to_default_blob_name() {
        let root = temp_dir("output-dir");
        let output_dir = root.join("build");
        fs::create_dir_all(&output_dir).unwrap();
        let parsed = CompileOptions::parse(
            &args(&["compile", "--scripts", "mod", "--out", "build"]),
            false,
            &root,
        )
        .unwrap();
        assert_eq!(parsed.output, Some(output_dir.join("precompiled.rsblob")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn protects_existing_output_and_rejects_reference_overwrite() {
        let root = temp_dir("output-protection");
        let existing = root.join("existing.rsblob");
        fs::write(&existing, b"existing").unwrap();
        let no_overwrite = CompileOptions::parse(
            &args(&["compile", "--scripts", "mod", "--out", "existing.rsblob"]),
            false,
            &root,
        )
        .unwrap_err();
        assert!(no_overwrite.0.contains("Rerun with --overwrite"));

        let overwrite = CompileOptions::parse(
            &args(&[
                "compile",
                "--scripts",
                "mod",
                "--out",
                "existing.rsblob",
                "--overwrite",
            ]),
            false,
            &root,
        )
        .unwrap();
        assert_eq!(overwrite.output, Some(existing.clone()));

        let collision = CompileOptions::parse(
            &args(&[
                "compile",
                "--scripts",
                "mod",
                "--out",
                "result.rsblob",
                "--reference",
                "RESULT.RSBLOB",
            ]),
            false,
            &root,
        )
        .unwrap_err();
        assert_eq!(collision.0, "Output cannot replace a reference input.");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn config_json_round_trips_and_uses_camel_case_key() {
        let root = temp_dir("settings");
        let settings = CompilerSettings::file_path(&root);
        let vanilla = root.join("Київ");
        fs::create_dir_all(&vanilla).unwrap();
        let saved = CompilerSettings::save_vanilla(&settings, &vanilla).unwrap();
        assert_eq!(saved, vanilla);
        let text = fs::read_to_string(&settings).unwrap();
        assert!(text.contains("\"vanilla\""));
        assert!(text.contains("\\u041A"));
        assert_eq!(
            CompilerSettings::load_vanilla(&settings).unwrap(),
            Some(vanilla)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn result_json_preserves_csharp_property_order_and_null_output_on_failure() {
        let result = CliResult {
            success: false,
            output: Some("ignored.rsblob".to_owned()),
            bytes: 0,
            seconds: 0.25,
            diagnostics: vec![Diagnostic {
                severity: "error".to_owned(),
                code: "CLI001".to_owned(),
                file: None,
                line: 0,
                message: "failed".to_owned(),
            }],
        };
        let json = result.to_json_line();
        assert!(json.starts_with(
            "{\"success\":false,\"output\":null,\"bytes\":0,\"seconds\":0.25,\"diagnostics\":["
        ));
        assert!(json.contains("\"file\":null"));
        assert!(json_string("Київ & <mod>").contains("\\u041A"));
        assert!(json_string("<").contains("\\u003C"));
    }

    #[test]
    fn output_commit_preserves_existing_file_without_overwrite_and_replaces_with_overwrite() {
        let root = temp_dir("atomic-output");
        let output = root.join("result.rsblob");
        fs::write(&output, b"old").unwrap();
        assert!(write_output(&output, b"new", false).is_err());
        assert_eq!(fs::read(&output).unwrap(), b"old");
        write_output(&output, b"new", true).unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"new");
        assert!(!fs::read_dir(&root).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn runner_emits_single_json_diagnostic_for_cli_errors() {
        let root = temp_dir("runner-json");
        let settings = root.join("settings.json");
        let result = run_with_context(
            &args(&["compile", "--scripts", "mod", "--json"]),
            &root,
            &settings,
            &CancellationToken::new(),
        );
        assert_eq!(result.exit_code, 2);
        assert_eq!(result.stdout.len(), 1);
        assert!(result.stdout[0].starts_with("{\"success\":false,\"output\":null"));
        assert!(result.stdout[0].contains("\"code\":\"CLI001\""));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn runner_compiles_to_requested_output_and_emits_success_json() {
        let root = temp_dir("runner-compile");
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
        let settings = root.join("settings.json");
        let result = run_with_context(
            &args(&[
                "compile",
                "--scripts",
                "mod",
                "--vanilla",
                "vanilla",
                "--out",
                "build",
                "--json",
            ]),
            &root,
            &settings,
            &CancellationToken::new(),
        );
        assert_eq!(
            result.exit_code, 0,
            "stdout: {:?}; stderr: {:?}",
            result.stdout, result.stderr
        );
        assert_eq!(result.stdout.len(), 1);
        assert!(result.stdout[0].starts_with("{\"success\":true"));
        assert!(root.join("build/precompiled.rsblob").is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn runner_check_failure_does_not_create_output() {
        let root = temp_dir("runner-check");
        let scripts = root.join("mod");
        let vanilla = root.join("vanilla");
        fs::create_dir_all(&scripts).unwrap();
        fs::create_dir_all(&vanilla).unwrap();
        fs::write(scripts.join("empty.ws"), "").unwrap();
        fs::write(vanilla.join("base.ws"), "class CObject {}").unwrap();
        let settings = root.join("settings.json");
        let result = run_with_context(
            &args(&[
                "check",
                "--scripts",
                "mod",
                "--vanilla",
                "vanilla",
                "--json",
            ]),
            &root,
            &settings,
            &CancellationToken::new(),
        );
        assert_eq!(result.exit_code, 1);
        assert_eq!(result.stdout.len(), 1);
        assert!(!root.join("precompiled.rsblob").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parses_help_version_and_config_commands() {
        let root = temp_dir("commands");
        assert_eq!(
            parse_command(&args(&["--help"]), &root).unwrap(),
            CliCommand::Help
        );
        assert_eq!(
            parse_command(&args(&["--version"]), &root).unwrap(),
            CliCommand::Version
        );
        assert_eq!(
            parse_command(&args(&["config"]), &root).unwrap(),
            CliCommand::Config { vanilla: None }
        );
        let _ = fs::remove_dir_all(root);
    }
}
