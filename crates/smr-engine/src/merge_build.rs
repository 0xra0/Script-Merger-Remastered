//! Candidate merge building ported from `Merging/MergeBuilder.cs`.
//!
//! This module writes a verified candidate into a new directory. It never
//! applies the candidate to the game/mod installation; that remains the
//! responsibility of the separately ported transaction workflow.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wscompiler_core::ast::{Item, SourceFile};
use wscompiler_core::compile_problem::Diagnostic;
use wscompiler_core::compiler::{CancellationToken, CompilationResult, Compiler};
use wscompiler_core::default_values::DefaultValues;
use wscompiler_core::parser::Parser;
use wscompiler_core::recovery::write_expression;
use wscompiler_core::script_blob::{ScriptBlob, ScriptDefault, ScriptDefaultNode};
use wscompiler_core::symbols::Symbols;
use wscompiler_core::text_decoding;

use crate::merge_plan::{MergeChoice, MergePlan};

pub const MANIFEST_SCHEMA: u32 = 4;

fn default_manifest_schema() -> u32 {
    MANIFEST_SCHEMA
}

pub const DEFAULT_LOOSE_NAME: &str = "mod0000_MergedFiles";
pub const DEFAULT_COMPILED_NAME: &str = "modzzSMR_MergedCompiled";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeInputFile {
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub suppressed_path: Option<String>,
    #[serde(default)]
    pub read_path: Option<String>,
}

