//! Compiler-reference discovery for blob merges.
//!
//! Mirrors `BlobMergeBuilder.CompilerReferences`: active compiled blobs are
//! passed as reference paths, while blobs hidden by an earlier merge and
//! retained loose merges are converted to declaration-only source inputs.

use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use wscompiler_core::ast::SourceFile;
use wscompiler_core::blob_references;
use wscompiler_core::parser::Parser;
use wscompiler_core::recovery::write_source;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerReferenceReadPath {
    /// Original path recorded in the merge snapshot.
    pub original: PathBuf,
    /// Saved copy used when the original file was disabled or moved.
    pub read: PathBuf,
}

/// Source information needed to reproduce the C# reference-input selection.
#[derive(Debug, Clone)]
pub struct CompilerReferenceSource {
    pub name: String,
    pub directory: PathBuf,
    /// Compiled blobs belonging to this source, in their original order.
    pub blobs: Vec<PathBuf>,
    /// True for an ordinary loose merge already adopted by the blob workflow.
    pub existing_loose_merge: bool,
    /// Parsed module declarations associated with this source.
    pub module_files: Vec<SourceFile>,
}

#[derive(Debug, Clone, Default)]
pub struct ResolvedCompilerReferences {
    pub paths: Vec<PathBuf>,
    pub sources: Vec<SourceFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerReferenceError(pub String);

impl fmt::Display for CompilerReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for CompilerReferenceError {}

/// Resolve reference paths and declaration-only inputs for the supplied
/// sources. `disabled_reads` contains only original paths disabled by a prior
/// blob merge; retained loose-merge redirects belong in `read_paths` but do
/// not, by themselves, trigger the declaration-only loose-source branch.
pub fn resolve_compiler_references(
    sources: &[CompilerReferenceSource],
    read_paths: &[CompilerReferenceReadPath],
    disabled_reads: &[PathBuf],
) -> Result<ResolvedCompilerReferences, CompilerReferenceError> {
    let mut result = ResolvedCompilerReferences::default();

    for source in sources {
        let scripts_directory = source.directory.join("content").join("scripts");

        if !source.blobs.is_empty() {
            for blob in &source.blobs {
                let read_path = find_read_path(blob, read_paths).unwrap_or(blob.as_path());
                if read_path == blob.as_path() {
                    result.paths.push(blob.clone());
                } else {
                    let bytes = fs::read(read_path).map_err(|error| {
                        CompilerReferenceError(format!(
                            "Could not read saved reference blob for {} ({}): {error}",
                            source.name,
                            blob.display()
                        ))
                    })?;
                    let declaration =
                        blob_references::read_bytes(&bytes, blob.to_string_lossy().into_owned())
                            .map_err(|error| {
                                CompilerReferenceError(format!(
                            "Could not read declarations from reference blob for {} ({}): {error}",
                            source.name,
                            blob.display()
                        ))
                            })?;
                    result.sources.push(declaration);
                }
            }
            continue;
        }

        let has_disabled_files = disabled_reads
            .iter()
            .any(|path| is_inside_path(path, &source.directory));
        if source.existing_loose_merge || has_disabled_files {
            for file in &source.module_files {
                let text = write_source(&file.items).map_err(|error| {
                    CompilerReferenceError(format!(
                        "Could not serialize declaration-only reference {}: {error}",
                        file.path
                    ))
                })?;
                let declarations = Parser::parse_source(&text, true).map_err(|error| {
                    CompilerReferenceError(format!(
                        "Could not parse declaration-only reference {} at line {}: {}",
                        file.path, error.line, error.message
                    ))
                })?;
                result
                    .sources
                    .push(SourceFile::new(file.path.clone(), declarations));
            }
        } else if scripts_directory.is_dir() {
            result.paths.push(scripts_directory);
        }
    }

    Ok(result)
}

fn find_read_path<'a>(
    original: &Path,
    mappings: &'a [CompilerReferenceReadPath],
) -> Option<&'a Path> {
    mappings
        .iter()
        .find(|mapping| same_path(&mapping.original, original))
        .map(|mapping| mapping.read.as_path())
}

fn same_path(left: &Path, right: &Path) -> bool {
    ordinal_ignore_case_eq(&normalize_path(left), &normalize_path(right))
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Match the original directory-prefix test, but require a path-component
/// boundary so `modA-old` is not considered to be inside `modA`.
fn is_inside_path(path: &Path, directory: &Path) -> bool {
    let path = normalize_path(path);
    let mut directory = normalize_path(directory);
    if !directory.ends_with('/') {
        directory.push('/');
    }
    ordinal_ignore_case_starts_with(&path, &directory)
}

/// Approximate .NET `StringComparer.OrdinalIgnoreCase` with one-to-one Unicode
/// uppercase mappings. Expanding mappings are not folded into multiple chars,
/// matching ordinal rather than linguistic comparison.
fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    let mut left = left.chars();
    let mut right = right.chars();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if ordinal_ignore_case_char_eq(a, b) => {}
            _ => return false,
        }
    }
}

