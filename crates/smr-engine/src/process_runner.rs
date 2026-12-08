//! Native process execution and lifecycle management.
//!
//! This module ports `Tools/ProcessRunner.cs`. Arguments remain separate
//! `Command` arguments (there is no shell-string concatenation), stdout and
//! stderr are drained concurrently, and timeout/cancellation preserve the
//! output collected before termination.

use crate::process_contracts::{
    ProcessOutputLine, ProcessOutputStream, ProcessRunCanceledError, ProcessRunRequest,
    ProcessRunResult, ProcessRunTimedOutError,
};
use std::fmt;
use std::io::{self, BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};
use wscompiler_core::CancellationToken;

/// Stateless native process runner.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessRunner;

/// Injectable process-runner abstraction corresponding to the C# `IProcessRunner`.
pub trait ProcessRunnerService: Send + Sync {
    fn run(
        &self,
        request: &ProcessRunRequest,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ProcessRunResult, ProcessRunnerError>;
}

/// Errors raised before a process result can be produced, or typed
/// cancellation/timeout outcomes carrying the partial process result.
#[derive(Debug)]
pub enum ProcessRunnerError {
    InvalidExecutable,
    InvalidTimeout,
    WorkingDirectory(io::Error),
    Spawn(io::Error),
    Wait(io::Error),
    CanceledBeforeStart(CancellationToken),
    Canceled(ProcessRunCanceledError),
    TimedOut(ProcessRunTimedOutError),
}

impl fmt::Display for ProcessRunnerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExecutable => formatter.write_str("An executable path is required."),
            Self::InvalidTimeout => formatter.write_str("A process timeout must be positive."),
            Self::WorkingDirectory(error) => {
                write!(
                    formatter,
                    "Could not resolve the process working directory: {error}"
                )
            }
            Self::Spawn(error) => {
                write!(formatter, "Could not start the external process: {error}")
            }
            Self::Wait(error) => {
                write!(
                    formatter,
                    "Could not wait for the external process: {error}"
                )
            }
            Self::CanceledBeforeStart(_) => {
                formatter.write_str("The external process was canceled before it started.")
            }
            Self::Canceled(error) => write!(formatter, "{error}"),
            Self::TimedOut(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ProcessRunnerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::WorkingDirectory(error) | Self::Spawn(error) | Self::Wait(error) => Some(error),
            Self::Canceled(error) => Some(error),
            Self::TimedOut(error) => Some(error),
            Self::InvalidExecutable | Self::InvalidTimeout | Self::CanceledBeforeStart(_) => None,
        }
    }
}

impl ProcessRunner {
    /// Run an external process and return its completed result.
    ///
    /// A non-zero exit code is not itself an error. Caller cancellation and
    /// request timeout are returned as typed errors whose `result` contains
    /// the exit code (or -1 if termination could not be observed), partial
    /// stdout/stderr and elapsed duration.
    pub fn run(
        &self,
        request: &ProcessRunRequest,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ProcessRunResult, ProcessRunnerError> {
        validate_request(request, cancellation)?;

        let working_directory =
            resolve_working_directory(request).map_err(ProcessRunnerError::WorkingDirectory)?;
        let started_at = SystemTime::now();
        let stopwatch = Instant::now();
        let stdout = Arc::new(Mutex::new(String::new()));
        let stderr = Arc::new(Mutex::new(String::new()));

        let mut command = Command::new(&request.file_name);
        command
            .args(&request.arguments)
            .current_dir(working_directory)
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for (name, value) in request.environment_variables.iter() {
            match value {
                Some(value) => {
                    command.env(name, value);
                }
                None => {
                    command.env_remove(name);
                }
            }
        }

        configure_process_platform(&mut command, request.show_window);

        let mut child = command.spawn().map_err(ProcessRunnerError::Spawn)?;
        let (pump_sender, pump_receiver) = mpsc::channel();
        let stdout_pump = child.stdout.take().map(|reader| {
            spawn_output_pump(
                reader,
                Arc::clone(&stdout),
                ProcessOutputStream::StandardOutput,
                request.progress.clone(),
                pump_sender.clone(),
            )
        });
        let stderr_pump = child.stderr.take().map(|reader| {
            spawn_output_pump(
                reader,
                Arc::clone(&stderr),
                ProcessOutputStream::StandardError,
                request.progress.clone(),
                pump_sender.clone(),
            )
        });
        drop(pump_sender);

        let timeout_started = Instant::now();
        let mut observed_status = None;
        let mut should_stop = false;

        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    observed_status = Some(status);
                    break;
                }
                Ok(None) => {}
                Err(error) => {
                    terminate_process_tree(&mut child);
                    return Err(ProcessRunnerError::Wait(error));
                }
            }

