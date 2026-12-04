//! Stable labels and temporary source files for side-by-side blob comparison.
//!
//! Ported from `BlobMergeComparison.cs`. The external diff UI can consume these
//! paths without depending on egui or on the original WinForms application.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use wscompiler_core::ast::{AnnotationKind, Item, SourceFile};
use wscompiler_core::Symbols;

pub const MAXIMUM_COMPARISON_PATH_LENGTH: usize = 240;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default)]
pub struct BlobMergeComparisonContext {
    paths: HashMap<String, String>,
}

impl BlobMergeComparisonContext {
    /// Index original declarations first so a replacement/wrapper method is
    /// labeled with the vanilla file whose function it changes.
    pub fn new<'a>(sources: impl IntoIterator<Item = &'a SourceFile>) -> Self {
        let mut context = Self::default();
        for file in sources {
            for item in &file.items {
                if let Some(key) = merge_item_key(item) {
                    context
                        .paths
                        .entry(key)
                        .or_insert_with(|| file.path.clone());
                }
                if let Item::ClassItem(class) = item {
                    let owner = Symbols::class_key(class);
                    for method in &class.methods {
                        context
                            .paths
                            .entry(format!("function:{owner}.{}", method.name))
                            .or_insert_with(|| file.path.clone());
                    }
                }
            }
        }
        context
    }

    /// Resolve a conflict key to `path — symbol`, preserving the C# key rules.
    pub fn describe(&self, key: &str) -> String {
        if let Some(path) = key.strip_prefix("file:") {
            return path.replace('/', "\\");
        }

        let mut parts = key.split('/');
        let head = parts.next().unwrap_or_default();
        let (prefix, symbol) = match head.split_once(':') {
            Some((prefix, symbol)) => (prefix, symbol.to_owned()),
            None => ("", head.to_owned()),
        };
        let lookup = if matches!(prefix, "wrap" | "replace" | "add") {
            format!("function:{symbol}")
        } else {
            head.to_owned()
        };
        let mut symbol = symbol;
        if let Some(member) = parts.next() {
            if let Some((_, name)) = member.split_once(':') {
                symbol.push('.');
                symbol.push_str(name);
            }
        }

        match self.paths.get(&lookup) {
            Some(path) => format!("{} — {symbol}", path.replace('/', "\\")),
            None => symbol,
        }
    }

    pub fn label(&self, name: &str, key: &str) -> String {
        let description = self
            .describe(key)
            .chars()
            .map(|character| match character {
                '\"' => '\'',
                '\r' | '\n' => ' ',
                other => other,
            })
            .collect::<String>();
        format!("{name} — {description}")
    }

    pub fn path_for_key(&self, key: &str) -> Option<&str> {
        self.paths.get(key).map(String::as_str)
    }
}

fn merge_item_key(item: &Item) -> Option<String> {
    match item {
        Item::ClassItem(class) => Some(format!("type:{}", Symbols::class_key(class))),
        Item::EnumItem(enumeration) => Some(format!("enum:{}", enumeration.name)),
        Item::FieldItem(field) => {
            let owner = field
                .annotation
                .as_ref()
                .and_then(|annotation| annotation.class.as_deref())
                .unwrap_or("");
            let name = field.names.first()?;
            Some(format!(
                "{}{}.{}",
                if field.annotation.is_some() {
                    "addfield:"
                } else {
                    "field:"
                },
                owner,
                name
            ))
        }
        Item::FunctionItem(function) => {
            let annotation = function.annotation.as_ref();
            let prefix = match annotation.map(|value| value.kind) {
                Some(AnnotationKind::WrapMethod) => "wrap:",
                Some(AnnotationKind::ReplaceMethod) => "replace:",
                Some(AnnotationKind::AddMethod) => "add:",
                _ => "function:",
            };
            let owner = annotation
                .and_then(|value| value.class.as_deref())
                .filter(|value| !value.is_empty())
                .map(|value| format!("{value}."))
                .unwrap_or_default();
            Some(format!("{prefix}{owner}{}", function.name))
        }
    }
}

#[derive(Debug)]
pub struct BlobMergeComparisonFiles {
    directory: PathBuf,
}

impl BlobMergeComparisonFiles {
    pub const MAXIMUM_PATH_LENGTH: usize = MAXIMUM_COMPARISON_PATH_LENGTH;

    pub fn new(
        work: impl AsRef<Path>,
        number: u32,
        temporary_root: Option<&Path>,
    ) -> Result<Self, BlobMergeComparisonFilesError> {
        let mut directory = absolute_normalized(work.as_ref())
            .join("d")
            .join(format!("{number:06}"));

        if utf16_path_length(&directory.join("o.ws")) >= MAXIMUM_COMPARISON_PATH_LENGTH {
            let root = temporary_root.unwrap_or_else(|| Path::new(""));
            let root = if root.as_os_str().is_empty() {
                std::env::temp_dir()
            } else {
                absolute_normalized(root)
            };
            directory = unique_temporary_directory(&root)?;
        }

        if utf16_path_length(&directory.join("o.ws")) >= MAXIMUM_COMPARISON_PATH_LENGTH {
            return Err(BlobMergeComparisonFilesError::PathTooLong);
        }
        if directory.exists() {
            return Err(BlobMergeComparisonFilesError::AlreadyExists(directory));
        }
        if let Some(parent) = directory.parent() {
            fs::create_dir_all(parent).map_err(BlobMergeComparisonFilesError::Io)?;
        }
        fs::create_dir(&directory).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                BlobMergeComparisonFilesError::AlreadyExists(directory.clone())
            } else {
                BlobMergeComparisonFilesError::Io(error)
            }
        })?;
        Ok(Self { directory })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn first(&self) -> PathBuf {
        self.directory.join("a.ws")
    }

    pub fn second(&self) -> PathBuf {
        self.directory.join("b.ws")
    }

    pub fn original(&self) -> PathBuf {
        self.directory.join("v.ws")
    }

    pub fn output(&self) -> PathBuf {
        self.directory.join("o.ws")
    }
}

