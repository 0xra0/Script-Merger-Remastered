//! Shared process execution contracts.
//!
//! This module ports the data contracts from `Tools/ProcessContracts.cs`.
//! The native `process_runner` module consumes these contracts; callers pass
//! executable arguments separately and do not rely on shell quoting.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use wscompiler_core::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessOutputStream {
    StandardOutput,
    StandardError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutputLine {
    pub stream: ProcessOutputStream,
    pub text: String,
    /// UTC wall-clock time at which the line was observed.
    pub timestamp: SystemTime,
}

pub type ProcessProgressCallback = Arc<dyn Fn(ProcessOutputLine) + Send + Sync + 'static>;

/// Environment updates applied to a child process. A `None` value removes an
/// inherited variable; key replacement follows the C# OrdinalIgnoreCase map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessEnvironment {
    entries: Vec<(String, Option<String>)>,
}

impl ProcessEnvironment {
    pub fn set(&mut self, name: impl Into<String>, value: Option<String>) {
        let name = name.into();
        if let Some((existing_name, existing_value)) = self
            .entries
            .iter_mut()
            .find(|(existing_name, _)| existing_name.eq_ignore_ascii_case(&name))
        {
            *existing_name = name;
            *existing_value = value;
        } else {
            self.entries.push((name, value));
        }
    }

    pub fn get(&self, name: &str) -> Option<Option<&str>> {
        self.entries
            .iter()
            .find(|(existing_name, _)| existing_name.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_deref())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.entries
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_deref()))
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Arguments for a process invocation. Arguments are always passed as
/// individual values, never concatenated into a shell command line.
#[derive(Clone)]
pub struct ProcessRunRequest {
    pub file_name: String,
    pub arguments: Vec<String>,
    pub working_directory: Option<String>,
    pub environment_variables: ProcessEnvironment,
    pub timeout: Option<Duration>,
    pub progress: Option<ProcessProgressCallback>,
    pub show_window: bool,
}

impl ProcessRunRequest {
    pub fn new(file_name: impl Into<String>) -> Self {
        Self {
            file_name: file_name.into(),
            arguments: Vec::new(),
            working_directory: None,
            environment_variables: ProcessEnvironment::default(),
            timeout: None,
            progress: None,
            show_window: false,
        }
    }
}

impl fmt::Debug for ProcessRunRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessRunRequest")
            .field("file_name", &self.file_name)
            .field("arguments", &self.arguments)
            .field("working_directory", &self.working_directory)
            .field("environment_variables", &self.environment_variables)
            .field("timeout", &self.timeout)
            .field("has_progress_callback", &self.progress.is_some())
            .field("show_window", &self.show_window)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ProcessRunResult {
    pub request: ProcessRunRequest,
    pub exit_code: i32,
    pub standard_output: String,
    pub standard_error: String,
    pub started_at: SystemTime,
    pub duration: Duration,
    pub was_canceled: bool,
    pub timed_out: bool,
}

impl ProcessRunResult {
    pub fn succeeded(&self) -> bool {
        self.exit_code == 0 && !self.was_canceled && !self.timed_out
    }

    /// Match `ProcessRunResult.CombinedOutput`, including the original rule
    /// that a whitespace-only stream is treated as empty.
    pub fn combined_output(&self) -> String {
        if self.standard_output.trim().is_empty() {
            return self.standard_error.clone();
        }
        if self.standard_error.trim().is_empty() {
            return self.standard_output.clone();
        }

        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        format!(
            "{}{}{}",
            self.standard_output.trim_end(),
            newline,
            self.standard_error
        )
    }
}

#[derive(Debug, Clone)]
pub struct ProcessRunCanceledError {
    pub result: ProcessRunResult,
    /// The caller token that requested cancellation, matching the C#
    /// OperationCanceledException.CancellationToken property.
    pub cancellation_token: CancellationToken,
}

impl fmt::Display for ProcessRunCanceledError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "The external process was canceled and termination of its process tree was requested.",
        )
    }
}

impl std::error::Error for ProcessRunCanceledError {}

#[derive(Debug, Clone)]
pub struct ProcessRunTimedOutError {
    pub result: ProcessRunResult,
}

impl fmt::Display for ProcessRunTimedOutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let timeout = self
            .result
            .request
            .timeout
            .map(format_dotnet_timespan)
            .unwrap_or_default();
        write!(
            formatter,
            "The external process exceeded its timeout of {timeout}; termination of its process tree was requested."
        )
    }
}

impl std::error::Error for ProcessRunTimedOutError {}

fn format_dotnet_timespan(value: Duration) -> String {
    let total_seconds = value.as_secs();
    let days = total_seconds / 86_400;
    let hours = (total_seconds / 3_600) % 24;
    let minutes = (total_seconds / 60) % 60;
    let seconds = total_seconds % 60;
    let ticks = value.subsec_nanos() / 100;
    let clock = if days > 0 {
        format!("{days}.{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    };
    if ticks == 0 {
        clock
    } else {
        let fraction = format!("{ticks:07}");
        format!("{clock}.{}", fraction.trim_end_matches('0'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(stdout: &str, stderr: &str, exit_code: i32) -> ProcessRunResult {
        ProcessRunResult {
            request: ProcessRunRequest::new("tool"),
            exit_code,
            standard_output: stdout.to_owned(),
            standard_error: stderr.to_owned(),
            started_at: SystemTime::UNIX_EPOCH,
            duration: Duration::from_millis(12),
            was_canceled: false,
            timed_out: false,
        }
    }

    #[test]
    fn environment_updates_replace_keys_case_insensitively() {
        let mut environment = ProcessEnvironment::default();
        environment.set("TEMP", Some("first".to_owned()));
        environment.set("temp", None);

        assert_eq!(environment.iter().count(), 1);
        assert_eq!(environment.get("TeMp"), Some(None));
    }

    #[test]
    fn combined_output_uses_only_the_non_whitespace_stream() {
        assert_eq!(result("  \n", "error\n", 1).combined_output(), "error\n");
        assert_eq!(result("output\n", " \t", 0).combined_output(), "output\n");
    }

    #[test]
    fn combined_output_trims_only_the_end_of_stdout_before_joining() {
        let output = result("first  \n\n", "second\n", 1).combined_output();
        assert_eq!(
            output,
            format!("first{}second\n", if cfg!(windows) { "\r\n" } else { "\n" })
        );
    }

    #[test]
    fn timeout_error_uses_the_dotnet_timespan_shape() {
        let mut value = result("", "", -1);
        value.request.timeout = Some(Duration::from_millis(1_234));
        value.timed_out = true;
        let error = ProcessRunTimedOutError { result: value };
        assert!(error.to_string().contains("00:00:01.234"));
    }

    #[test]
    fn success_requires_zero_exit_and_no_cancel_or_timeout() {
        let mut value = result("", "", 0);
        assert!(value.succeeded());
        value.exit_code = 1;
        assert!(!value.succeeded());
        value.exit_code = 0;
        value.was_canceled = true;
        assert!(!value.succeeded());
        value.was_canceled = false;
        value.timed_out = true;
        assert!(!value.succeeded());
    }
}