impl MergeInputFile {
    pub fn new(path: impl Into<String>, sha256: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            sha256: sha256.into(),
            suppressed_path: None,
            read_path: None,
        }
    }

    pub fn with_read_path(mut self, path: impl Into<String>) -> Self {
        self.read_path = Some(path.into());
        self
    }

    pub fn with_suppressed_path(mut self, path: impl Into<String>) -> Self {
        self.suppressed_path = Some(path.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MergeOutputFile {
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub mods: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct VanillaBaseline {
    pub root: String,
    pub fingerprint: String,
    pub count: u32,
    #[serde(default = "default_baseline_schema")]
    pub schema: u32,
}

fn default_baseline_schema() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BlobMergeManifest {
    pub id: String,
    pub mods_root: String,
    pub loose_mod: String,
    pub compiled_mod: String,
    pub compiled_priority: Option<i32>,
    pub inputs: Vec<MergeInputFile>,
    pub outputs: Vec<MergeOutputFile>,
    pub mods: Vec<String>,
    pub settings_sha256: Option<String>,
    #[serde(default = "default_manifest_schema")]
    pub schema: u32,
    #[serde(default)]
    pub shared_loose_folder: bool,
    pub vanilla_baseline: Option<VanillaBaseline>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct DiagnosticJson<'a> {
    severity: &'a str,
    code: &'a str,
    file: Option<&'a str>,
    line: i32,
    message: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeBuildResult {
    pub directory: PathBuf,
    pub manifest: BlobMergeManifest,
    pub diagnostics: Vec<Diagnostic>,
    pub used_cached_compilation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeBuildStage {
    VerifyInputs,
    WriteLooseScripts,
    ReuseCompiledScripts,
    CompileScripts,
    SaveManifest,
}

#[derive(Debug)]
pub enum MergeBuildError {
    InvalidOperation(String),
    InvalidData(String),
    Io(io::Error),
    Compilation(String),
    Cancelled,
}

impl std::fmt::Display for MergeBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOperation(message)
            | Self::InvalidData(message)
            | Self::Compilation(message) => f.write_str(message),
            Self::Io(error) => write!(f, "{error}"),
            Self::Cancelled => f.write_str("Operation cancelled."),
        }
    }
}

impl std::error::Error for MergeBuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for MergeBuildError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for MergeBuildError {
    fn from(value: serde_json::Error) -> Self {
        Self::InvalidData(value.to_string())
    }
}

/// Build a candidate directory from an already resolved merge plan.
///
/// `choices` is retained as an explicit precondition: the planner must have
/// resolved every conflict before the candidate is allowed to be written.
#[allow(clippy::too_many_arguments)]
pub fn build(
    plan: &MergePlan,
    choices: &HashMap<String, MergeChoice>,
    vanilla: impl AsRef<Path>,
    references: &[PathBuf],
    destination: impl AsRef<Path>,
    mods_root: impl AsRef<Path>,
    inputs: &[MergeInputFile],
    compiled_priority: Option<i32>,
    settings_sha256: Option<String>,
    cancellation: &CancellationToken,
    compiled_mod_name: Option<&str>,
    compiled_alphabetical: bool,
    loose_mod_name: Option<&str>,
    shared_loose_folder: bool,
    cached_compilation: Option<&MergeInputFile>,
    reference_sources: Option<&[SourceFile]>,
    mut progress: Option<&mut dyn FnMut(MergeBuildStage)>,
) -> Result<MergeBuildResult, MergeBuildError> {
    if plan
        .conflicts
        .iter()
        .any(|conflict| !choices.contains_key(&conflict.key))
    {
        return Err(MergeBuildError::InvalidOperation(
            "Resolve each overlapping definition before building.".into(),
        ));
    }

    if plan.needs_compilation() && compiled_priority.is_none() && !compiled_alphabetical {
        return Err(MergeBuildError::InvalidOperation(
            "The compiled output needs a valid position between its consumers and dependencies."
                .into(),
        ));
    }

    let compiled_name = compiled_mod_name.unwrap_or(DEFAULT_COMPILED_NAME);
    let loose_name = loose_mod_name.unwrap_or(DEFAULT_LOOSE_NAME);
    validate_output_names(compiled_name, loose_name)?;

    let destination = destination.as_ref();
    if destination.exists() {
        return Err(MergeBuildError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The candidate directory already exists.",
        )));
    }

    notify(&mut progress, MergeBuildStage::VerifyInputs);
    verify_inputs(inputs)?;
    fs::create_dir_all(destination)?;

    let mut diagnostics = Vec::new();

    if plan.files.iter().any(|file| !file.compile) {
        notify(&mut progress, MergeBuildStage::WriteLooseScripts);
    }

    for file in plan.files.iter().filter(|file| !file.compile) {
        check_cancelled(cancellation)?;
        let relative = format!(
            "{loose_name}/content/scripts/{}",
            file.path.replace('\\', "/")
        );
        let source = file
            .source()
            .map_err(MergeBuildError::InvalidData)?;
        write_new_file(destination, &relative, source.as_bytes())?;
    }

    if plan.needs_compilation() {
        if let Some(cached) = cached_compilation {
            notify(&mut progress, MergeBuildStage::ReuseCompiledScripts);
            verify_inputs(std::slice::from_ref(cached))?;
            let bytes = fs::read(&cached.path)?;
            if hash_bytes(&bytes) != cached.sha256 {
                return Err(MergeBuildError::Io(io::Error::other(
                    "The previous compiled merge changed.",
                )));
            }
            write_new_file(
                destination,
                &format!("{compiled_name}/content/precompiled.rsblob"),
                &bytes,
            )?;
        } else {
            notify(&mut progress, MergeBuildStage::CompileScripts);
            check_cancelled(cancellation)?;

            let loose_scripts = destination.join(loose_name).join("content").join("scripts");
            let mut compile_references = references.to_vec();
            if loose_scripts.is_dir() {
                compile_references.push(loose_scripts);
            }

            let sources = plan
                .files
                .iter()
                .filter(|file| file.compile)
                .map(|file| SourceFile::new(file.path.clone(), file.items.clone()))
                .collect::<Vec<_>>();

            let result = compile_sources(
                sources,
                vanilla.as_ref(),
                &compile_references,
                reference_sources.unwrap_or(&[]),
                cancellation,
            );

            diagnostics.extend(result.diagnostics.clone());
            if !result.success() {
                let payload = diagnostics
                    .iter()
                    .map(|diagnostic| DiagnosticJson {
                        severity: &diagnostic.severity,
                        code: &diagnostic.code,
                        file: diagnostic.file.as_deref(),
                        line: diagnostic.line,
                        message: &diagnostic.message,
                    })
                    .collect::<Vec<_>>();
                fs::write(
                    destination.join("compile-errors.json"),
                    serde_json::to_vec(&payload)?,
                )?;

                let message = diagnostics
                    .iter()
                    .map(|diagnostic| {
                        format!(
                            "{}: {}",
                            diagnostic.file.as_deref().unwrap_or(""),
                            diagnostic.message
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(if cfg!(windows) { "\r\n" } else { "\n" });
                return Err(MergeBuildError::Compilation(message));
            }

            let blob = result.blob.ok_or_else(|| {
                MergeBuildError::Compilation(
                    "Compilation succeeded without producing a compiled blob.".into(),
                )
            })?;
            write_new_file(
                destination,
                &format!("{compiled_name}/content/precompiled.rsblob"),
                &blob,
            )?;
        }
    }

    notify(&mut progress, MergeBuildStage::VerifyInputs);
    verify_inputs(inputs)?;
    verify_defaults(plan, destination, loose_name, compiled_name)?;

    let mut outputs = Vec::new();
    for path in files_without_links(destination)? {
        let relative = path
            .strip_prefix(destination)
            .map_err(|_| {
                MergeBuildError::InvalidData(
                    "Candidate output path escaped its destination.".into(),
                )
            })?
            .to_string_lossy()
            .into_owned();
        let normalized_relative = relative.replace('\\', "/");
        if !relative.starts_with("mod") {
            continue;
        }

        let owners = if relative.to_ascii_lowercase().ends_with(".rsblob") {
            plan.files
                .iter()
                .filter(|file| file.compile)
                .flat_map(|file| file.owners.iter().cloned())
                .collect::<Vec<_>>()
        } else {
            plan.files
                .iter()
                .filter(|file| {
                    !file.compile
                        && normalized_relative
                            == format!(
                                "{loose_name}/content/scripts/{}",
                                file.path.replace('\\', "/")
                            )
                })
                .flat_map(|file| file.owners.iter().cloned())
                .collect::<Vec<_>>()
        };
        let mods = distinct_ignore_ascii_case(owners);
        outputs.push(MergeOutputFile {
            path: relative,
            sha256: hash_file(&path)?,
            mods: Some(mods),
        });
    }

    if outputs.is_empty() {
        return Err(MergeBuildError::InvalidData(
            "No runnable merged output was produced.".into(),
        ));
    }

    let mods_root = absolute_lexical_path(mods_root.as_ref())?;
    let vanilla_baseline = describe_vanilla_baseline(vanilla.as_ref(), inputs, &mods_root)?;

    let manifest = BlobMergeManifest {
        id: new_manifest_id(),
        mods_root: mods_root.to_string_lossy().into_owned(),
        loose_mod: loose_name.to_owned(),
        compiled_mod: compiled_name.to_owned(),
        compiled_priority,
        inputs: inputs.to_vec(),
        outputs,
        mods: plan.included_mods.clone(),
        settings_sha256,
        schema: MANIFEST_SCHEMA,
        shared_loose_folder,
        vanilla_baseline,
    };

    notify(&mut progress, MergeBuildStage::SaveManifest);
    fs::write(
        destination.join("merge.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;

    Ok(MergeBuildResult {
        directory: destination.to_path_buf(),
        manifest,
        diagnostics,
        used_cached_compilation: plan.needs_compilation() && cached_compilation.is_some(),
    })
}

fn notify(
    progress: &mut Option<&mut dyn FnMut(MergeBuildStage)>,
    stage: MergeBuildStage,
) {
    if let Some(callback) = progress.as_mut() {
        (**callback)(stage);
    }
}

fn check_cancelled(cancellation: &CancellationToken) -> Result<(), MergeBuildError> {
    if cancellation.is_cancelled() {
        Err(MergeBuildError::Cancelled)
    } else {
        Ok(())
    }
}

fn compile_sources(
    sources: Vec<SourceFile>,
    vanilla: &Path,
    references: &[PathBuf],
    reference_sources: &[SourceFile],
    cancellation: &CancellationToken,
) -> CompilationResult {
    let environment = Compiler::prepare_references_with_cancel(
        vanilla,
        references,
        None,
        reference_sources,
        cancellation,
    );

    match environment {
        Ok(environment) => {
            Compiler::compile_sources_with_cancel(sources, &environment, cancellation)
        }
        Err(diagnostic) => CompilationResult {
            blob: None,
            diagnostics: vec![diagnostic],
        },
    }
}

pub fn hash_file(path: impl AsRef<Path>) -> Result<String, MergeBuildError> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(hex_digest(&digest))
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_digest(&digest)
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut result, "{byte:02X}");
    }
    result
}

/// Verify both content hashes and expected absence. A `read_path` represents a
/// source already moved aside by an earlier merge; its original path must stay absent.
pub fn verify_inputs(inputs: &[MergeInputFile]) -> Result<(), MergeBuildError> {
    for input in inputs {
        let original = Path::new(&input.path);
        if input.read_path.is_some() && original.exists() {
            return Err(source_changed(&input.path));
        }

        let actual = input.read_path.as_deref().unwrap_or(&input.path);
        let exists = Path::new(actual).exists();

        if input.sha256.is_empty() {
            if exists {
                return Err(source_changed(&input.path));
            }
        } else if !exists || hash_file(actual)? != input.sha256 {
            return Err(source_changed(&input.path));
        }
    }
    Ok(())
}

fn source_changed(path: &str) -> MergeBuildError {
    MergeBuildError::Io(io::Error::other(format!(
        "Source changed; rescan before merging: {path}"
    )))
}

/// Resolve a managed relative path without permitting escape from `root` or
/// traversal through existing symbolic links.
pub fn safe_path(root: impl AsRef<Path>, relative: impl AsRef<Path>) -> Result<PathBuf, MergeBuildError> {
    let root = absolute_lexical_path(root.as_ref())?;
    let relative = relative.as_ref();
    let relative_text = relative.as_os_str().to_string_lossy();
    let windows_drive_rooted = relative_text.as_bytes().get(1) == Some(&b':');
    if relative.is_absolute()
        || relative_text.starts_with('/') || relative_text.starts_with('\\')
        || windows_drive_rooted
    {
        return Err(MergeBuildError::InvalidData(
            "Expected a relative managed path.".into(),
        ));
    }

    let mut path = root.clone();
    for component in relative.components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !path.pop() || !path.starts_with(&root) {
                    return Err(MergeBuildError::InvalidData(
                        "Managed path escapes its root.".into(),
                    ));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(MergeBuildError::InvalidData(
                    "Expected a relative managed path.".into(),
                ));
            }
        }
    }

    if path == root || !path.starts_with(&root) {
        return Err(MergeBuildError::InvalidData(
            "Managed path escapes its root.".into(),
        ));
    }

    let mut current = path.as_path();
    loop {
        match fs::symlink_metadata(current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(MergeBuildError::InvalidData(
                    "Managed paths cannot traverse directory links.".into(),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(MergeBuildError::Io(error)),
        }
        if current == root.as_path() {
            break;
        }
        current = current.parent().ok_or_else(|| {
            MergeBuildError::InvalidData("Managed path escapes its root.".into())
        })?;
    }

    Ok(path)
}

fn write_new_file(
    root: &Path,
    relative: &str,
    bytes: &[u8],
) -> Result<(), MergeBuildError> {
    let path = safe_path(root, relative)?;
    let parent = path.parent().ok_or_else(|| {
        MergeBuildError::InvalidData("Managed output has no parent directory.".into())
    })?;
    fs::create_dir_all(parent)?;
    // Recheck after creating parents so a link inserted in the path is rejected.
    let path = safe_path(root, relative)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    Ok(())
}

fn files_without_links(root: &Path) -> Result<Vec<PathBuf>, MergeBuildError> {
    fn visit(directory: &Path, result: &mut Vec<PathBuf>) -> Result<(), MergeBuildError> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                visit(&path, result)?;
            } else if file_type.is_file() {
                result.push(path);
            }
        }
        Ok(())
    }

    let mut result = Vec::new();
    visit(root, &mut result)?;
    Ok(result)
}

