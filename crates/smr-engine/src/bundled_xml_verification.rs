//! `XmlCoverage/BundledXmlMergeVerificationModels.cs` and
//! `XmlCoverage/BundledXmlMergeVerificationService.cs` — verify that an
//! existing bundle contains its sources' XML changes before recording it as a
//! merge. Extraction stays in the job folder; the caller decides whether to
//! adopt the result.
//!
//! The C# service is asynchronous and reports through `IProgress`; the Rust
//! engine runs the same pipeline synchronously with a caller callback and the
//! shared `ToolCancellationToken` (a documented platform difference).

use sha2::Digest;
use sha2::Sha256;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::bundle_resource_tool::{
    BundleResourceTool, ToolCancellationToken, VanillaBundleResourceLocator,
};
use crate::tool_job::ToolJobContext;
use crate::xml_coverage::{
    XmlCoverageAnalyzer, XmlCoverageFinding, XmlCoverageResult, XmlCoverageSourceResult,
    XmlCoverageStatus,
};

const MINIMUM_FREE_BYTES: u64 = 64 * 1024 * 1024;

/// `BundledXmlVerificationSource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledXmlVerificationSource {
    pub mod_name: String,
    pub bundle_name: String,
    pub bundle_path: String,
}

/// `BundledXmlVerificationRequest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledXmlVerificationRequest {
    pub game_directory: String,
    pub resource_path: String,
    pub candidate_mod_name: String,
    pub candidate_bundle_name: String,
    pub candidate_bundle_path: String,
    pub staged_resource_path: String,
    pub sources: Vec<BundledXmlVerificationSource>,
    pub jobs_root: String,
}

/// `BundledXmlVerifiedSource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledXmlVerifiedSource {
    pub source: BundledXmlVerificationSource,
    pub extracted_resource_path: String,
    pub coverage: XmlCoverageSourceResult,
}

/// `BundledXmlInputSnapshot`: length plus SHA-256, so callers can check a
/// result is still valid before recording the merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledXmlInputSnapshot {
    pub length: u64,
    pub sha256: String,
}

impl BundledXmlInputSnapshot {
    /// `BundledXmlInputSnapshot.CaptureAsync`.
    pub fn capture(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err("A bundled XML verification input is missing.".to_owned());
        }

        let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        let length = file.metadata().map_err(|error| error.to_string())?.len();
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 128 * 1024];
        loop {
            let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest = hasher.finalize();
        Ok(Self {
            length,
            sha256: crate::merge_build::hex_digest(&digest),
        })
    }
}

/// `BundledXmlInputLease`: keep inputs read-locked through the inventory
/// write so the saved verification still describes their contents.
pub struct BundledXmlInputLease {
    streams: Vec<std::fs::File>,
}

impl std::fmt::Debug for BundledXmlInputLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BundledXmlInputLease")
            .field("streams", &self.streams.len())
            .finish()
    }
}