impl Drop for BlobMergeComparisonFiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[derive(Debug)]
pub enum BlobMergeComparisonFilesError {
    PathTooLong,
    AlreadyExists(PathBuf),
    Io(io::Error),
}

impl fmt::Display for BlobMergeComparisonFilesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PathTooLong => f.write_str(
                "The temporary folder path is too long for KDiff3. Choose a shorter Windows temporary folder.",
            ),
            Self::AlreadyExists(_path) => f.write_str("The temporary comparison directory already exists."),
            Self::Io(error) => write!(f, "Could not create temporary comparison files: {error}"),
        }
    }
}
impl Error for BlobMergeComparisonFilesError {}

fn absolute_normalized(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
    }
    result
}

fn utf16_path_length(path: &Path) -> usize {
    path.to_string_lossy().encode_utf16().count()
}

fn unique_temporary_directory(root: &Path) -> Result<PathBuf, BlobMergeComparisonFilesError> {
    for _ in 0..64 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        let suffix = format!(
            "{:012X}",
            ((time ^ u128::from(sequence)) & 0xFFFF_FFFF_FFFF) as u64
        );
        let candidate = root.join(format!("smr-diff-{suffix}"));
        fs::create_dir_all(root).map_err(BlobMergeComparisonFilesError::Io)?;
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(BlobMergeComparisonFilesError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Could not allocate a unique comparison directory.",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use wscompiler_core::ast::{
        Annotation, ClassDecl, EnumDecl, FieldDecl, FieldSpecifiers, FunctionDecl,
        FunctionSpecifiers, Item, TypeRef,
    };

    fn temp_dir() -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("smr-compare-test-{}-{id}", std::process::id()))
    }

    #[test]
    fn labels_ordinary_and_annotated_methods_with_original_file() {
        let source = SourceFile::new(
            "scripts/actor.ws",
            vec![
                Item::ClassItem(ClassDecl {
                    name: "Actor".into(),
                    methods: vec![FunctionDecl {
                        name: "Run".into(),
                        specifiers: FunctionSpecifiers::default(),
                        params: vec![],
                        return_type: None,
                        body: None,
                        annotation: None,
                        compiled_flags: None,
                        line: 0,
                        uses_wrapped_method: false,
                    }],
                    ..ClassDecl::default()
                }),
                Item::FunctionItem(FunctionDecl {
                    name: "Run".into(),
                    specifiers: FunctionSpecifiers::default(),
                    params: vec![],
                    return_type: None,
                    body: None,
                    annotation: Some(Annotation::new(
                        AnnotationKind::WrapMethod,
                        Some("Actor".into()),
                        0,
                    )),
                    compiled_flags: None,
                    line: 0,
                    uses_wrapped_method: false,
                }),
                Item::EnumItem(EnumDecl {
                    name: "Mode".into(),
                    members: vec![],
                    lines: vec![],
                }),
            ],
        );
        let context = BlobMergeComparisonContext::new([&source]);
        assert_eq!(
            context.describe("type:Actor/method:Run"),
            "scripts\\actor.ws — Actor.Run"
        );
        assert_eq!(
            context.describe("wrap:Actor.Run"),
            "scripts\\actor.ws — Actor.Run"
        );
        assert_eq!(context.describe("enum:Mode"), "scripts\\actor.ws — Mode");
    }

    #[test]
    fn file_keys_and_label_sanitization_match_the_original() {
        let context = BlobMergeComparisonContext::default();
        assert_eq!(context.describe("file:scripts/a.ws"), "scripts\\a.ws");
        assert_eq!(context.label("A\"B", "file:a\nb.ws"), "A\"B — a b.ws");
    }

    #[test]
    fn comparison_files_use_short_names_and_cleanup_on_drop() {
        let root = temp_dir();
        let files = BlobMergeComparisonFiles::new(&root, 12, None).unwrap();
        let directory = files.directory().to_path_buf();
        assert_eq!(files.first(), directory.join("a.ws"));
        assert_eq!(files.second(), directory.join("b.ws"));
        assert_eq!(files.original(), directory.join("v.ws"));
        assert_eq!(files.output(), directory.join("o.ws"));
        assert!(directory.is_dir());
        drop(files);
        assert!(!directory.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn comparison_files_fall_back_when_workspace_path_exceeds_utf16_limit() {
        let root = temp_dir();
        let work = root.join("w".repeat(180));
        let temporary = root.join("tmp");
        let files = BlobMergeComparisonFiles::new(&work, 1, Some(&temporary)).unwrap();
        assert!(files.directory().starts_with(&temporary));
        assert!(utf16_path_length(&files.output()) < MAXIMUM_COMPARISON_PATH_LENGTH);
        drop(files);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn merge_item_keys_match_source_item_kinds() {
        let field = FieldDecl {
            names: vec!["health".into()],
            type_ref: TypeRef::new("Int32"),
            specifiers: FieldSpecifiers::default(),
            annotation: None,
            initializer: None,
            line: 0,
            is_binding: false,
            binding: None,
        };
        assert_eq!(
            merge_item_key(&Item::FieldItem(field)).as_deref(),
            Some("field:.health")
        );
    }
}