fn validate_output_names(compiled: &str, loose: &str) -> Result<(), MergeBuildError> {
    let compiled_valid = compiled
        .strip_prefix("mod")
        .is_some_and(|tail| {
            (1..=123).contains(&tail.len())
                && tail
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        });
    let loose_length = loose.encode_utf16().count();
    let loose_valid = loose_length >= 4
        && loose_length <= 127
        && loose.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("mod"))
        && !loose.chars().any(|character| {
            character.is_control()
                || matches!(character, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '[' | ']')
        })
        && loose.trim_end_matches(&[' ', '.'][..]) == loose;
    if !compiled_valid
        || !loose_valid
        || compiled.eq_ignore_ascii_case(loose)
    {
        return Err(MergeBuildError::InvalidData(
            "Invalid compiled output folder name.".into(),
        ));
    }
    Ok(())
}

fn verify_defaults(
    plan: &MergePlan,
    directory: &Path,
    loose_name: &str,
    compiled_name: &str,
) -> Result<(), MergeBuildError> {
    let mut compiled_values: Option<HashMap<String, Vec<(String, String)>>> = None;

    for file in &plan.files {
        let expected_classes = file
            .items
            .iter()
            .filter_map(|item| match item {
                Item::ClassItem(class) => Some(class),
                _ => None,
            })
            .collect::<Vec<_>>();
        if expected_classes.is_empty() {
            continue;
        }

        let relative = if file.compile {
            format!("{compiled_name}/content/precompiled.rsblob")
        } else {
            format!(
                "{loose_name}/content/scripts/{}",
                file.path.replace('\\', "/")
            )
        };

        let actual = if file.compile {
            if compiled_values.is_none() {
                compiled_values = Some(read_compiled_default_values(
                    safe_path(directory, &relative)?,
                )?);
            }
            compiled_values.as_ref().expect("initialized above")
        } else {
            let source_path = safe_path(directory, &relative)?;
            let bytes = fs::read(source_path)?;
            let source = text_decoding::decode(&bytes);
            let items = Parser::parse_source(&source, false).map_err(|error| {
                MergeBuildError::InvalidData(format!(
                    "Unable to parse written merged source at line {}: {}",
                    error.line, error.message
                ))
            })?;
            // Keep this map alive for the comparison below.
            let source_values = source_default_values(&items)?;
            verify_class_defaults(expected_classes, &source_values, &relative, false)?;
            continue;
        };

        verify_class_defaults(expected_classes, actual, &relative, true)?;
    }

    Ok(())
}