            if cancellation.is_some_and(CancellationToken::is_cancelled) {
                should_stop = true;
                break;
            }

            if request
                .timeout
                .is_some_and(|timeout| timeout_started.elapsed() >= timeout)
            {
                should_stop = true;
                break;
            }

            thread::sleep(Duration::from_millis(10));
        }

        let mut pumps = [stdout_pump, stderr_pump];

        if should_stop {
            terminate_process_tree(&mut child);
            observed_status = wait_for_termination(&mut child, Duration::from_secs(5));
            wait_for_pumps_bounded(&pump_receiver, &mut pumps, Duration::from_secs(2));

            let was_canceled = cancellation.is_some_and(CancellationToken::is_cancelled);
            let result = make_result(
                request,
                observed_status.as_ref(),
                snapshot(&stdout),
                snapshot(&stderr),
                started_at,
                stopwatch.elapsed(),
                was_canceled,
                !was_canceled,
            );

            if was_canceled {
                return Err(ProcessRunnerError::Canceled(ProcessRunCanceledError {
                    result,
                    cancellation_token: cancellation
                        .expect("caller cancellation requires a cancellation token")
                        .clone(),
                }));
            }

            return Err(ProcessRunnerError::TimedOut(ProcessRunTimedOutError {
                result,
            }));
        }

        // Match the C# implementation: after process exit, wait for both
        // redirected streams to reach EOF before returning.
        wait_for_pumps(&pump_receiver, &mut pumps);
        Ok(make_result(
            request,
            observed_status.as_ref(),
            snapshot(&stdout),
            snapshot(&stderr),
            started_at,
            stopwatch.elapsed(),
            false,
            false,
        ))
    }
}

impl ProcessRunnerService for ProcessRunner {
    fn run(
        &self,
        request: &ProcessRunRequest,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ProcessRunResult, ProcessRunnerError> {
        ProcessRunner::run(self, request, cancellation)
    }
}

fn validate_request(
    request: &ProcessRunRequest,
    cancellation: Option<&CancellationToken>,
) -> Result<(), ProcessRunnerError> {
    // C# checks cancellation before validating FileName and Timeout.
    if let Some(token) = cancellation.filter(|token| token.is_cancelled()) {
        return Err(ProcessRunnerError::CanceledBeforeStart(token.clone()));
    }
    if request.file_name.trim().is_empty() {
        return Err(ProcessRunnerError::InvalidExecutable);
    }
    if request.timeout.is_some_and(|timeout| timeout.is_zero()) {
        return Err(ProcessRunnerError::InvalidTimeout);
    }
    Ok(())
}

fn resolve_working_directory(request: &ProcessRunRequest) -> io::Result<PathBuf> {
    let current = std::env::current_dir()?;
    if let Some(directory) = request
        .working_directory
        .as_deref()
        .filter(|directory| !directory.trim().is_empty())
    {
        return Ok(absolute_lexical_path(Path::new(directory), &current));
    }

    let executable = absolute_lexical_path(Path::new(&request.file_name), &current);
    Ok(executable
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or(current))
}

fn absolute_lexical_path(path: &Path, current: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn configure_process_platform(command: &mut Command, show_window: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A dedicated process group lets cancellation terminate ordinary
        // descendants together rather than leaving grandchildren holding the
        // redirected output pipes open.
        command.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if !show_window {
            command.creation_flags(CREATE_NO_WINDOW);
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (command, show_window);
    }

    #[cfg(any(unix, windows))]
    let _ = show_window;
}

fn spawn_output_pump<R>(
    reader: R,
    destination: Arc<Mutex<String>>,
    stream: ProcessOutputStream,
    progress: Option<crate::process_contracts::ProcessProgressCallback>,
    completed: Sender<()>,
) -> JoinHandle<()>
where
    R: io::Read + Send + 'static,
{
    thread::spawn(move || {
        pump_output(reader, destination, stream, progress);
        let _ = completed.send(());
    })
}

// The explicit `match` names the three read outcomes (`line`, end of input,
// read error) that the C# loop distinguishes inside the body.
#[allow(clippy::while_let_loop)]
fn pump_output<R>(
    reader: R,
    destination: Arc<Mutex<String>>,
    stream: ProcessOutputStream,
    progress: Option<crate::process_contracts::ProcessProgressCallback>,
) where
    R: io::Read,
{
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    loop {
        match read_line_compatible(&mut reader, &mut bytes) {
            Ok(true) => {
                let line = String::from_utf8_lossy(&bytes).into_owned();
                {
                    let mut output = lock_unpoisoned(&destination);
                    output.push_str(&line);
                    output.push_str(native_newline());
                }

                if let Some(callback) = progress.as_ref() {
                    let event = ProcessOutputLine {
                        stream,
                        text: line,
                        timestamp: SystemTime::now(),
                    };
                    // C# deliberately swallows progress callback failures so
                    // one bad observer cannot stop draining a redirected pipe.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        callback(event);
                    }));
                }
            }
            Ok(false) | Err(_) => break,
        }
    }
}

