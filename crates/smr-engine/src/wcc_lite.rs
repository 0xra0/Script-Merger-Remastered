//! `Tools/WccLite.cs` and `Tools/WccTermsConsent.cs` — both W3Bundle and a
//! configured wcc_lite use this entry point for packing and error reporting,
//! and consent belongs to a particular copy of WCC and its terms.
//!
//! The C# reads `Program.Settings` and shows dialogs/forms through static
//! state; the Rust port takes prompts, a terms-confirmation callback and a
//! process runner as parameters (documented difference).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::process_contracts::{ProcessRunRequest, ProcessRunResult};
use crate::workflow_contracts::EngineSettings;

pub const W_CC_LITE_PATH_KEY: &str = "WccLitePath";
const BUNDLED_PREFERRED: (&str, &str) = ("Tools", "W3Bundle");
const DOCUMENT_VERSION: i32 = 1;
const RUN_TIMEOUT_MINUTES: u64 = 15;

/// Dialogs the C# reaches through `Program.MainFrm`.
pub struct WccPrompts<'a> {
    pub show_error: &'a mut dyn FnMut(&str),
    /// The terms dialog; `true` accepts the terms for this WCC copy.
    pub confirm_terms: &'a mut dyn FnMut(&Path) -> bool,
}

/// `WccTermsConsent.ConsentDocument`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ConsentDocument {
    version: i32,
    wcc_sha256: String,
    terms_sha256: String,
    accepted_utc: i64,
}

/// Default consent location next to the application's `Data` folder.
pub fn default_consent_path(application_directory: &str) -> PathBuf {
    Path::new(application_directory)
        .join("Data")
        .join("wcc-terms-consent.json")
}

/// `WccLite.FindBundledExecutable`.
pub fn find_bundled_executable(application_directory: &str) -> String {
    let preferred = Path::new(application_directory)
        .join(BUNDLED_PREFERRED.0)
        .join(BUNDLED_PREFERRED.1)
        .join("W3Bundle.exe");
    let legacy = Path::new(application_directory)
        .join(BUNDLED_PREFERRED.1)
        .join("W3Bundle.exe");

    if preferred.is_file() || !legacy.is_file() {
        preferred.to_string_lossy().into_owned()
    } else {
        legacy.to_string_lossy().into_owned()
    }
}

/// An old bundled-tool path may still be saved after an update. Resolve it
/// to the current Tools folder.
pub fn resolve_executable(configured_path: &str, application_directory: &str) -> String {
    if configured_path.trim().is_empty() {
        let bundled = find_bundled_executable(application_directory);

        return if Path::new(&bundled).is_file() {
            bundled
        } else {
            String::new()
        };
    }

    let selected = match absolute_from(configured_path, application_directory) {
        Some(selected) => selected,
        None => return configured_path.to_owned(),
    };
    let preferred = Path::new(application_directory)
        .join(BUNDLED_PREFERRED.0)
        .join(BUNDLED_PREFERRED.1)
        .join("W3Bundle.exe");
    let legacy = Path::new(application_directory)
        .join(BUNDLED_PREFERRED.1)
        .join("W3Bundle.exe");

    // Migrate only this installation's bundled paths; custom tools remain
    // selected.
    if selected.eq_ignore_ascii_case(&preferred.to_string_lossy())
        || selected.eq_ignore_ascii_case(&legacy.to_string_lossy())
    {
        let bundled = find_bundled_executable(application_directory);

        if Path::new(&bundled).is_file() {
            return bundled;
        }
    }

    selected
}

/// Save paths inside the application folder as relative paths so the
/// installation can be moved.
pub fn setting_path(selected_path: &str, application_directory: &str) -> String {
    if selected_path.trim().is_empty() {
        return String::new();
    }

    let resolved = resolve_executable(selected_path, application_directory);
    let absolute = match absolute_from(&resolved, application_directory) {
        Some(absolute) => absolute,
        None => return selected_path.to_owned(),
    };
    let relative = relative_to(Path::new(&absolute), application_directory);
    let rooted = Path::new(&relative).is_absolute();

    if relative != ".." && !relative.starts_with("..\\") && !relative.starts_with("../") && !rooted
    {
        relative
    } else {
        absolute
    }
}

/// `WccLite.IsW3Bundle`.
pub fn is_w3_bundle(executable: &str) -> bool {
    // Windows-style paths keep their file name after backslashes on Unix.
    let name = executable.rsplit(['/', '\\']).next().unwrap_or(executable);
    name.eq_ignore_ascii_case("W3Bundle.exe")
}

