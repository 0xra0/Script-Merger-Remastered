//! Native bundle-resource tool contracts and adapter.
//!
//! This ports `Tools/BundleResourceContracts.cs` and the native
//! `RemasteredBundleResourceTool` adapter. The vanilla bundle locator remains
//! an interface until `VanillaBundleIndex` is ported.

use crate::bundle_file::{self, BundleFileError};
use crate::tool_job::{ToolJobContext, ToolJobContextError};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct ToolCancellationToken {
    canceled: Arc<AtomicBool>,
}

impl ToolCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
    }

    pub fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Acquire)
    }
}

#[derive(Debug)]
pub enum BundleResourceToolError {
    Bundle(BundleFileError),
    JobContext(ToolJobContextError),
    Canceled,
}

impl fmt::Display for BundleResourceToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundle(error) => write!(formatter, "{error}"),
            Self::JobContext(error) => write!(formatter, "{error}"),
            Self::Canceled => formatter.write_str("The bundle resource operation was canceled."),
        }
    }
}

impl std::error::Error for BundleResourceToolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bundle(error) => Some(error),
            Self::JobContext(error) => Some(error),
            Self::Canceled => None,
        }
    }
}

impl From<BundleFileError> for BundleResourceToolError {
    fn from(error: BundleFileError) -> Self {
        Self::Bundle(error)
    }
}

impl From<ToolJobContextError> for BundleResourceToolError {
    fn from(error: ToolJobContextError) -> Self {
        Self::JobContext(error)
    }
}

/// Synchronous Rust equivalent of `IBundleResourceTool`. The C# methods wrap
/// synchronous file operations in completed tasks; the Rust engine uses
/// synchronous calls and delegates concurrency to its scan/job coordinators.
pub trait BundleResourceTool: Send + Sync {
    fn list_paths(
        &self,
        bundle_path: &Path,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Vec<String>, BundleResourceToolError>;

    fn extract(
        &self,
        bundle_path: &Path,
        resource_path: &str,
        output_directory: &Path,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<PathBuf, BundleResourceToolError>;
}

/// Synchronous Rust equivalent of `IVanillaBundleResourceLocator`.
pub trait VanillaBundleResourceLocator: Send + Sync {
    fn find_bundle(
        &self,
        game_directory: &Path,
        resource_path: &str,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Option<PathBuf>, BundleResourceToolError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RemasteredBundleResourceTool;

impl BundleResourceTool for RemasteredBundleResourceTool {
    fn list_paths(
        &self,
        bundle_path: &Path,
        _context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Vec<String>, BundleResourceToolError> {
        check_cancellation(cancellation)?;
        Ok(bundle_file::list_paths(bundle_path)?)
    }

    fn extract(
        &self,
        bundle_path: &Path,
        resource_path: &str,
        output_directory: &Path,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<PathBuf, BundleResourceToolError> {
        check_cancellation(cancellation)?;
        let output_directory = context.ensure_path_inside_job(output_directory)?;
        Ok(bundle_file::extract_resource(
            bundle_path,
            resource_path,
            output_directory,
        )?)
    }
}

fn check_cancellation(
    cancellation: Option<&ToolCancellationToken>,
) -> Result<(), BundleResourceToolError> {
    if cancellation.is_some_and(ToolCancellationToken::is_canceled) {
        return Err(BundleResourceToolError::Canceled);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "smr-bundle-tool-{label}-{}-{id}",
            std::process::id()
        ))
    }

    fn write_bundle(path: &Path, resource_path: &str, content: &[u8]) {
        let record_size = 304usize;
        let mut bytes = vec![0u8; 32 + record_size];
        bytes[..8].copy_from_slice(b"POTATO70");
        bytes[16..20].copy_from_slice(&(record_size as u32).to_le_bytes());
        let offset = bytes.len() as u64;
        let record = &mut bytes[32..32 + record_size];
        record[..resource_path.len()].copy_from_slice(resource_path.as_bytes());
        record[272..280].copy_from_slice(&offset.to_le_bytes());
        record[280..284].copy_from_slice(&(content.len() as u32).to_le_bytes());
        record[284..288].copy_from_slice(&(content.len() as u32).to_le_bytes());
        record[292..296].copy_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(content);
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn native_adapter_lists_and_extracts_into_job_owned_output() {
        let root = temp_root("extract");
        fs::create_dir_all(&root).unwrap();
        let context = ToolJobContext::create(root.join("job"), None).unwrap();
        let bundle = root.join("sample.bundle");
        write_bundle(&bundle, "content\\items.xml", b"<items />");
        let output = context.create_directory("extract").unwrap();
        let tool = RemasteredBundleResourceTool;

        assert_eq!(
            tool.list_paths(&bundle, &context, None).unwrap(),
            vec!["content\\items.xml".to_owned()]
        );
        let extracted = tool
            .extract(&bundle, "content/items.xml", &output, &context, None)
            .unwrap();
        assert_eq!(fs::read(extracted).unwrap(), b"<items />");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn native_adapter_rejects_output_directory_outside_job() {
        let root = temp_root("outside");
        fs::create_dir_all(&root).unwrap();
        let context = ToolJobContext::create(root.join("job"), None).unwrap();
        let bundle = root.join("sample.bundle");
        write_bundle(&bundle, "content\\items.xml", b"data");
        let result = RemasteredBundleResourceTool.extract(
            &bundle,
            "content/items.xml",
            &root.join("outside"),
            &context,
            None,
        );
        assert!(matches!(
            result,
            Err(BundleResourceToolError::JobContext(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn native_adapter_checks_cancellation_before_io() {
        let root = temp_root("canceled");
        let context = ToolJobContext::create(&root, None).unwrap();
        let cancellation = ToolCancellationToken::new();
        cancellation.cancel();
        let result = RemasteredBundleResourceTool.list_paths(
            Path::new("missing.bundle"),
            &context,
            Some(&cancellation),
        );
        assert!(matches!(result, Err(BundleResourceToolError::Canceled)));
        let _ = fs::remove_dir_all(root);
    }
}
