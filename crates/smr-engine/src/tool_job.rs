//! Isolated working directories for external tool jobs.
//!
//! This module ports `Tools/ToolJobContext.cs`. Paths are normalized
//! lexically, and output paths must remain equal to or below the job root.
//! The job coordinator, not this context, owns cleanup and lifetime.

use crate::process_contracts::{ProcessEnvironment, ProcessProgressCallback};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub enum ToolJobContextError {
    Io(io::Error),
    InvalidArgument(String),
    PathOutsideJob { job_directory: PathBuf },
    JobDirectoryCannotBeOutputFile,
    JobDirectoryCannotBeCleared,
    JavaIsolationPathContainsQuote,
}

impl fmt::Display for ToolJobContextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::InvalidArgument(message) => formatter.write_str(message),
            Self::PathOutsideJob { job_directory } => write!(
                formatter,
                "Tool output must stay inside the job directory: {}",
                job_directory.display()
            ),
            Self::JobDirectoryCannotBeOutputFile => {
                formatter.write_str("The job directory cannot be used as an output file.")
            }
            Self::JobDirectoryCannotBeCleared => {
                formatter.write_str("The entire job directory cannot be cleared as a tool output.")
            }
            Self::JavaIsolationPathContainsQuote => {
                formatter.write_str("Java isolation paths cannot contain quote characters.")
            }
        }
    }
}

impl std::error::Error for ToolJobContextError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ToolJobContextError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone)]
pub struct ToolJobContext {
    job_directory: PathBuf,
    job_prefix: String,
    temp_directory: PathBuf,
    home_directory: PathBuf,
    roaming_app_data_directory: PathBuf,
    local_app_data_directory: PathBuf,
    java_preferences_directory: PathBuf,
    progress: Option<ProcessProgressCallback>,
}

impl fmt::Debug for ToolJobContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolJobContext")
            .field("job_directory", &self.job_directory)
            .field("temp_directory", &self.temp_directory)
            .field("home_directory", &self.home_directory)
            .field(
                "roaming_app_data_directory",
                &self.roaming_app_data_directory,
            )
            .field("local_app_data_directory", &self.local_app_data_directory)
            .field(
                "java_preferences_directory",
                &self.java_preferences_directory,
            )
            .field("has_progress_callback", &self.progress.is_some())
            .finish()
    }
}

impl ToolJobContext {
    /// Create the job root and all isolated tool subdirectories.
    pub fn create(
        job_directory: impl AsRef<Path>,
        progress: Option<ProcessProgressCallback>,
    ) -> Result<Self, ToolJobContextError> {
        let requested = job_directory.as_ref();
        if requested.as_os_str().is_empty() || requested.to_string_lossy().trim().is_empty() {
            return Err(ToolJobContextError::InvalidArgument(
                "A job directory is required.".to_owned(),
            ));
        }

        let full_job_directory = absolute_lexical_path(requested)?;
        let job_directory = normalize_directory(full_job_directory);
        let job_prefix = path_with_trailing_separator(&job_directory);
        let context = Self {
            temp_directory: job_directory.join("temp"),
            home_directory: job_directory.join("home"),
            roaming_app_data_directory: job_directory.join("home").join("AppData").join("Roaming"),
            local_app_data_directory: job_directory.join("home").join("AppData").join("Local"),
            java_preferences_directory: job_directory.join("home").join("java-prefs"),
            job_directory,
            job_prefix,
            progress,
        };

        fs::create_dir_all(&context.job_directory)?;
        fs::create_dir_all(&context.temp_directory)?;
        fs::create_dir_all(&context.home_directory)?;
        fs::create_dir_all(&context.roaming_app_data_directory)?;
        fs::create_dir_all(&context.local_app_data_directory)?;
        fs::create_dir_all(&context.java_preferences_directory)?;

        Ok(context)
    }

    pub fn job_directory(&self) -> &Path {
        &self.job_directory
    }

    pub fn temp_directory(&self) -> &Path {
        &self.temp_directory
    }

    pub fn home_directory(&self) -> &Path {
        &self.home_directory
    }

    pub fn roaming_app_data_directory(&self) -> &Path {
        &self.roaming_app_data_directory
    }

    pub fn local_app_data_directory(&self) -> &Path {
        &self.local_app_data_directory
    }

    pub fn java_preferences_directory(&self) -> &Path {
        &self.java_preferences_directory
    }