/// `WccLite.ToolArguments`.
pub fn tool_arguments(executable: &str, arguments: &[String]) -> Vec<String> {
    if is_w3_bundle(executable) {
        arguments.to_vec()
    } else {
        arguments
            .iter()
            .cloned()
            .chain(["-agreetoterms".to_owned()])
            .collect()
    }
}

/// `WccLite.PackBundle`.
pub fn pack_bundle(
    source_dir: &str,
    output_dir: &str,
    application_directory: &str,
    settings: &dyn EngineSettings,
    prompts: &mut WccPrompts<'_>,
    runner: &mut dyn FnMut(ProcessRunRequest) -> Result<ProcessRunResult, String>,
) -> i32 {
    if !Path::new(source_dir).is_dir() {
        (prompts.show_error)(&crate::ui_text::format_text(
            "WccLite",
            "Can't find content directory to pack into bundle:\n\n{0}",
            &[source_dir.to_owned()],
        ));

        return 1;
    }

    if let Err(error) = std::fs::create_dir_all(output_dir) {
        (prompts.show_error)(&error.to_string());

        return 1;
    }

    let bundle_path = Path::new(output_dir).join("blob0.bundle");

    delete_output(&bundle_path);

    let result = run(
        &[
            "pack".to_owned(),
            format!("-dir={}", absolute(Path::new(source_dir)).to_string_lossy()),
            format!(
                "-outdir={}",
                absolute(Path::new(output_dir)).to_string_lossy()
            ),
        ],
        &crate::ui_text::t(
            "WccLite",
            "Error packing merged content into a new bundle.\nThe bundle packer's output is below.",
        ),
        application_directory,
        settings,
        prompts,
        runner,
    );

    if result == 0 && (output_missing_or_empty(&bundle_path)) {
        (prompts.show_error)(&crate::ui_text::t(
            "WccLite",
            "The bundle packer exited without creating a non-empty blob0.bundle.",
        ));

        return 1;
    }

    result
}

/// Require a nonempty metadata.store before treating the tool run as
/// successful.
pub fn generate_metadata(
    bundle_dir: &str,
    application_directory: &str,
    settings: &dyn EngineSettings,
    prompts: &mut WccPrompts<'_>,
    runner: &mut dyn FnMut(ProcessRunRequest) -> Result<ProcessRunResult, String>,
) -> i32 {
    let metadata_path = Path::new(bundle_dir).join("metadata.store");

    delete_output(&metadata_path);

    let result = run(
        &[
            "metadatastore".to_owned(),
            format!("-path={}", absolute(Path::new(bundle_dir)).to_string_lossy()),
        ],
        &crate::ui_text::t(
            "WccLite",
            "Error generating metadata.store for the new merged bundle.\nThe bundle packer's output is below.",
        ),
        application_directory,
        settings,
        prompts,
        runner,
    );

    if result == 0 && output_missing_or_empty(&metadata_path) {
        (prompts.show_error)(&crate::ui_text::t(
            "WccLite",
            "The bundle packer exited without creating a non-empty metadata.store.",
        ));

        return 1;
    }

    result
}