/// Read a StreamReader.ReadLine-compatible line, recognizing LF, CRLF and CR.
/// Bytes are decoded later with UTF-8 replacement semantics, matching the
/// default replacement fallback of the C# UTF-8 StreamReader.
fn read_line_compatible<R: BufRead>(reader: &mut R, output: &mut Vec<u8>) -> io::Result<bool> {
    output.clear();
    let mut read_any = false;
    loop {
        let (consumed, delimiter) = {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                return Ok(read_any);
            }
            if let Some(index) = available
                .iter()
                .position(|byte| *byte == b'\n' || *byte == b'\r')
            {
                output.extend_from_slice(&available[..index]);
                (index + 1, Some(available[index]))
            } else {
                output.extend_from_slice(available);
                (available.len(), None)
            }
        };
        reader.consume(consumed);
        read_any = true;

        match delimiter {
            Some(b'\r') => {
                if reader.fill_buf()?.first() == Some(&b'\n') {
                    reader.consume(1);
                }
                return Ok(true);
            }
            Some(b'\n') => return Ok(true),
            Some(_) => unreachable!("only CR and LF are recognized delimiters"),
            None => {}
        }
    }
}

fn wait_for_pumps(receiver: &Receiver<()>, pumps: &mut [Option<JoinHandle<()>>; 2]) {
    let expected = pumps.iter().filter(|pump| pump.is_some()).count();
    for _ in 0..expected {
        if receiver.recv().is_err() {
            break;
        }
    }
    join_finished_pumps(pumps);
}