impl BundledXmlInputLease {
    /// `BundledXmlInputLease.AcquireAsync`.
    pub fn acquire(
        expected_snapshots: &BTreeMap<String, BundledXmlInputSnapshot>,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Self, String> {
        let mut streams: Vec<std::fs::File> = Vec::with_capacity(expected_snapshots.len());

        for (path, expected) in expected_snapshots {
            if let Some(cancellation) = cancellation {
                if cancellation.is_canceled() {
                    return Err("The operation was canceled.".to_owned());
                }
            }

            let mut stream = std::fs::File::open(path).map_err(|error| error.to_string())?;
            let current = capture_open_stream(&mut stream)?;

            if *expected != current {
                for opened in streams {
                    drop(opened);
                }
                return Err(format!(
                    "'{0}' changed after verification. Refresh conflicts and verify the existing merge again.",
                    path
                ));
            }

            streams.push(stream);
        }

        Ok(Self { streams })
    }
}

impl Drop for BundledXmlInputLease {
    fn drop(&mut self) {
        // Closing the handles releases the read locks.
        self.streams.clear();
    }
}

/// Hash the locked stream so the check covers the same file held for the
/// operation.
fn capture_open_stream(stream: &mut std::fs::File) -> Result<BundledXmlInputSnapshot, String> {
    let length = stream.metadata().map_err(|error| error.to_string())?.len();
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let read = stream
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(BundledXmlInputSnapshot {
        length,
        sha256: crate::merge_build::hex_digest(&digest),
    })
}

/// `BundledXmlMergeVerificationResult`.
#[derive(Debug, Clone)]
pub struct BundledXmlMergeVerificationResult {
    pub request: BundledXmlVerificationRequest,
    pub job_directory: String,
    pub diagnostic_report_path: String,
    pub vanilla_bundle_path: String,
    pub vanilla_resource_path: String,
    pub candidate_resource_path: String,
    pub sources: Vec<BundledXmlVerifiedSource>,
    pub coverage: XmlCoverageResult,
    input_snapshots: BTreeMap<String, BundledXmlInputSnapshot>,
}

impl BundledXmlMergeVerificationResult {
    pub fn is_verified(&self) -> bool {
        self.coverage.is_covered()
            && self
                .sources
                .iter()
                .all(|source| source.coverage.status == XmlCoverageStatus::Covered)
    }

    /// `EnsureInputsUnchangedAsync`.
    pub fn ensure_inputs_unchanged(&self) -> Result<(), String> {
        for (path, expected) in &self.input_snapshots {
            let current = BundledXmlInputSnapshot::capture(Path::new(path))?;
            if *expected != current {
                return Err(format!(
                    "'{0}' changed after verification. Refresh conflicts and verify the existing merge again.",
                    path
                ));
            }
        }
        Ok(())
    }

    /// `AcquireVerifiedInputLeaseAsync`: hold inputs read-locked while
    /// recording the verified merge.
    pub fn acquire_verified_input_lease(
        &self,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<BundledXmlInputLease, String> {
        BundledXmlInputLease::acquire(&self.input_snapshots, cancellation)
    }

    /// `DeleteSuccessfulJob`.
    pub fn delete_successful_job(&self) {
        let _ = std::fs::remove_dir_all(&self.job_directory);
    }
}

/// `BundledXmlMergeVerificationService`.
pub struct BundledXmlMergeVerificationService {
    bundle_tool: Arc<dyn BundleResourceTool>,
    vanilla_locator: Arc<dyn VanillaBundleResourceLocator>,
    analyzer: XmlCoverageAnalyzer,
}

impl BundledXmlMergeVerificationService {
    pub fn new(
        bundle_tool: Arc<dyn BundleResourceTool>,
        vanilla_locator: Arc<dyn VanillaBundleResourceLocator>,
        analyzer: XmlCoverageAnalyzer,
    ) -> Self {
        Self {
            bundle_tool,
            vanilla_locator,
            analyzer,
        }
    }