/// `WccLite.Run`.
pub fn run(
    arguments: &[String],
    failure_message: &str,
    application_directory: &str,
    settings: &dyn EngineSettings,
    prompts: &mut WccPrompts<'_>,
    runner: &mut dyn FnMut(ProcessRunRequest) -> Result<ProcessRunResult, String>,
) -> i32 {
    let configured = settings.get(W_CC_LITE_PATH_KEY).unwrap_or_default();
    let exe_path = resolve_executable(&configured, application_directory);

    match try_validate_installation(&exe_path, application_directory) {
        Ok(()) => {}
        Err(reason) => {
            (prompts.show_error)(&crate::ui_text::format_text(
                "WccLite",
                "Configure W3Bundle.exe or wcc_lite.exe in Menu > Dependency Locations, then retry.\n\n{0}",
                &[reason],
            ));

            return 1;
        }
    }

    if !is_w3_bundle(&exe_path) && !ensure_accepted(&exe_path, prompts) {
        return 1;
    }

    let accepted_arguments = tool_arguments(&exe_path, arguments);
    let full_path = absolute(Path::new(&exe_path));
    let mut request = ProcessRunRequest::new(full_path.to_string_lossy().into_owned());
    request.arguments = accepted_arguments;
    request.working_directory = full_path
        .parent()
        .map(|path| path.to_string_lossy().into_owned());
    request.timeout = Some(Duration::from_secs(RUN_TIMEOUT_MINUTES * 60));

    let run_result = match runner(request) {
        Ok(result) => result,
        Err(error) => {
            (prompts.show_error)(&format!("{failure_message}\n\n{error}"));

            return 1;
        }
    };
    let operation_failed = run_result
        .combined_output()
        .to_ascii_lowercase()
        .contains("Wcc operation failed".to_ascii_lowercase().as_str());

    if !run_result.succeeded() || operation_failed {
        let diagnostics = if run_result.combined_output().trim().is_empty() {
            crate::ui_text::format_text(
                "WccLite",
                "{0} exited with code {1}.",
                &[
                    full_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    run_result.exit_code.to_string(),
                ],
            )
        } else {
            let combined = run_result.combined_output();
            let lines: Vec<&str> = combined
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            let start = lines.len().saturating_sub(80);
            lines[start..].join("\n")
        };

        (prompts.show_error)(&format!("{failure_message}\n\n{diagnostics}"));

        return 1;
    }

    0
}

/// `WccLite.TryValidateInstallation`: `Ok(())` when the installation is
/// usable, `Err(reason)` with the C# message otherwise.
pub fn try_validate_installation(path: &str, application_directory: &str) -> Result<(), String> {
    let resolved = if path.trim().is_empty() {
        String::new()
    } else {
        resolve_executable(path, application_directory)
    };

    if resolved.trim().is_empty() || !Path::new(&resolved).is_file() {
        return Err(crate::ui_text::t(
            "WccLite",
            "Select W3Bundle.exe or a Remastered-compatible wcc_lite.exe.",
        ));
    }

    let full_path = absolute(Path::new(&resolved));

    if is_w3_bundle(&full_path.to_string_lossy()) {
        return Ok(());
    }

    let is_wcc_lite = full_path
        .file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case("wcc_lite.exe"))
        .unwrap_or(false);

    if !is_wcc_lite {
        return Err(crate::ui_text::t(
            "WccLite",
            "The selected file must be named W3Bundle.exe or wcc_lite.exe.",
        ));
    }

    let terms_path = full_path
        .parent()
        .map(|directory| directory.join("wcc_eula.rtf"))
        .unwrap_or_default();

    if !terms_path.is_file() {
        return Err(crate::ui_text::t(
            "WccLite",
            "The selected WCC installation is incomplete because wcc_eula.rtf is not beside wcc_lite.exe.",
        ));
    }

    Ok(())
}

/// `WccTermsConsent.EnsureAccepted`.
pub fn ensure_accepted(wcc_path: &str, prompts: &mut WccPrompts<'_>) -> bool {
    ensure_accepted_at(
        wcc_path,
        &default_consent_path(&application_base()),
        prompts,
    )
}

/// `EnsureAccepted` with an explicit consent path (testable).
pub fn ensure_accepted_at(
    wcc_path: &str,
    consent_path: &Path,
    prompts: &mut WccPrompts<'_>,
) -> bool {
    let executable = absolute(Path::new(wcc_path));
    let terms_path = executable
        .parent()
        .map(|directory| directory.join("wcc_eula.rtf"))
        .unwrap_or_default();

    if !terms_path.is_file() {
        (prompts.show_error)(&crate::ui_text::format_text(
            "WccTermsConsent",
            "The CD Projekt RED WCC terms file is missing:\n\n{0}\n\nSelect a complete Remastered-compatible WCC installation before packing merged XML files.",
            &[terms_path.to_string_lossy().into_owned()],
        ));

        return false;
    }

    let hashes = (|| -> Result<(String, String), String> {
        let wcc_hash = hash_file(&executable)?;
        let terms_hash = hash_file(&terms_path)?;

        Ok((wcc_hash, terms_hash))
    })();

    let (wcc_hash, terms_hash) = match hashes {
        Ok(hashes) => hashes,
        Err(error) => {
            (prompts.show_error)(&crate::ui_text::format_text(
                "WccTermsConsent",
                "Script Merger Remastered could not verify the WCC terms state.\n\n{0}",
                &[error],
            ));

            return false;
        }
    };

    match has_matching_consent(consent_path, &wcc_hash, &terms_hash) {
        Ok(true) => return true,
        Ok(false) => {}
        Err(error) => {
            (prompts.show_error)(&crate::ui_text::format_text(
                "WccTermsConsent",
                "Script Merger Remastered could not verify the WCC terms state.\n\n{0}",
                &[error],
            ));

            return false;
        }
    }

    if !(prompts.confirm_terms)(&terms_path) {
        return false;
    }

    match save_consent(consent_path, &wcc_hash, &terms_hash) {
        Ok(()) => true,
        Err(error) => {
            (prompts.show_error)(&crate::ui_text::format_text(
                "WccTermsConsent",
                "Your acceptance could not be saved to Script Merger Remastered's portable data folder. No WCC operation was started.\n\n{0}",
                &[error],
            ));

            false
        }
    }
}