    pub fn progress(&self) -> Option<&ProcessProgressCallback> {
        self.progress.as_ref()
    }

    /// Return environment updates for an isolated child process. Java option
    /// overrides are applied only when `isolate_java` is true.
    pub fn build_environment(
        &self,
        isolate_java: bool,
    ) -> Result<ProcessEnvironment, ToolJobContextError> {
        let mut environment = ProcessEnvironment::default();
        environment.set(
            "TEMP",
            Some(self.temp_directory.to_string_lossy().into_owned()),
        );
        environment.set(
            "TMP",
            Some(self.temp_directory.to_string_lossy().into_owned()),
        );
        environment.set(
            "HOME",
            Some(self.home_directory.to_string_lossy().into_owned()),
        );
        environment.set(
            "USERPROFILE",
            Some(self.home_directory.to_string_lossy().into_owned()),
        );
        environment.set(
            "APPDATA",
            Some(
                self.roaming_app_data_directory
                    .to_string_lossy()
                    .into_owned(),
            ),
        );
        environment.set(
            "LOCALAPPDATA",
            Some(self.local_app_data_directory.to_string_lossy().into_owned()),
        );

        if isolate_java {
            let home_option = quote_java_property("user.home", &self.home_directory)?;
            let preferences_option =
                quote_java_property("java.util.prefs.userRoot", &self.java_preferences_directory)?;
            environment.set(
                "JAVA_TOOL_OPTIONS",
                Some(format!("{home_option} {preferences_option}")),
            );
            environment.set("_JAVA_OPTIONS", None);
            environment.set("JDK_JAVA_OPTIONS", None);
        }

        Ok(environment)
    }

    /// Create a directory beneath the job root from a relative path.
    pub fn create_directory(
        &self,
        relative_name: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolJobContextError> {
        let relative_name = relative_name.as_ref();
        if relative_name.as_os_str().is_empty()
            || relative_name.to_string_lossy().trim().is_empty()
            || relative_name.is_absolute()
            || relative_name
                .components()
                .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
        {
            return Err(ToolJobContextError::InvalidArgument(
                "A relative job path is required.".to_owned(),
            ));
        }

        let full_path = self.ensure_path_inside_job(self.job_directory.join(relative_name))?;
        fs::create_dir_all(&full_path)?;
        Ok(full_path)
    }

    /// Normalize a path and ensure it is equal to or below the job root.
    pub fn ensure_path_inside_job(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolJobContextError> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
            return Err(ToolJobContextError::InvalidArgument(
                "A path is required.".to_owned(),
            ));
        }

        let full_path = absolute_lexical_path(path)?;
        let full_text = ordinal_ignore_case_key(&full_path.to_string_lossy());
        let root_text = ordinal_ignore_case_key(&self.job_directory.to_string_lossy());
        let prefix_text = ordinal_ignore_case_key(&self.job_prefix);
        if full_text != root_text && !full_text.starts_with(&prefix_text) {
            return Err(ToolJobContextError::PathOutsideJob {
                job_directory: self.job_directory.clone(),
            });
        }

        Ok(full_path)
    }

    /// Create the parent directory and remove an existing output file.
    pub fn prepare_output_file(
        &self,
        output_path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolJobContextError> {
        let full_path = self.ensure_path_inside_job(output_path)?;
        if path_eq_ignore_case(&full_path, &self.job_directory) {
            return Err(ToolJobContextError::JobDirectoryCannotBeOutputFile);
        }

        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if full_path.is_file() {
            fs::remove_file(&full_path)?;
        }

        Ok(full_path)
    }

    /// Replace a job-owned output directory with an empty directory.
    pub fn prepare_empty_directory(
        &self,
        output_directory: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolJobContextError> {
        let full_path = self.ensure_path_inside_job(output_directory)?;
        if path_eq_ignore_case(&full_path, &self.job_directory) {
            return Err(ToolJobContextError::JobDirectoryCannotBeCleared);
        }

        if full_path.is_dir() {
            fs::remove_dir_all(&full_path)?;
        }
        fs::create_dir_all(&full_path)?;
        Ok(full_path)
    }
}

fn quote_java_property(name: &str, value: &Path) -> Result<String, ToolJobContextError> {
    let value = value.to_string_lossy();
    if value.contains('"') {
        return Err(ToolJobContextError::JavaIsolationPathContainsQuote);
    }
    Ok(format!("-D{name}=\"{value}\""))
}

fn normalize_directory(path: PathBuf) -> PathBuf {
    let root = path_root(&path);
    if path_eq_ignore_case(&path, &root) {
        root
    } else {
        path
    }
}

fn path_root(path: &Path) -> PathBuf {
    let mut root = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => root.push(prefix.as_os_str()),
            Component::RootDir => {
                root.push(component.as_os_str());
                break;
            }
            _ => break,
        }
    }
    root
}