fn wait_for_pumps_bounded(
    receiver: &Receiver<()>,
    pumps: &mut [Option<JoinHandle<()>>; 2],
    timeout: Duration,
) {
    let expected = pumps.iter().filter(|pump| pump.is_some()).count();
    let deadline = Instant::now() + timeout;
    for _ in 0..expected {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match receiver.recv_timeout(remaining) {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    // A descendant that escaped the process group may still own a pipe. Do
    // not block the caller indefinitely; unfinished reader threads are safely
    // detached and retain their own output buffers until they finish.
    join_finished_pumps(pumps);
}

fn join_finished_pumps(pumps: &mut [Option<JoinHandle<()>>; 2]) {
    for slot in pumps.iter_mut() {
        if slot.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }
}

fn wait_for_termination(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return child.try_wait().ok().flatten();
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn terminate_process_tree(child: &mut Child) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }

    #[cfg(unix)]
    {
        use std::os::raw::c_int;
        extern "C" {
            fn kill(pid: c_int, signal: c_int) -> c_int;
        }
        const SIGKILL: c_int = 9;
        let process_group = -(child.id() as c_int);
        // SAFETY: kill is called with a negative process-group id created for
        // this child immediately before spawn. No pointers are involved.
        let result = unsafe { kill(process_group, SIGKILL) };
        if result == 0 {
            return;
        }
    }

    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let taskkill = Command::new("taskkill")
            .args(["/PID", pid.as_str(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if taskkill.is_ok_and(|status| status.success()) {
            return;
        }
    }

    // Match the C# fallback: if whole-tree termination is unavailable, still
    // request termination of the parent process.
    let _ = child.kill();
}

fn make_result(
    request: &ProcessRunRequest,
    status: Option<&ExitStatus>,
    standard_output: String,
    standard_error: String,
    started_at: SystemTime,
    duration: Duration,
    was_canceled: bool,
    timed_out: bool,
) -> ProcessRunResult {
    ProcessRunResult {
        request: request.clone(),
        exit_code: status.map(exit_code).unwrap_or(-1),
        standard_output,
        standard_error,
        started_at,
        duration,
        was_canceled,
        timed_out,
    }
}

fn exit_code(status: &ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal().map(|signal| 128 + signal).unwrap_or(-1)
    }
    #[cfg(not(unix))]
    {
        -1
    }
}

fn snapshot(buffer: &Arc<Mutex<String>>) -> String {
    lock_unpoisoned(buffer).clone()
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn native_newline() -> &'static str {
    if cfg!(windows) {
        "\r\n"
    } else {
        "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};

    fn run_shell(
        script: &str,
        timeout: Option<Duration>,
    ) -> Result<ProcessRunResult, ProcessRunnerError> {
        let mut request = ProcessRunRequest::new("sh");
        request.arguments = vec!["-c".to_owned(), script.to_owned()];
        request.timeout = timeout;
        ProcessRunner.run(&request, None)
    }

    #[cfg(unix)]
    #[test]
    fn captures_stdout_and_stderr_concurrently_and_preserves_final_unterminated_line() {
        let result = run_shell(
            "printf 'out-one\\n'; printf 'err-one\\n' >&2; printf 'tail'",
            None,
        )
        .unwrap();
        assert_eq!(
            result.standard_output,
            format!("out-one{}tail{}", native_newline(), native_newline())
        );
        assert_eq!(
            result.standard_error,
            format!("err-one{}", native_newline())
        );
        assert!(result.succeeded());
    }

    #[cfg(unix)]
    #[test]
    fn arguments_are_passed_without_shell_requoting() {
        let mut request = ProcessRunRequest::new("sh");
        request.arguments = vec![
            "-c".to_owned(),
            "printf '%s' \"$1\"".to_owned(),
            "process-runner-test".to_owned(),
            "value with spaces; $HOME".to_owned(),
        ];
        let result = ProcessRunner.run(&request, None).unwrap();
        assert_eq!(
            result.standard_output,
            format!("value with spaces; $HOME{}", native_newline())
        );
    }

    #[cfg(unix)]
    #[test]
    fn environment_values_are_set_and_null_removes_inherited_variables() {
        // Use an absolute shell path so removing variables does not prevent
        // spawn. PATH is deliberately avoided: POSIX shells assign their own
        // default PATH when it is absent from the environment.
        let mut request = ProcessRunRequest::new("/bin/sh");
        request.arguments = vec![
            "-c".to_owned(),
            "printf '%s|%s' \"$SMR_RUNNER_SET\" \"${HOME-unset}\"".to_owned(),
        ];
        request
            .environment_variables
            .set("SMR_RUNNER_SET", Some("configured".to_owned()));
        request.environment_variables.set("HOME", None);
        let result = ProcessRunner.run(&request, None).unwrap();
        assert_eq!(
            result.standard_output,
            format!("configured|unset{}", native_newline())
        );
    }

    #[cfg(unix)]
    #[test]
    fn timeout_preserves_partial_output_and_terminates_process_group() {
        let result = run_shell(
            "printf 'started\\n'; sleep 30",
            Some(Duration::from_millis(100)),
        );
        let Err(ProcessRunnerError::TimedOut(error)) = result else {
            panic!("expected a timed-out process result");
        };
        assert!(error.result.timed_out);
        assert!(!error.result.was_canceled);
        assert!(error.result.standard_output.contains("started"));
        assert!(error.result.duration < Duration::from_secs(8));
    }

    #[cfg(unix)]
    #[test]
    fn caller_cancellation_preserves_partial_output() {
        let token = CancellationToken::new();
        let cancel = token.clone();
        let thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            cancel.cancel();
        });
        let mut request = ProcessRunRequest::new("sh");
        request.arguments = vec!["-c".to_owned(), "printf 'started\\n'; sleep 30".to_owned()];
        let result = ProcessRunner.run(&request, Some(&token));
        thread.join().unwrap();
        let Err(ProcessRunnerError::Canceled(error)) = result else {
            panic!("expected a canceled process result");
        };
        assert!(error.result.was_canceled);
        assert!(error.cancellation_token.is_cancelled());
        assert!(!error.result.timed_out);
        assert!(error.result.standard_output.contains("started"));
    }

    #[cfg(unix)]
    #[test]
    fn progress_callback_receives_stream_and_callback_panics_do_not_stop_drain() {
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_callback = Arc::clone(&seen);
        let mut request = ProcessRunRequest::new("sh");
        request.arguments = vec![
            "-c".to_owned(),
            "printf 'first\\n'; printf 'second\\n' >&2; printf 'last\\n'".to_owned(),
        ];
        request.progress = Some(Arc::new(move |event| {
            seen_callback.fetch_add(1, Ordering::SeqCst);
            if event.text == "first" {
                panic!("observer failure must be ignored");
            }
        }));
        let result = ProcessRunner.run(&request, None).unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 3);
        assert!(result.standard_output.contains("last"));
        assert!(result.standard_error.contains("second"));
    }

    #[cfg(unix)]
    #[test]
    fn reads_cr_only_line_endings_like_stream_reader() {
        let result = run_shell("printf 'one\\rtwo\\rthree\\n'", None).unwrap();
        assert_eq!(
            result.standard_output,
            format!("one{0}two{0}three{0}", native_newline())
        );
    }

    #[test]
    fn rejects_blank_executable_and_non_positive_timeout() {
        let mut request = ProcessRunRequest::new("  ");
        assert!(matches!(
            ProcessRunner.run(&request, None),
            Err(ProcessRunnerError::InvalidExecutable)
        ));
        request.file_name = "tool".to_owned();
        request.timeout = Some(Duration::ZERO);
        assert!(matches!(
            ProcessRunner.run(&request, None),
            Err(ProcessRunnerError::InvalidTimeout)
        ));
    }

    #[test]
    fn cancellation_before_start_is_reported_before_request_validation() {
        let token = CancellationToken::new();
        token.cancel();
        let request = ProcessRunRequest::new("");
        assert!(matches!(
            ProcessRunner.run(&request, Some(&token)),
            Err(ProcessRunnerError::CanceledBeforeStart(canceled_token))
                if canceled_token.is_cancelled()
        ));
    }

    #[cfg(unix)]
    #[test]
    fn honors_explicit_working_directory() {
        let directory = std::env::temp_dir();
        let mut request = ProcessRunRequest::new("sh");
        request.working_directory = Some(directory.to_string_lossy().into_owned());
        request.arguments = vec!["-c".to_owned(), "pwd".to_owned()];
        let result = ProcessRunner.run(&request, None).unwrap();
        assert_eq!(PathBuf::from(result.standard_output.trim()), directory);
    }

    #[cfg(unix)]
    #[test]
    fn nonzero_exit_code_is_returned_without_runner_error() {
        let result = run_shell("exit 7", None).unwrap();
        assert_eq!(result.exit_code, 7);
        assert!(!result.succeeded());
    }

    #[cfg(unix)]
    #[test]
    fn malformed_utf8_is_decoded_with_replacement_characters() {
        let result = run_shell(r"printf '\377\n'", None).unwrap();
        assert_eq!(result.standard_output, format!("�{}", native_newline()));
    }

    #[cfg(windows)]
    #[test]
    fn windows_runner_launches_hidden_console_process_and_collects_output() {
        let mut request = ProcessRunRequest::new("cmd.exe");
        request.arguments = vec!["/C".to_owned(), "echo runner-output".to_owned()];
        let result = ProcessRunner.run(&request, None).unwrap();
        assert_eq!(result.standard_output.trim(), "runner-output");
        assert!(result.succeeded());
    }

    #[cfg(unix)]
    #[test]
    fn runner_service_trait_supports_injected_implementations() {
        let runner: &dyn ProcessRunnerService = &ProcessRunner;
        let mut request = ProcessRunRequest::new("sh");
        request.arguments = vec!["-c".to_owned(), "printf 'trait\n'".to_owned()];
        let result = runner.run(&request, None).unwrap();
        assert!(result.standard_output.contains("trait"));
    }

    #[cfg(unix)]
    #[test]
    fn combined_output_uses_the_result_contract() {
        let result = run_shell("printf 'out\\n'; printf 'err\\n' >&2", None).unwrap();
        assert_eq!(
            result.combined_output(),
            format!("out{}err{}", native_newline(), native_newline())
        );
    }
}