fn verify_class_defaults(
    expected_classes: Vec<&wscompiler_core::ast::ClassDecl>,
    actual: &HashMap<String, Vec<(String, String)>>,
    path: &str,
    compiled: bool,
) -> Result<(), MergeBuildError> {
    for class in expected_classes {
        let owner = Symbols::class_key(class);
        let intended = if compiled {
            compiled_default_values(class)?
        } else {
            source_default_values_for_class(class)?
        };
        let written = actual.get(&owner);

        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for (field, _) in &intended {
            if seen.insert(field.clone()) {
                fields.push(field.clone());
            }
        }
        if let Some(written) = written {
            for (field, _) in written {
                if seen.insert(field.clone()) {
                    fields.push(field.clone());
                }
            }
        }

        for field in fields {
            let value = intended
                .iter()
                .find(|(candidate, _)| candidate == &field)
                .map(|(_, value)| value);
            let result = written
                .and_then(|values| {
                    values
                        .iter()
                        .find(|(candidate, _)| candidate == &field)
                })
                .map(|(_, value)| value);
            if value.is_none() || result.is_none() || value != result {
                return Err(MergeBuildError::InvalidData(format!(
                    "The merged output changed or omitted the starting value of {owner}.{field}: {path}"
                )));
            }
        }
    }
    Ok(())
}