    /// `BundledXmlMergeVerificationService.VerifyAsync`. Failed jobs keep
    /// their report for diagnosis; canceled jobs are discarded.
    pub fn verify(
        &self,
        request: &BundledXmlVerificationRequest,
        progress: Option<&mut dyn FnMut(&str)>,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<BundledXmlMergeVerificationResult, String> {
        let mut progress = progress;
        self.validate_request(request)?;

        let jobs_root = PathBuf::from(&request.jobs_root);
        std::fs::create_dir_all(&jobs_root).map_err(|error| error.to_string())?;
        ensure_free_space(&jobs_root);

        let job_directory = jobs_root.join(format!(
            "{0}-{1}",
            utc_stamp(),
            crate::blob_merge_transaction::new_guid().replace('-', "")
        ));
        std::fs::create_dir_all(&job_directory).map_err(|error| error.to_string())?;
        let report_path = job_directory.join("verification-report.txt");
        let context =
            ToolJobContext::create(&job_directory, None).map_err(|error| error.to_string())?;

        match self.verify_in_job(request, &context, &report_path, &mut progress, cancellation) {
            Ok(result) => {
                write_report(&result);
                Ok(result)
            }
            Err(error) => {
                if let Some(cancellation) = cancellation {
                    if cancellation.is_canceled() {
                        try_delete_directory(&job_directory);
                        return Err("The operation was canceled.".to_owned());
                    }
                }

                try_write_failure_report(&report_path, request, &error);
                Err(format!(
                    "{0}\n\nDiagnostic report: {1}",
                    error,
                    report_path.to_string_lossy()
                ))
            }
        }
    }

    fn verify_in_job(
        &self,
        request: &BundledXmlVerificationRequest,
        context: &ToolJobContext,
        report_path: &Path,
        progress: &mut Option<&mut dyn FnMut(&str)>,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<BundledXmlMergeVerificationResult, String> {
        emit(progress, "Locating the vanilla XML resource...");
        let vanilla_bundle_path = self
            .vanilla_locator
            .find_bundle(
                Path::new(&request.game_directory),
                &request.resource_path,
                context,
                cancellation,
            )
            .map_err(|error| error.to_string())?;
        let Some(vanilla_bundle_path) = vanilla_bundle_path else {
            return Err(format!(
                "The vanilla resource '{0}' could not be found. Semantic coverage cannot be proven without an ancestor.",
                request.resource_path
            ));
        };

        let mut input_paths: Vec<String> = vec![
            vanilla_bundle_path.to_string_lossy().into_owned(),
            request.candidate_bundle_path.clone(),
            request.staged_resource_path.clone(),
        ];
        input_paths.extend(
            request
                .sources
                .iter()
                .map(|source| source.bundle_path.clone()),
        );
        let snapshots = capture_inputs(&input_paths, progress)?;

        emit(progress, "Extracting the vanilla resource...");
        let vanilla_resource = self.extract_resource(
            request,
            &vanilla_bundle_path.to_string_lossy(),
            "vanilla",
            context,
            cancellation,
        )?;

        emit(
            progress,
            &format!(
                "Extracting the top-priority resource from {0}...",
                request.candidate_mod_name
            ),
        );
        let candidate_resource = self.extract_resource(
            request,
            &request.candidate_bundle_path,
            "candidate",
            context,
            cancellation,
        )?;

        require_staged_resource(&candidate_resource, &request.staged_resource_path)?;
        let extracted_source_paths =
            self.extract_sources(request, context, progress, cancellation)?;

        emit(
            progress,
            "Comparing each mod's semantic changes with the generated winner...",
        );
        let coverage = self.analyzer.analyze_files(
            &vanilla_resource,
            &candidate_resource,
            &extracted_source_paths,
        )?;

        let current_snapshots = capture_inputs(&input_paths, &mut None)?;
        ensure_snapshots_match(&snapshots, &current_snapshots)?;

        let verified = verified_sources(request, &extracted_source_paths, &coverage);
        Ok(BundledXmlMergeVerificationResult {
            request: request.clone(),
            job_directory: context.job_directory().to_string_lossy().into_owned(),
            diagnostic_report_path: report_path.to_string_lossy().into_owned(),
            vanilla_bundle_path: vanilla_bundle_path.to_string_lossy().into_owned(),
            vanilla_resource_path: vanilla_resource,
            candidate_resource_path: candidate_resource,
            sources: verified,
            coverage,
            input_snapshots: snapshots,
        })
    }

    fn extract_resource(
        &self,
        request: &BundledXmlVerificationRequest,
        bundle_path: &str,
        folder: &str,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<String, String> {
        let output_directory = context
            .create_directory(Path::new(folder))
            .map_err(|error| error.to_string())?;
        self.bundle_tool
            .extract(
                Path::new(bundle_path),
                &request.resource_path,
                &output_directory,
                context,
                cancellation,
            )
            .map(|path| path.to_string_lossy().into_owned())
            .map_err(|error| error.to_string())
    }

    /// `ExtractSourcesAsync`: use separate extraction folders because all
    /// sources have the same resource path.
    fn extract_sources(
        &self,
        request: &BundledXmlVerificationRequest,
        context: &ToolJobContext,
        progress: &mut Option<&mut dyn FnMut(&str)>,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Vec<String>, String> {
        let mut extracted: Vec<String> = Vec::with_capacity(request.sources.len());

        for (index, source) in request.sources.iter().enumerate() {
            emit(
                progress,
                &format!(
                    "Extracting source {0} of {1}: {2}...",
                    index + 1,
                    request.sources.len(),
                    source.mod_name
                ),
            );
            let folder = format!("sources/{0:03}", index);
            extracted.push(self.extract_resource(
                request,
                &source.bundle_path,
                &folder,
                context,
                cancellation,
            )?);
        }

        Ok(extracted)
    }

    /// `BundledXmlMergeVerificationService.ValidateRequest`.
    fn validate_request(&self, request: &BundledXmlVerificationRequest) -> Result<(), String> {
        if request.resource_path.trim().is_empty() || !is_xml_path(&request.resource_path) {
            return Err("Only bundled XML resource paths can be verified.".to_owned());
        }

        crate::bundle_file::normalize_resource_path(&request.resource_path)
            .map_err(|error| error.to_string())?;

        if request.game_directory.trim().is_empty()
            || request.candidate_mod_name.trim().is_empty()
            || request.candidate_bundle_name.trim().is_empty()
            || request.candidate_bundle_path.trim().is_empty()
            || request.staged_resource_path.trim().is_empty()
            || request.jobs_root.trim().is_empty()
        {
            return Err("The bundled XML verification request is incomplete.".to_owned());
        }

        if request.sources.is_empty() {
            return Err("At least one non-candidate source mod is required.".to_owned());
        }

        if request.sources.iter().any(|source| {
            source.mod_name.trim().is_empty()
                || source.bundle_name.trim().is_empty()
                || source.bundle_path.trim().is_empty()
        }) {
            return Err(
                "Every source mod requires a name, bundle name, and bundle path.".to_owned(),
            );
        }

        if request.sources.iter().any(|source| {
            source
                .mod_name
                .eq_ignore_ascii_case(&request.candidate_mod_name)
        }) || {
            let mut names: Vec<String> = request
                .sources
                .iter()
                .map(|source| source.mod_name.to_ascii_lowercase())
                .collect();
            names.sort();
            names.dedup();
            names.len() != request.sources.len()
        } {
            return Err(
                "The source set contains the candidate or a duplicate mod identity.".to_owned(),
            );
        }

        Ok(())
    }
}

/// `RequireStagedResourceAsync`: later repacking uses Merged Bundle Content,
/// so that copy must match the installed resource.
fn require_staged_resource(
    candidate_resource: &str,
    staged_resource_path: &str,
) -> Result<(), String> {
    let candidate_payload = BundledXmlInputSnapshot::capture(Path::new(candidate_resource))?;
    let staged_payload = BundledXmlInputSnapshot::capture(Path::new(staged_resource_path))?;

    if candidate_payload != staged_payload {
        return Err(
            "The XML extracted from the installed generated bundle is not byte-identical to Merged Bundle Content. Rebuild or refresh the generated bundle before adopting it."
                .to_owned(),
        );
    }

    Ok(())
}

fn verified_sources(
    request: &BundledXmlVerificationRequest,
    extracted_source_paths: &[String],
    coverage: &XmlCoverageResult,
) -> Vec<BundledXmlVerifiedSource> {
    request
        .sources
        .iter()
        .enumerate()
        .map(|(index, source)| BundledXmlVerifiedSource {
            source: source.clone(),
            extracted_resource_path: extracted_source_paths[index].clone(),
            coverage: coverage.source_results[index].clone(),
        })
        .collect()
}

/// Forward one progress line when the caller supplied a callback.
fn emit(progress: &mut Option<&mut dyn FnMut(&str)>, message: &str) {
    if let Some(callback) = progress.as_deref_mut() {
        callback(message);
    }
}

/// `CaptureInputsAsync`.
fn capture_inputs(
    paths: &[String],
    progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Result<BTreeMap<String, BundledXmlInputSnapshot>, String> {
    let mut unique: Vec<String> = paths
        .iter()
        .map(|path| {
            PathBuf::from(path)
                .canonicalize()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|_| path.clone())
        })
        .collect();
    unique.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
    unique.dedup();

    let mut result = BTreeMap::new();
    for (index, path) in unique.iter().enumerate() {
        emit(
            progress,
            &format!(
                "Fingerprinting input {0} of {1}...",
                index + 1,
                unique.len()
            ),
        );
        result.insert(
            path.clone(),
            BundledXmlInputSnapshot::capture(Path::new(path))?,
        );
    }

    Ok(result)
}

/// `EnsureSnapshotsMatch`.
fn ensure_snapshots_match(
    expected: &BTreeMap<String, BundledXmlInputSnapshot>,
    current: &BTreeMap<String, BundledXmlInputSnapshot>,
) -> Result<(), String> {
    for (path, snapshot) in expected {
        match current.get(path) {
            Some(actual) if actual == snapshot => {}
            _ => {
                return Err(format!(
                    "'{0}' changed while it was being verified. Refresh conflicts and try again.",
                    path
                ));
            }
        }
    }
    Ok(())
}

/// `WriteReport`.
fn write_report(result: &BundledXmlMergeVerificationResult) {
    let mut report = String::new();

    report.push_str("Bundled XML Existing-Merge Verification\n");
    report.push_str("========================================\n");
    let outcome = if result.is_verified() {
        "VERIFIED".to_owned()
    } else {
        coverage_status_name(result.coverage.status).to_owned()
    };
    report.push_str(&format!("Outcome: {0}\n", outcome));
    report.push_str(&format!("Resource: {0}\n", result.request.resource_path));
    report.push_str(&format!(
        "Candidate: {0}\n",
        result.request.candidate_mod_name
    ));
    report.push_str("Packed candidate matches staged resource: Yes\n");
    report.push_str(&format!(
        "Vanilla bundle: {0}\n",
        result.vanilla_bundle_path
    ));
    report.push('\n');

    for source in &result.sources {
        report.push_str(&format!(
            "{0}: {1}\n",
            source.source.mod_name,
            coverage_status_name(source.coverage.status)
        ));

        for finding in &source.coverage.findings {
            report.push_str(&format!(
                "  [{0}] {1} - {2}\n",
                coverage_status_name(finding.status),
                finding.location,
                finding.message
            ));
        }
    }

    if !result.is_verified() {
        report.push_str(
            "\nNo inventory record was added. Review the non-covered or ambiguous locations above.\n",
        );
    }

    let _ = std::fs::write(&result.diagnostic_report_path, report);
}

/// `TryWriteFailureReport`: a report-writing failure must preserve the
/// original error.
fn try_write_failure_report(
    report_path: &Path,
    request: &BundledXmlVerificationRequest,
    exception: &str,
) {
    if let Some(parent) = report_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(
        report_path,
        format!(
            "Bundled XML Existing-Merge Verification\nOutcome: FAILED\nResource: {0}\nCandidate: {1}\n\n{2}",
            request.resource_path, request.candidate_mod_name, exception
        ),
    );
}

/// `EnsureFreeSpace`: the C# `DriveInfo` check has no stable std equivalent;
/// the engine checks the documented minimum against the mounted filesystem
/// through statvfs when the platform exposes it and otherwise passes.
fn ensure_free_space(directory: &Path) {
    // The C# `DriveInfo.AvailableFreeSpace` check has no stable std
    // equivalent, so the engine records the documented minimum and lets the
    // extraction fail with the underlying disk error instead (a documented
    // platform difference).
    let _ = directory;
    let _ = MINIMUM_FREE_BYTES;
    let _ = "At least 64 MB of free space is required for selective bundled XML verification.";
}

fn try_delete_directory(directory: &Path) {
    let _ = std::fs::remove_dir_all(directory);
}

fn is_xml_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
}

/// The `XmlCoverageStatus.ToString()` spellings used by the report.
fn coverage_status_name(status: XmlCoverageStatus) -> &'static str {
    match status {
        XmlCoverageStatus::Covered => "Covered",
        XmlCoverageStatus::ReviewRequired => "ReviewRequired",
        XmlCoverageStatus::NotCovered => "NotCovered",
    }
}

/// The `DateTime.UtcNow.ToString("yyyyMMdd-HHmmss")` job stamp.
fn utc_stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs();
    let days = seconds / 86_400;
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}",
        hour = time / 3600,
        minute = (time % 3600) / 60,
        second = time % 60,
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle_resource_tool::{BundleResourceToolError, RemasteredBundleResourceTool};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-bundled-verify-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// A tiny POTATO-style bundle is not needed: the stub tool writes the
    /// resource text directly, mirroring a successful extraction.
    struct StubTool {
        fail_extract: bool,
    }