fn path_with_trailing_separator(path: &Path) -> String {
    let mut value = path.to_string_lossy().into_owned();
    if !value.ends_with(std::path::MAIN_SEPARATOR)
        && !value.ends_with('/')
        && !value.ends_with('\\')
    {
        value.push(std::path::MAIN_SEPARATOR);
    }
    value
}

fn path_eq_ignore_case(left: &Path, right: &Path) -> bool {
    ordinal_ignore_case_key(&left.to_string_lossy())
        == ordinal_ignore_case_key(&right.to_string_lossy())
}

fn ordinal_ignore_case_key(value: &str) -> String {
    value.chars().flat_map(char::to_lowercase).collect()
}

fn absolute_lexical_path(path: &Path) -> Result<PathBuf, ToolJobContextError> {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };

    let mut normalized = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("smr-tool-job-{label}-{}-{id}", std::process::id()))
    }

    #[test]
    fn create_makes_all_isolated_directories() {
        let root = temp_root("create");
        let context = ToolJobContext::create(&root, None).unwrap();
        for path in [
            context.job_directory(),
            context.temp_directory(),
            context.home_directory(),
            context.roaming_app_data_directory(),
            context.local_app_data_directory(),
            context.java_preferences_directory(),
        ] {
            assert!(path.is_dir(), "{}", path.display());
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn build_environment_contains_expected_paths_and_java_overrides() {
        let root = temp_root("environment");
        let context = ToolJobContext::create(&root, None).unwrap();
        let environment = context.build_environment(true).unwrap();
        let expected_temp = context.temp_directory().to_string_lossy().into_owned();
        assert_eq!(environment.get("temp"), Some(Some(expected_temp.as_str())));
        let java = environment.get("JAVA_TOOL_OPTIONS").unwrap().unwrap();
        assert!(java.contains("-Duser.home=\""));
        assert!(java.contains("-Djava.util.prefs.userRoot=\""));
        assert_eq!(environment.get("_JAVA_OPTIONS"), Some(None));
        assert_eq!(environment.get("JDK_JAVA_OPTIONS"), Some(None));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn paths_outside_job_and_prefix_siblings_are_rejected() {
        let root = temp_root("containment");
        let context = ToolJobContext::create(&root, None).unwrap();
        assert!(context.ensure_path_inside_job(root.join("child")).is_ok());
        assert!(context
            .ensure_path_inside_job(root.with_file_name(format!(
                "{}-sibling",
                root.file_name().unwrap().to_string_lossy()
            )))
            .is_err());
        assert!(context
            .ensure_path_inside_job(root.parent().unwrap())
            .is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn create_directory_requires_relative_path_and_rejects_escape() {
        let root = temp_root("relative");
        let context = ToolJobContext::create(&root, None).unwrap();
        assert!(context.create_directory("nested/output").unwrap().is_dir());
        assert!(context.create_directory("../outside").is_err());
        assert!(context.create_directory(root.join("absolute")).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn prepare_output_file_creates_parent_and_removes_previous_file() {
        let root = temp_root("file");
        let context = ToolJobContext::create(&root, None).unwrap();
        let output = root.join("nested/output.bin");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, b"old").unwrap();
        let prepared = context.prepare_output_file(&output).unwrap();
        assert_eq!(prepared, output);
        assert!(!prepared.exists());
        assert!(context.prepare_output_file(&root).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn prepare_empty_directory_clears_only_the_requested_subdirectory() {
        let root = temp_root("empty");
        let context = ToolJobContext::create(&root, None).unwrap();
        let output = root.join("extract");
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("old.txt"), b"old").unwrap();
        context.prepare_empty_directory(&output).unwrap();
        assert!(output.is_dir());
        assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
        assert!(context.prepare_empty_directory(&root).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn java_isolation_rejects_quote_characters_in_home_path() {
        assert!(matches!(
            quote_java_property("user.home", Path::new("bad\"path")),
            Err(ToolJobContextError::JavaIsolationPathContainsQuote)
        ));
    }
}