fn source_default_values(
    items: &[Item],
) -> Result<HashMap<String, Vec<(String, String)>>, MergeBuildError> {
    let mut result = HashMap::new();
    for item in items {
        if let Item::ClassItem(class) = item {
            let key = Symbols::class_key(class);
            if result
                .insert(key.clone(), source_default_values_for_class(class)?)
                .is_some()
            {
                return Err(MergeBuildError::InvalidData(format!(
                    "Duplicate class declaration while validating defaults: {key}"
                )));
            }
        }
    }
    Ok(result)
}

fn source_default_values_for_class(
    class: &wscompiler_core::ast::ClassDecl,
) -> Result<Vec<(String, String)>, MergeBuildError> {
    let mut result = Vec::<(String, String)>::new();
    for default in &class.defaults {
        let value = write_expression(&default.value)
            .map_err(|error| MergeBuildError::InvalidData(error.to_string()))?;
        if let Some((_, existing)) = result
            .iter_mut()
            .find(|(field, _)| field.as_str() == default.field.as_str())
        {
            *existing = value;
        } else {
            result.push((default.field.clone(), value));
        }
    }
    Ok(result)
}

fn compiled_default_values(
    class: &wscompiler_core::ast::ClassDecl,
) -> Result<Vec<(String, String)>, MergeBuildError> {
    let mut result = binary_default_values(&class.binary_defaults)?;
    for default in &class.defaults {
        let node = DefaultValues::to_node(&default.value, None)
            .map_err(|error| MergeBuildError::InvalidData(error.to_string()))?;
        upsert_default(&mut result, default.field.clone(), default_node_json(&node)?);
    }
    Ok(result)
}