fn ordinal_ignore_case_starts_with(value: &str, prefix: &str) -> bool {
    let mut value = value.chars();
    for expected in prefix.chars() {
        let Some(actual) = value.next() else {
            return false;
        };
        if !ordinal_ignore_case_char_eq(actual, expected) {
            return false;
        }
    }
    true
}

fn ordinal_ignore_case_char_eq(left: char, right: char) -> bool {
    if left == right {
        return true;
    }
    let mut left_upper = left.to_uppercase();
    let mut right_upper = right.to_uppercase();
    match (
        left_upper.next(),
        left_upper.next(),
        right_upper.next(),
        right_upper.next(),
    ) {
        (Some(a), None, Some(b), None) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use wscompiler_core::ast::{FunctionDecl, FunctionSpecifiers, Item, Stmt, StmtKind};

    fn temp_dir() -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("smr-reference-test-{}-{id}", std::process::id()))
    }

    fn source_file(path: &str) -> SourceFile {
        SourceFile::new(
            path,
            vec![Item::FunctionItem(FunctionDecl {
                name: "Run".into(),
                specifiers: FunctionSpecifiers::default(),
                params: Vec::new(),
                return_type: None,
                body: Some(vec![Stmt {
                    kind: StmtKind::ReturnStmt(None),
                    line: 1,
                }]),
                annotation: None,
                compiled_flags: None,
                line: 1,
                uses_wrapped_method: false,
            })],
        )
    }

    #[test]
    fn active_blob_sources_are_passed_as_reference_paths() {
        let root = temp_dir();
        let blob = root.join("modA/content/scripts/modA.wsblob");
        let source = CompilerReferenceSource {
            name: "modA".into(),
            directory: root.join("modA"),
            blobs: vec![blob.clone()],
            existing_loose_merge: false,
            module_files: Vec::new(),
        };
        let resolved = resolve_compiler_references(&[source], &[], &[]).unwrap();
        assert_eq!(resolved.paths, vec![blob]);
        assert!(resolved.sources.is_empty());
    }

    #[test]
    fn retained_loose_merge_is_reparsed_without_function_bodies() {
        let root = temp_dir();
        let source = CompilerReferenceSource {
            name: "modLoose".into(),
            directory: root.join("modLoose"),
            blobs: Vec::new(),
            existing_loose_merge: true,
            module_files: vec![source_file("scripts/actor.ws")],
        };
        let resolved = resolve_compiler_references(&[source], &[], &[]).unwrap();
        assert!(resolved.paths.is_empty());
        assert_eq!(resolved.sources.len(), 1);
        let Item::FunctionItem(function) = &resolved.sources[0].items[0] else {
            panic!("expected function declaration");
        };
        assert_eq!(function.body, Some(Vec::new()));
    }

    #[test]
    fn disabled_source_read_inside_mod_uses_declaration_inputs() {
        let root = temp_dir();
        let directory = root.join("modDisabled");
        let source = CompilerReferenceSource {
            name: "modDisabled".into(),
            directory: directory.clone(),
            blobs: Vec::new(),
            existing_loose_merge: false,
            module_files: vec![source_file("scripts/actor.ws")],
        };
        let disabled = directory.join("content/scripts/actor.ws");
        let resolved = resolve_compiler_references(&[source], &[], &[disabled]).unwrap();
        assert_eq!(resolved.sources.len(), 1);
        assert!(resolved.paths.is_empty());
    }

    #[test]
    fn ordinary_loose_source_uses_the_scripts_directory() {
        let root = temp_dir();
        let directory = root.join("modLoose");
        let scripts = directory.join("content/scripts");
        fs::create_dir_all(&scripts).unwrap();
        let source = CompilerReferenceSource {
            name: "modLoose".into(),
            directory,
            blobs: Vec::new(),
            existing_loose_merge: false,
            module_files: vec![source_file("scripts/actor.ws")],
        };
        let resolved = resolve_compiler_references(&[source], &[], &[]).unwrap();
        assert_eq!(resolved.paths, vec![scripts]);
        assert!(resolved.sources.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn disabled_path_requires_a_directory_boundary() {
        assert!(is_inside_path(
            Path::new("C:/Mods/modA/content/scripts/a.ws"),
            Path::new("c:/mods/modA")
        ));
        assert!(!is_inside_path(
            Path::new("C:/Mods/modA-old/content/scripts/a.ws"),
            Path::new("c:/mods/modA")
        ));
        assert!(same_path(
            Path::new("C:/МОДЫ/modA/file.ws"),
            Path::new("c:/моды/modA/file.ws")
        ));
    }
}