/// `WccTermsConsent.HasMatchingConsent`.
pub fn has_matching_consent(path: &Path, wcc_hash: &str, terms_hash: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }

    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let document: ConsentDocument =
        serde_json::from_str(&text).map_err(|error| error.to_string())?;

    Ok(document.version == DOCUMENT_VERSION
        && document.wcc_sha256.eq_ignore_ascii_case(wcc_hash)
        && document.terms_sha256.eq_ignore_ascii_case(terms_hash))
}

/// Write the complete consent file before replacing the saved copy.
pub fn save_consent(path: &Path, wcc_hash: &str, terms_hash: &str) -> Result<(), String> {
    let full_path = absolute(path);

    if let Some(directory) = full_path.parent() {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }

    let document = ConsentDocument {
        version: DOCUMENT_VERSION,
        wcc_sha256: wcc_hash.to_owned(),
        terms_sha256: terms_hash.to_owned(),
        accepted_utc: unix_time_seconds(),
    };
    let text = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
    let temp_path = full_path.with_extension(format!("json.{}.tmp", test_guid().replace('-', "")));

    let result = (|| -> Result<(), String> {
        std::fs::write(&temp_path, text.as_bytes()).map_err(|error| error.to_string())?;

        // `File.Move(overwrite: true)`.
        std::fs::copy(&temp_path, &full_path).map_err(|error| error.to_string())?;

        Ok(())
    })();

    let _ = std::fs::remove_file(&temp_path);
    result
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];

    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Ok(hex_upper(&hasher.finalize()))
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn output_missing_or_empty(path: &Path) -> bool {
    !path.is_file()
        || std::fs::metadata(path)
            .map(|metadata| metadata.len() == 0)
            .unwrap_or(true)
}

fn delete_output(path: &Path) {
    if path.is_file() {
        let _ = std::fs::remove_file(path);
    }
}

fn application_base() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .to_string_lossy()
        .into_owned()
}

fn unix_time_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// `Guid.NewGuid("N")`-shaped identifier for temporary files.
pub fn test_guid() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    format!(
        "{:016x}{:016x}",
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|base| base.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn absolute_from(path: &str, base: &str) -> Option<String> {
    let base_path = absolute(Path::new(base));
    let candidate = base_path.join(path);
    Some(normalize(&candidate))
}

fn normalize(path: &Path) -> String {
    let mut components: Vec<String> = Vec::new();
    let mut root = String::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                components.pop();
            }
            std::path::Component::CurDir => {}
            std::path::Component::RootDir => {
                root = "/".to_owned();
            }
            std::path::Component::Prefix(prefix) => {
                root = prefix.as_os_str().to_string_lossy().into_owned();
            }
            other => components.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }

    if components.is_empty() {
        if root.is_empty() {
            "/".to_owned()
        } else {
            root
        }
    } else if root.is_empty() || root.ends_with('/') || root.ends_with('\\') {
        format!("{root}{}", components.join("/"))
    } else {
        format!("{root}/{}", components.join("/"))
    }
}