fn read_compiled_default_values(
    path: PathBuf,
) -> Result<HashMap<String, Vec<(String, String)>>, MergeBuildError> {
    let blob = ScriptBlob::open(path).map_err(|error| {
        MergeBuildError::InvalidData(format!("Unable to read compiled merge defaults: {error}"))
    })?;
    let mut result = HashMap::new();

    for class in blob.classes {
        let key = if class.is_state {
            Symbols::state_class_key(&class.state_of, &class.name)
        } else {
            class.name.clone()
        };
        if result
            .insert(key.clone(), binary_default_values(&class.defaults)?)
            .is_some()
        {
            return Err(MergeBuildError::InvalidData(format!(
                "Duplicate compiled class while validating defaults: {key}"
            )));
        }
    }

    for structure in blob.structs {
        if result
            .insert(
                structure.name.clone(),
                binary_default_values(&structure.defaults)?,
            )
            .is_some()
        {
            return Err(MergeBuildError::InvalidData(format!(
                "Duplicate compiled struct while validating defaults: {}",
                structure.name
            )));
        }
    }

    Ok(result)
}

fn binary_default_values(
    values: &[ScriptDefault],
) -> Result<Vec<(String, String)>, MergeBuildError> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        if !seen.insert(value.property.clone()) {
            return Err(MergeBuildError::InvalidData(format!(
                "Duplicate compiled default property: {}",
                value.property
            )));
        }
        result.push((
            value.property.clone(),
            default_node_json_value(&value.value, &value.children)?,
        ));
    }
    Ok(result)
}

fn upsert_default(values: &mut Vec<(String, String)>, key: String, value: String) {
    if let Some((_, existing)) = values
        .iter_mut()
        .find(|(candidate, _)| candidate.as_str() == key.as_str())
    {
        *existing = value;
    } else {
        values.push((key, value));
    }
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct DefaultNodeJson<'a> {
    key: &'a str,
    value: &'a str,
    children: Vec<DefaultNodeJson<'a>>,
}

fn default_node_json(node: &ScriptDefaultNode) -> Result<String, MergeBuildError> {
    serde_json::to_string(&default_node_json_value_ref(node)).map_err(Into::into)
}

fn default_node_json_value(
    value: &str,
    children: &[ScriptDefaultNode],
) -> Result<String, MergeBuildError> {
    let root = DefaultNodeJson {
        key: "",
        value,
        children: children.iter().map(default_node_json_value_ref).collect(),
    };
    serde_json::to_string(&root).map_err(Into::into)
}

fn default_node_json_value_ref(node: &ScriptDefaultNode) -> DefaultNodeJson<'_> {
    DefaultNodeJson {
        key: &node.key,
        value: &node.value,
        children: node.children.iter().map(default_node_json_value_ref).collect(),
    }
}

/// Describe the vanilla input set using the same canonical path/hash fingerprint
/// as `VanillaBaselineStore.Describe` in the C# reference.
pub fn describe_vanilla_baseline(
    vanilla: impl AsRef<Path>,
    inputs: &[MergeInputFile],
    mods_root: impl AsRef<Path>,
) -> Result<Option<VanillaBaseline>, MergeBuildError> {
    let vanilla = vanilla.as_ref();
    if !vanilla.is_absolute() {
        return Ok(None);
    }

    let root = absolute_lexical_path(vanilla)?;
    let mods = absolute_lexical_path(mods_root.as_ref())?;
    if crate::vanilla_baseline::path_within_ignore_case(&root, &mods)
        || crate::vanilla_baseline::path_within_ignore_case(&mods, &root)
    {
        return Err(MergeBuildError::InvalidData(
            "Vanilla and mod script folders overlap.".into(),
        ));
    }

    let mut entries = Vec::new();
    for input in inputs {
        let path = absolute_lexical_path(Path::new(&input.path))?;
        if !crate::vanilla_baseline::path_within_ignore_case(&path, &root)
            || !input.path.to_ascii_lowercase().ends_with(".ws")
            || input.suppressed_path.is_some()
            || input.read_path.is_some()
        {
            continue;
        }
        let relative = crate::vanilla_baseline::relative_path_ignore_case(&path, &root)
            .ok_or_else(|| {
                MergeBuildError::InvalidData("Unable to relativize vanilla input path.".into())
            })?;
        entries.push(crate::vanilla_baseline::VanillaBaselineEntry {
            path: relative.replace('\\', "/").to_uppercase(),
            sha256: input.sha256.clone(),
        });
    }
    entries.sort_by(|left, right| {
        left.path.encode_utf16().cmp(right.path.encode_utf16())
    });

    if entries.is_empty() {
        return Ok(None);
    }

    let fingerprint = crate::vanilla_baseline::fingerprint_entries(&entries);
    Ok(Some(VanillaBaseline {
        root: root.to_string_lossy().into_owned(),
        fingerprint,
        count: u32::try_from(entries.len()).map_err(|_| {
            MergeBuildError::InvalidData("Too many vanilla baseline entries.".into())
        })?,
        schema: 1,
    }))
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

fn distinct_ignore_ascii_case(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.to_ascii_lowercase()))
        .collect()
}