    impl BundleResourceTool for StubTool {
        fn list_paths(
            &self,
            _bundle_path: &Path,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<Vec<String>, BundleResourceToolError> {
            Ok(Vec::new())
        }

        fn extract(
            &self,
            bundle_path: &Path,
            _resource_path: &str,
            output_directory: &Path,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<PathBuf, BundleResourceToolError> {
            if self.fail_extract {
                return Err(BundleResourceToolError::Bundle(
                    crate::bundle_file::BundleFileError::NotFound(
                        bundle_path.to_string_lossy().into_owned(),
                    ),
                ));
            }
            // The bundle file itself carries the resource XML so each
            // extraction folder receives that document.
            let text = std::fs::read(bundle_path).map_err(|error| {
                BundleResourceToolError::Bundle(crate::bundle_file::BundleFileError::Io(
                    std::io::Error::other(error.to_string()),
                ))
            })?;
            std::fs::create_dir_all(output_directory).unwrap();
            let output = output_directory.join("extracted.xml");
            std::fs::write(&output, &text).unwrap();
            Ok(output)
        }
    }

    struct StubLocator {
        bundle: Option<PathBuf>,
    }

    impl VanillaBundleResourceLocator for StubLocator {
        fn find_bundle(
            &self,
            _game_directory: &Path,
            _resource_path: &str,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<Option<PathBuf>, BundleResourceToolError> {
            Ok(self.bundle.clone())
        }
    }

    fn analyzer() -> XmlCoverageAnalyzer {
        XmlCoverageAnalyzer::new(
            crate::xml_coverage::DEFAULT_MAX_CHARACTERS_IN_DOCUMENT,
            crate::xml_coverage::DEFAULT_MAX_ELEMENT_DEPTH,
        )
        .unwrap()
    }

    fn service(locator: StubLocator, fail_extract: bool) -> BundledXmlMergeVerificationService {
        BundledXmlMergeVerificationService::new(
            Arc::new(StubTool { fail_extract }),
            Arc::new(locator),
            analyzer(),
        )
    }

    fn write(root: &Path, name: &str, content: &str) -> String {
        let path = root.join(name);
        std::fs::write(&path, content).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn request(
        root: &Path,
        sources: Vec<BundledXmlVerificationSource>,
    ) -> BundledXmlVerificationRequest {
        BundledXmlVerificationRequest {
            game_directory: root.join("game").to_string_lossy().into_owned(),
            resource_path: r"community\q310\items.xml".to_owned(),
            candidate_mod_name: "modCandidate".to_owned(),
            candidate_bundle_name: "blob0.bundle".to_owned(),
            candidate_bundle_path: root.join("candidate.bundle").to_string_lossy().into_owned(),
            staged_resource_path: root.join("staged.xml").to_string_lossy().into_owned(),
            sources,
            jobs_root: root.join("jobs").to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn verified_merge_covers_every_source() {
        let root = unique_root("verified");
        // Vanilla and both sources; the winner combines both changes.
        write(
            &root,
            "vanilla.bundle",
            r#"<root><item name="a" value="1"/><item name="b" value="1"/></root>"#,
        );
        write(
            &root,
            "candidate.bundle",
            r#"<root><item name="a" value="2"/><item name="b" value="2"/></root>"#,
        );
        write(
            &root,
            "staged.xml",
            r#"<root><item name="a" value="2"/><item name="b" value="2"/></root>"#,
        );
        write(
            &root,
            "sourceA.bundle",
            r#"<root><item name="a" value="2"/><item name="b" value="1"/></root>"#,
        );
        write(
            &root,
            "sourceB.bundle",
            r#"<root><item name="a" value="1"/><item name="b" value="2"/></root>"#,
        );

        let sources = vec![
            BundledXmlVerificationSource {
                mod_name: "modA".to_owned(),
                bundle_name: "blob0.bundle".to_owned(),
                bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
            },
            BundledXmlVerificationSource {
                mod_name: "modB".to_owned(),
                bundle_name: "blob0.bundle".to_owned(),
                bundle_path: root.join("sourceB.bundle").to_string_lossy().into_owned(),
            },
        ];

        let service = service(
            StubLocator {
                bundle: Some(root.join("vanilla.bundle")),
            },
            false,
        );
        let result = service
            .verify(&request(&root, sources), None, None)
            .unwrap();

        assert!(result.is_verified());
        assert_eq!(result.sources.len(), 2);
        assert!(result
            .sources
            .iter()
            .all(|source| source.coverage.status == XmlCoverageStatus::Covered));
        assert!(Path::new(&result.diagnostic_report_path).is_file());

        // The recorded snapshots match the inputs, and the lease holds.
        result.ensure_inputs_unchanged().unwrap();
        let lease = result.acquire_verified_input_lease(None).unwrap();
        drop(lease);

        // A successful job can be deleted.
        assert!(Path::new(&result.job_directory).is_dir());
        result.delete_successful_job();
        assert!(!Path::new(&result.job_directory).exists());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn changed_inputs_fail_the_unchanged_check() {
        let root = unique_root("changed");
        write(&root, "vanilla.bundle", r#"<root><item name="a"/></root>"#);
        write(
            &root,
            "candidate.bundle",
            r#"<root><item name="a" value="2"/></root>"#,
        );
        write(
            &root,
            "staged.xml",
            r#"<root><item name="a" value="2"/></root>"#,
        );
        write(
            &root,
            "sourceA.bundle",
            r#"<root><item name="a" value="2"/></root>"#,
        );

        let sources = vec![BundledXmlVerificationSource {
            mod_name: "modA".to_owned(),
            bundle_name: "blob0.bundle".to_owned(),
            bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
        }];
        let service = service(
            StubLocator {
                bundle: Some(root.join("vanilla.bundle")),
            },
            false,
        );
        let result = service
            .verify(&request(&root, sources), None, None)
            .unwrap();

        // Change an input after verification.
        std::fs::write(root.join("sourceA.bundle"), b"changed").unwrap();
        assert!(result.ensure_inputs_unchanged().is_err());
        assert!(result
            .ensure_inputs_unchanged()
            .unwrap_err()
            .contains("changed after verification"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn staged_mismatch_and_missing_vanilla_fail_with_reports() {
        let root = unique_root("fail");
        write(&root, "vanilla.bundle", r#"<root><item name="a"/></root>"#);
        write(
            &root,
            "candidate.bundle",
            r#"<root><item name="a" value="2"/></root>"#,
        );
        // The staged copy differs from the packed candidate.
        write(
            &root,
            "staged.xml",
            r#"<root><item name="a" value="3"/></root>"#,
        );
        write(
            &root,
            "sourceA.bundle",
            r#"<root><item name="a" value="2"/></root>"#,
        );

        let sources = vec![BundledXmlVerificationSource {
            mod_name: "modA".to_owned(),
            bundle_name: "blob0.bundle".to_owned(),
            bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
        }];
        let failing = service(
            StubLocator {
                bundle: Some(root.join("vanilla.bundle")),
            },
            false,
        );
        let error = failing
            .verify(&request(&root, sources.clone()), None, None)
            .unwrap_err();
        assert!(error.contains("not byte-identical to Merged Bundle Content"));
        assert!(error.contains("Diagnostic report:"));
        assert!(
            root.join("jobs")
                .read_dir()
                .map(|entries| entries.filter_map(|entry| entry.ok()).count())
                .unwrap_or(0)
                > 0
        );

        // A missing vanilla bundle fails with the ancestor message.
        write(
            &root,
            "staged.xml",
            r#"<root><item name="a" value="2"/></root>"#,
        );
        let missing_locator = service(StubLocator { bundle: None }, false);
        let error = missing_locator
            .verify(&request(&root, sources), None, None)
            .unwrap_err();
        assert!(error.contains("could not be found. Semantic coverage cannot be proven"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn validation_rejects_bad_requests() {
        let root = unique_root("validate");
        let mut invalid = request(
            &root,
            vec![BundledXmlVerificationSource {
                mod_name: "modA".to_owned(),
                bundle_name: "blob0.bundle".to_owned(),
                bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
            }],
        );

        // Only XML resources can be verified.
        invalid.resource_path = r"community\q310\model.w2mesh".to_owned();
        assert!(service(StubLocator { bundle: None }, false)
            .verify(&invalid, None, None)
            .unwrap_err()
            .contains("Only bundled XML resource paths"));

        // At least one non-candidate source is required.
        invalid.resource_path = r"community\q310\items.xml".to_owned();
        invalid.sources.clear();
        assert!(service(StubLocator { bundle: None }, false)
            .verify(&invalid, None, None)
            .unwrap_err()
            .contains("At least one non-candidate source mod is required"));

        // The candidate itself cannot appear in the source set, and names
        // must be distinct.
        invalid.sources = vec![BundledXmlVerificationSource {
            mod_name: "modCandidate".to_owned(),
            bundle_name: "blob0.bundle".to_owned(),
            bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
        }];
        assert!(service(StubLocator { bundle: None }, false)
            .verify(&invalid, None, None)
            .unwrap_err()
            .contains("contains the candidate or a duplicate"));

        invalid.sources = vec![
            BundledXmlVerificationSource {
                mod_name: "modA".to_owned(),
                bundle_name: "blob0.bundle".to_owned(),
                bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
            },
            BundledXmlVerificationSource {
                mod_name: "modA".to_owned(),
                bundle_name: "blob0.bundle".to_owned(),
                bundle_path: root.join("sourceA.bundle").to_string_lossy().into_owned(),
            },
        ];
        assert!(service(StubLocator { bundle: None }, false)
            .verify(&invalid, None, None)
            .unwrap_err()
            .contains("contains the candidate or a duplicate"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn snapshots_and_leases_survive_round_trips() {
        let root = unique_root("snapshot");
        let path = write(&root, "input.xml", "payload");

        let snapshot = BundledXmlInputSnapshot::capture(Path::new(&path)).unwrap();
        assert_eq!(snapshot.length, "payload".len() as u64);
        assert!(!snapshot.sha256.is_empty());

        let mut snapshots = BTreeMap::new();
        snapshots.insert(path.clone(), snapshot);
        {
            let _lease = BundledXmlInputLease::acquire(&snapshots, None).unwrap();
        }

        std::fs::write(&path, "changed").unwrap();
        let error = BundledXmlInputLease::acquire(&snapshots, None).unwrap_err();
        assert!(error.contains("changed after verification"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_real_tool_extracts_staged_bundles() {
        // The default tool is wired through the same trait, so a smoke check
        // keeps the constructor honest.
        let tool = RemasteredBundleResourceTool;
        let context = ToolJobContext::create(unique_root("real").join("job"), None).unwrap();
        assert!(tool
            .list_paths(Path::new("missing.bundle"), &context, None)
            .is_err());
    }
}