fn relative_to(path: &Path, base: &str) -> String {
    let path_text = path.to_string_lossy().replace('\\', "/");
    let base_text = absolute(Path::new(base))
        .to_string_lossy()
        .replace('\\', "/");
    let path_lower = path_text.to_ascii_lowercase();
    let base_lower = base_text.to_ascii_lowercase();

    if path_lower == base_lower {
        ".".to_owned()
    } else if path_lower.starts_with(&format!("{base_lower}/")) {
        path_text[base_text.len() + 1..].to_owned()
    } else {
        path_text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_contracts::ProcessEnvironment;
    use crate::workflow_contracts::EngineSettings;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StubSettings {
        values: std::collections::HashMap<String, String>,
    }

    impl EngineSettings for StubSettings {
        fn get(&self, key: &str) -> Option<String> {
            self.values.get(key).cloned()
        }
    }

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-wcc-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    struct CapturedPrompts {
        errors: RefCell<Vec<String>>,
        terms_shown: RefCell<Vec<PathBuf>>,
        accept: std::cell::Cell<bool>,
    }

    impl CapturedPrompts {
        fn show_error(&self) -> impl FnMut(&str) + '_ {
            let errors = &self.errors;
            move |message: &str| errors.borrow_mut().push(message.to_owned())
        }

        fn confirm_terms(&self) -> impl FnMut(&Path) -> bool + '_ {
            let terms_shown = &self.terms_shown;
            let accept = &self.accept;
            move |terms: &Path| {
                terms_shown.borrow_mut().push(terms.to_path_buf());
                accept.get()
            }
        }
    }

    fn fake_result(request: ProcessRunRequest, exit_code: i32, output: &str) -> ProcessRunResult {
        ProcessRunResult {
            request,
            exit_code,
            standard_output: output.to_owned(),
            standard_error: String::new(),
            started_at: std::time::SystemTime::UNIX_EPOCH,
            duration: Duration::from_secs(1),
            was_canceled: false,
            timed_out: false,
        }
    }

    #[test]
    fn bundled_executables_prefer_the_tools_folder() {
        let root = unique_root("bundled");
        assert_eq!(
            find_bundled_executable(&root.to_string_lossy()),
            root.join("Tools")
                .join("W3Bundle")
                .join("W3Bundle.exe")
                .to_string_lossy()
        );

        // The legacy folder wins only when the preferred one is absent.
        std::fs::create_dir_all(root.join("W3Bundle")).unwrap();
        std::fs::write(root.join("W3Bundle").join("W3Bundle.exe"), b"MZ").unwrap();
        assert_eq!(
            find_bundled_executable(&root.to_string_lossy()),
            root.join("W3Bundle").join("W3Bundle.exe").to_string_lossy()
        );

        // The preferred Tools path wins when both exist.
        std::fs::create_dir_all(root.join("Tools").join("W3Bundle")).unwrap();
        std::fs::write(
            root.join("Tools").join("W3Bundle").join("W3Bundle.exe"),
            b"MZ",
        )
        .unwrap();
        assert_eq!(
            find_bundled_executable(&root.to_string_lossy()),
            root.join("Tools")
                .join("W3Bundle")
                .join("W3Bundle.exe")
                .to_string_lossy()
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn saved_bundled_paths_migrate_to_the_current_tools_folder() {
        let root = unique_root("migrate");
        std::fs::create_dir_all(root.join("W3Bundle")).unwrap();
        let legacy = root.join("W3Bundle").join("W3Bundle.exe");
        std::fs::write(&legacy, b"MZ").unwrap();

        // A saved legacy path resolves to the (missing) preferred location
        // and falls back to the existing legacy copy.
        let resolved = resolve_executable(&legacy.to_string_lossy(), &root.to_string_lossy());
        assert!(resolved.ends_with("W3Bundle.exe"));

        // Custom tool paths are kept as-is.
        let custom = root.join("custom").join("wcc_lite.exe");
        std::fs::create_dir_all(custom.parent().unwrap()).unwrap();
        std::fs::write(&custom, b"MZ").unwrap();
        assert_eq!(
            resolve_executable(&custom.to_string_lossy(), &root.to_string_lossy()),
            custom.to_string_lossy()
        );

        // Relative configured paths resolve against the application folder.
        assert_eq!(
            resolve_executable("custom/wcc_lite.exe", &root.to_string_lossy()),
            custom.to_string_lossy()
        );

        // No configuration with no bundled tool yields an empty path.
        assert_eq!(
            resolve_executable("", &root.join("empty").to_string_lossy()),
            ""
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn setting_paths_stay_inside_the_application_folder() {
        let root = unique_root("settings");
        let tool = root.join("Tools").join("W3Bundle").join("W3Bundle.exe");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::write(&tool, b"MZ").unwrap();

        assert_eq!(
            setting_path(&tool.to_string_lossy(), &root.to_string_lossy()),
            format!("Tools/W3Bundle/W3Bundle.exe")
        );

        // Paths outside the folder stay absolute.
        let outside = unique_root("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let external = outside.join("wcc_lite.exe");
        std::fs::write(&external, b"MZ").unwrap();
        assert_eq!(
            setting_path(&external.to_string_lossy(), &root.to_string_lossy()),
            external.to_string_lossy()
        );

        assert_eq!(setting_path("", &root.to_string_lossy()), "");

        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn tool_arguments_append_the_agreement_only_for_wcc_lite() {
        assert!(is_w3_bundle("C:\\tools\\w3bundle.EXE"));
        assert!(!is_w3_bundle("C:\\tools\\wcc_lite.exe"));

        let arguments = vec!["pack".to_owned(), "-dir=x".to_owned()];
        assert_eq!(
            tool_arguments("W3Bundle.exe", &arguments),
            vec!["pack".to_owned(), "-dir=x".to_owned()]
        );
        assert_eq!(
            tool_arguments("wcc_lite.exe", &arguments),
            vec![
                "pack".to_owned(),
                "-dir=x".to_owned(),
                "-agreetoterms".to_owned()
            ]
        );
    }

    #[test]
    fn installation_validation_enforces_names_and_terms() {
        let root = unique_root("validate");

        // Missing file.
        let error = try_validate_installation(
            &root.join("gone").join("wcc_lite.exe").to_string_lossy(),
            &root.to_string_lossy(),
        )
        .unwrap_err();
        assert!(error.contains("Select W3Bundle.exe"));

        // Wrong file name.
        let wrong = root.join("weird.exe");
        std::fs::write(&wrong, b"MZ").unwrap();
        let error = try_validate_installation(&wrong.to_string_lossy(), &root.to_string_lossy())
            .unwrap_err();
        assert!(error.contains("must be named W3Bundle.exe or wcc_lite.exe"));

        // wcc_lite without the terms file.
        let wcc = root.join("wcc_lite.exe");
        std::fs::write(&wcc, b"MZ").unwrap();
        let error =
            try_validate_installation(&wcc.to_string_lossy(), &root.to_string_lossy()).unwrap_err();
        assert!(error.contains("wcc_eula.rtf"));

        // With the terms file beside it the installation validates.
        std::fs::write(root.join("wcc_eula.rtf"), b"terms").unwrap();
        assert!(try_validate_installation(&wcc.to_string_lossy(), &root.to_string_lossy()).is_ok());

        // W3Bundle needs no terms file.
        let bundle = root.join("W3Bundle.exe");
        std::fs::write(&bundle, b"MZ").unwrap();
        assert!(
            try_validate_installation(&bundle.to_string_lossy(), &root.to_string_lossy()).is_ok()
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn run_reports_validation_and_tool_failures() {
        let root = unique_root("run");
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            terms_shown: RefCell::new(Vec::new()),
            accept: std::cell::Cell::new(true),
        };
        let settings = StubSettings {
            values: [(
                W_CC_LITE_PATH_KEY.to_owned(),
                root.join("gone")
                    .join("wcc_lite.exe")
                    .to_string_lossy()
                    .into_owned(),
            )]
            .into_iter()
            .collect(),
        };
        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = run(
            &[],
            "The pack failed.",
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |_request| unreachable!("no run without a valid installation"),
        );
        assert_eq!(code, 1);
        assert!(prompts
            .errors
            .borrow()
            .last()
            .is_some_and(|error| error.contains("Configure W3Bundle.exe")));

        // A failing tool run reports the last output lines.
        let wcc = root.join("wcc_lite.exe");
        std::fs::write(&wcc, b"MZ").unwrap();
        std::fs::write(root.join("wcc_eula.rtf"), b"terms").unwrap();
        let settings = StubSettings {
            values: [(
                W_CC_LITE_PATH_KEY.to_owned(),
                wcc.to_string_lossy().into_owned(),
            )]
            .into_iter()
            .collect(),
        };
        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = run(
            &["pack".to_owned()],
            "The pack failed.",
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |request| {
                assert!(request
                    .arguments
                    .last()
                    .is_some_and(|argument| argument == "-agreetoterms"));
                Ok(fake_result(request, 1, "error one\nerror two\n"))
            },
        );
        assert_eq!(code, 1);
        assert!(
            prompts
                .errors
                .borrow()
                .last()
                .is_some_and(|error| error.contains("error one") || error.contains("error two")),
            "{:?}",
            prompts.errors.borrow().last()
        );

        // A successful run with a WCC failure marker is still a failure.
        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = run(
            &["pack".to_owned()],
            "The pack failed.",
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |request| Ok(fake_result(request, 0, "WCC OPERATION FAILED\n")),
        );
        assert_eq!(code, 1);

        // A clean run succeeds.
        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = run(
            &["pack".to_owned()],
            "The pack failed.",
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |request| Ok(fake_result(request, 0, "done\n")),
        );
        assert_eq!(code, 0);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pack_bundle_checks_the_content_directory_and_output() {
        let root = unique_root("pack");
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            terms_shown: RefCell::new(Vec::new()),
            accept: std::cell::Cell::new(true),
        };
        let settings = StubSettings {
            values: [(
                W_CC_LITE_PATH_KEY.to_owned(),
                root.join("Tools")
                    .join("W3Bundle")
                    .join("W3Bundle.exe")
                    .to_string_lossy()
                    .into_owned(),
            )]
            .into_iter()
            .collect(),
        };
        std::fs::create_dir_all(root.join("Tools").join("W3Bundle")).unwrap();
        std::fs::write(
            root.join("Tools").join("W3Bundle").join("W3Bundle.exe"),
            b"MZ",
        )
        .unwrap();

        // A missing content directory fails before running anything.
        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = pack_bundle(
            &root.join("nope").to_string_lossy(),
            &root.join("out").to_string_lossy(),
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |_request| unreachable!("no run without a content directory"),
        );
        assert_eq!(code, 1);
        assert!(prompts
            .errors
            .borrow()
            .last()
            .is_some_and(|error| error.contains("Can't find content directory")));

        // A successful pack writes the bundle through the runner; an empty
        // output is treated as a failure.
        std::fs::create_dir_all(root.join("content")).unwrap();
        std::fs::write(root.join("content").join("a.xml"), b"<x/>").unwrap();
        let output = root.join("out");
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(output.join("blob0.bundle"), b"stale").unwrap();
        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = pack_bundle(
            &root.join("content").to_string_lossy(),
            &output.to_string_lossy(),
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |request| {
                assert!(request
                    .arguments
                    .iter()
                    .any(|argument| argument.starts_with("-dir=")));
                assert!(request
                    .arguments
                    .iter()
                    .any(|argument| argument.starts_with("-outdir=")));
                // W3Bundle gets no agreement argument.
                assert!(request
                    .arguments
                    .last()
                    .is_some_and(|argument| argument.starts_with("-outdir=")));
                Ok(fake_result(request, 0, "packed\n"))
            },
        );
        assert_eq!(code, 1, "the runner did not create a bundle");
        assert!(
            !output.join("blob0.bundle").exists(),
            "stale output was deleted"
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn generate_metadata_requires_a_nonempty_store() {
        let root = unique_root("metadata");
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            terms_shown: RefCell::new(Vec::new()),
            accept: std::cell::Cell::new(true),
        };
        let settings = StubSettings {
            values: [(
                W_CC_LITE_PATH_KEY.to_owned(),
                root.join("Tools")
                    .join("W3Bundle")
                    .join("W3Bundle.exe")
                    .to_string_lossy()
                    .into_owned(),
            )]
            .into_iter()
            .collect(),
        };
        std::fs::create_dir_all(root.join("Tools").join("W3Bundle")).unwrap();
        std::fs::write(
            root.join("Tools").join("W3Bundle").join("W3Bundle.exe"),
            b"MZ",
        )
        .unwrap();
        let bundle_dir = root.join("bundle");
        std::fs::create_dir_all(&bundle_dir).unwrap();
        std::fs::write(bundle_dir.join("metadata.store"), b"old").unwrap();

        let mut show_error = prompts.show_error();
        let mut confirm_terms = prompts.confirm_terms();
        let mut holder = WccPrompts {
            show_error: &mut show_error,
            confirm_terms: &mut confirm_terms,
        };
        let code = generate_metadata(
            &bundle_dir.to_string_lossy(),
            &root.to_string_lossy(),
            &settings,
            &mut holder,
            &mut |request| {
                assert!(request
                    .arguments
                    .iter()
                    .any(|argument| argument.starts_with("-path=")));
                Ok(fake_result(request, 0, "ok\n"))
            },
        );
        assert_eq!(code, 1, "the runner did not create metadata.store");
        assert!(
            !bundle_dir.join("metadata.store").exists(),
            "stale store was deleted"
        );
        assert!(prompts
            .errors
            .borrow()
            .last()
            .is_some_and(|error| error.contains("metadata.store")));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn consent_is_tied_to_the_wcc_and_terms_hashes() {
        let root = unique_root("consent");
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let wcc = root.join("wcc_lite.exe");
        std::fs::write(&wcc, b"wcc-bytes").unwrap();
        std::fs::write(root.join("wcc_eula.rtf"), b"terms-v1").unwrap();
        let consent = data.join("consent.json");

        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            terms_shown: RefCell::new(Vec::new()),
            accept: std::cell::Cell::new(true),
        };

        // No consent yet: the terms dialog is shown once and acceptance is saved.
        {
            let mut show_error = prompts.show_error();
            let mut confirm_terms = prompts.confirm_terms();
            let mut holder = WccPrompts {
                show_error: &mut show_error,
                confirm_terms: &mut confirm_terms,
            };
            assert!(ensure_accepted_at(
                &wcc.to_string_lossy(),
                &consent,
                &mut holder
            ));
        }
        assert_eq!(prompts.terms_shown.borrow().len(), 1);
        assert!(has_matching_consent(
            &consent,
            &hash_file(&wcc).unwrap(),
            &hash_file(&root.join("wcc_eula.rtf")).unwrap()
        )
        .unwrap());

        // Matching consent short-circuits without showing the dialog again.
        {
            let mut show_error = prompts.show_error();
            let mut confirm_terms = prompts.confirm_terms();
            let mut holder = WccPrompts {
                show_error: &mut show_error,
                confirm_terms: &mut confirm_terms,
            };
            assert!(ensure_accepted_at(
                &wcc.to_string_lossy(),
                &consent,
                &mut holder
            ));
        }
        assert_eq!(prompts.terms_shown.borrow().len(), 1);

        // Changed terms ask again.
        std::fs::write(root.join("wcc_eula.rtf"), b"terms-v2").unwrap();
        {
            let mut show_error = prompts.show_error();
            let mut confirm_terms = prompts.confirm_terms();
            let mut holder = WccPrompts {
                show_error: &mut show_error,
                confirm_terms: &mut confirm_terms,
            };
            assert!(ensure_accepted_at(
                &wcc.to_string_lossy(),
                &consent,
                &mut holder
            ));
        }
        assert_eq!(prompts.terms_shown.borrow().len(), 2);

        // Refusing the terms fails the operation.
        prompts.accept.set(false);
        std::fs::write(root.join("wcc_eula.rtf"), b"terms-v3").unwrap();
        {
            let mut show_error = prompts.show_error();
            let mut confirm_terms = prompts.confirm_terms();
            let mut holder = WccPrompts {
                show_error: &mut show_error,
                confirm_terms: &mut confirm_terms,
            };
            assert!(!ensure_accepted_at(
                &wcc.to_string_lossy(),
                &consent,
                &mut holder
            ));
        }

        // A missing terms file fails with the C# message.
        std::fs::remove_file(root.join("wcc_eula.rtf")).unwrap();
        prompts.accept.set(true);
        {
            let mut show_error = prompts.show_error();
            let mut confirm_terms = prompts.confirm_terms();
            let mut holder = WccPrompts {
                show_error: &mut show_error,
                confirm_terms: &mut confirm_terms,
            };
            assert!(!ensure_accepted_at(
                &wcc.to_string_lossy(),
                &consent,
                &mut holder
            ));
        }
        assert!(prompts
            .errors
            .borrow()
            .last()
            .is_some_and(|error| error.contains("terms file is missing")));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn consent_documents_round_trip_and_reject_mismatches() {
        let root = unique_root("roundtrip");
        let path = root.join("consent.json");

        save_consent(&path, "AAAA", "BBBB").unwrap();
        assert!(has_matching_consent(&path, "aaaa", "bbbb").unwrap());
        assert!(!has_matching_consent(&path, "AAAA", "CCCC").unwrap());
        assert!(!has_matching_consent(&root.join("missing.json"), "AAAA", "BBBB").unwrap());

        // A tampered document fails to parse as a consent record.
        std::fs::write(&path, "not json").unwrap();
        assert!(has_matching_consent(&path, "AAAA", "BBBB").is_err());

        std::fs::remove_dir_all(&root).unwrap();
    }
}