fn new_manifest_id() -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let seed = format!(
        "{timestamp:032X}-{}-{sequence:016X}-{:?}",
        std::process::id(),
        std::thread::current().id()
    );
    hash_bytes(seed.as_bytes())[..32].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_plan::PlannedFile;
    use serde_json::Value;
    use wscompiler_core::recovery::write_source;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use wscompiler_core::ast::{EnumDecl, Item};

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "smr-merge-build-{label}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn hashes_match_sha256_uppercase_contract() {
        assert_eq!(
            hash_bytes(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn verifies_hashes_expected_absence_and_moved_sources() {
        let root = temp_dir("verify");
        let source = root.join("source.ws");
        fs::write(&source, b"source").unwrap();
        let hash = hash_file(&source).unwrap();
        verify_inputs(&[MergeInputFile::new(
            source.to_string_lossy(),
            hash.clone(),
        )])
        .unwrap();

        let changed = MergeInputFile::new(source.to_string_lossy(), "BAD");
        assert!(verify_inputs(&[changed]).is_err());

        let absent = root.join("absent.ws");
        verify_inputs(&[MergeInputFile::new(
            absent.to_string_lossy(),
            "",
        )])
        .unwrap();
        fs::write(&absent, b"unexpected").unwrap();
        assert!(verify_inputs(&[MergeInputFile::new(
            absent.to_string_lossy(),
            "",
        )])
        .is_err());

        let moved = root.join("moved.ws");
        fs::rename(&source, &moved).unwrap();
        verify_inputs(&[MergeInputFile::new(
            source.to_string_lossy(),
            hash,
        )
        .with_read_path(moved.to_string_lossy())])
        .unwrap();

        fs::write(&source, b"reappeared").unwrap();
        assert!(verify_inputs(&[MergeInputFile::new(
            source.to_string_lossy(),
            hash_file(&moved).unwrap(),
        )
        .with_read_path(moved.to_string_lossy())])
        .is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn safe_path_rejects_absolute_and_parent_escape() {
        let root = temp_dir("safe-path");
        assert!(safe_path(&root, "../outside").is_err());
        assert!(safe_path(&root, "/outside").is_err());
        assert!(safe_path(&root, "content/scripts/test.ws").is_ok());
        assert!(safe_path(&root, "nested/../inside.ws").is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn safe_path_rejects_existing_symlink_components() {
        use std::os::unix::fs::symlink;
        let root = temp_dir("symlink");
        let outside = temp_dir("symlink-outside");
        symlink(&outside, root.join("linked")).unwrap();
        assert!(safe_path(&root, "linked/file.ws").is_err());
        let root_alias = root.with_extension("alias");
        symlink(&root, &root_alias).unwrap();
        assert!(safe_path(&root_alias, "file.ws").is_err());
        fs::remove_file(root_alias).unwrap();
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn rejects_invalid_output_names_and_compilation_without_priority() {
        assert!(validate_output_names("modGood_1", "modLoose").is_ok());
        assert!(validate_output_names("mod", "modLoose").is_err());
        assert!(validate_output_names("modGood", "modLoose/evil").is_err());
        assert!(validate_output_names("modSame", "MODSAME").is_err());

        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "compiled.ws".into(),
                items: Vec::new(),
                compile: true,
                owners: vec!["A".into()],
            }],
            ..MergePlan::default()
        };
        let root = temp_dir("priority");
        let result = build(
            &plan,
            &HashMap::new(),
            root.join("vanilla"),
            &[],
            root.join("candidate"),
            root.join("mods"),
            &[],
            None,
            None,
            &CancellationToken::new(),
            None,
            false,
            None,
            false,
            None,
            None,
            None,
        );
        assert!(matches!(
            result,
            Err(MergeBuildError::InvalidOperation(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builds_loose_candidate_and_writes_pascal_case_manifest() {
        let root = temp_dir("candidate");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        let destination = root.join("candidate");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();

        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "scripts/example.ws".into(),
                items: vec![Item::EnumItem(EnumDecl {
                    name: "Example".into(),
                    members: vec![("One".into(), None)],
                    lines: vec![1],
                })],
                compile: false,
                owners: vec!["ExampleMod".into(), "examplemod".into()],
            }],
            included_mods: vec!["ExampleMod".into()],
            ..MergePlan::default()
        };

        let result = build(
            &plan,
            &HashMap::new(),
            &vanilla,
            &[],
            &destination,
            &mods,
            &[],
            None,
            None,
            &CancellationToken::new(),
            None,
            false,
            None,
            false,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(result.manifest.schema, MANIFEST_SCHEMA);
        assert_eq!(result.manifest.outputs.len(), 1);
        assert_eq!(
            result.manifest.outputs[0].mods.as_deref(),
            Some(&["ExampleMod".to_owned()][..])
        );
        let output = destination.join(DEFAULT_LOOSE_NAME).join("content/scripts/scripts/example.ws");
        assert!(output.is_file());
        assert_eq!(
            hash_file(&output).unwrap(),
            result.manifest.outputs[0].sha256
        );

        let manifest: Value =
            serde_json::from_slice(&fs::read(destination.join("merge.json")).unwrap()).unwrap();
        assert!(manifest.get("Id").is_some());
        assert!(manifest.get("ModsRoot").is_some());
        assert!(manifest.get("Outputs").is_some());
        assert_eq!(manifest["Schema"].as_u64(), Some(MANIFEST_SCHEMA as u64));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loose_default_validation_rejects_changed_or_omitted_values() {
        use wscompiler_core::ast::{ClassDecl, DefaultAssignment, Expr, ExprKind};

        let root = temp_dir("default-validation");
        let relative = format!("{DEFAULT_LOOSE_NAME}/content/scripts/example.ws");
        let output = safe_path(&root, &relative).unwrap();
        fs::create_dir_all(output.parent().unwrap()).unwrap();

        let class = ClassDecl {
            name: "Example".into(),
            defaults: vec![DefaultAssignment {
                field: "Health".into(),
                value: Expr {
                    kind: ExprKind::IntLit(5),
                    line: 1,
                },
            }],
            ..ClassDecl::default()
        };
        let plan = MergePlan {
            files: vec![PlannedFile {
                path: "example.ws".into(),
                items: vec![Item::ClassItem(class.clone())],
                compile: false,
                owners: vec!["ExampleMod".into()],
            }],
            ..MergePlan::default()
        };

        let source = write_source(&[Item::ClassItem(class)]).unwrap();
        fs::write(&output, source).unwrap();
        verify_defaults(&plan, &root, DEFAULT_LOOSE_NAME, DEFAULT_COMPILED_NAME).unwrap();

        fs::write(
            &output,
            "class Example\n{\n    default Health = 6;\n}\n",
        )
        .unwrap();
        assert!(verify_defaults(&plan, &root, DEFAULT_LOOSE_NAME, DEFAULT_COMPILED_NAME).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn vanilla_baseline_fingerprint_is_stable_and_excludes_moved_inputs() {
        let root = temp_dir("baseline");
        let vanilla = root.join("vanilla");
        let mods = root.join("mods");
        fs::create_dir_all(&vanilla).unwrap();
        fs::create_dir_all(&mods).unwrap();
        let input_path = vanilla.join("scripts").join("base.ws");
        fs::create_dir_all(input_path.parent().unwrap()).unwrap();
        fs::write(&input_path, b"base").unwrap();
        let input = MergeInputFile::new(
            input_path.to_string_lossy(),
            hash_file(&input_path).unwrap(),
        );
        let first = describe_vanilla_baseline(&vanilla, &[input.clone()], &mods)
            .unwrap()
            .unwrap();
        let second = describe_vanilla_baseline(&vanilla, &[input.clone()], &mods)
            .unwrap()
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(first.count, 1);

        let moved = input.clone().with_read_path(root.join("moved.ws").to_string_lossy());
        assert!(describe_vanilla_baseline(&vanilla, &[moved], &mods)
            .unwrap()
            .is_none());
        assert!(describe_vanilla_baseline(&vanilla, &[input], &vanilla)
            .is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
