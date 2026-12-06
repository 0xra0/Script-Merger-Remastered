//! Bundle listing cache and bounded parallel scan coordination.
//!
//! This module ports `FileIndex/BundleListingCache.cs` and
//! `FileIndex/BundleScanCoordinator.cs`. POTATO70 bundles are fingerprinted
//! from their header and resource table; unknown bundle formats fall back to
//! a complete SHA-256 so cached listings are never reused across changed
//! inputs or listing-tool versions.

use crate::bundle_file::{read_index_from, BundleFileError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const CACHE_SCHEMA_VERSION: i32 = 4;
const POTATO_HEADER_SIZE: u64 = 32;
const NATIVE_TOOL_FINGERPRINT: &str = "SCRIPT-MERGER-REMASTERED-BUNDLE-304-320-V3";
const CACHE_FOLDER_NAME: &str = "Bundle Index Cache";
const HASH_BUFFER_SIZE: usize = 64 * 1024;
static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

/// Errors from reading or updating the bundle listing cache.
#[derive(Debug)]
pub enum BundleListingCacheError {
    Io(io::Error),
    Bundle(BundleFileError),
    InvalidArgument(String),
    InvalidData(String),
    ListingFailed(String),
}

impl fmt::Display for BundleListingCacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Bundle(error) => write!(formatter, "{error}"),
            Self::InvalidArgument(message)
            | Self::InvalidData(message)
            | Self::ListingFailed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for BundleListingCacheError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Bundle(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for BundleListingCacheError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<BundleFileError> for BundleListingCacheError {
    fn from(error: BundleFileError) -> Self {
        Self::Bundle(error)
    }
}

/// The result of a listing lookup, including the cache provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleListingCacheResult {
    pub paths: Vec<String>,
    pub cache_hit: bool,
    pub bundle_sha256: String,
}

/// Reuse a bundle listing while the bundle identity and listing tool remain
/// unchanged. Cache read/write failures are misses or best-effort writes, not
/// reasons to reject a successful listing.
pub struct BundleListingCache {
    cache_directory: PathBuf,
    tool_fingerprint: String,
    cache_key_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl fmt::Debug for BundleListingCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BundleListingCache")
            .field("cache_directory", &self.cache_directory)
            .field("tool_fingerprint", &self.tool_fingerprint)
            .finish_non_exhaustive()
    }
}

impl BundleListingCache {
    pub const CURRENT_SCHEMA_VERSION: i32 = CACHE_SCHEMA_VERSION;

    /// Create a cache using the built-in POTATO70 reader fingerprint.
    pub fn new(cache_directory: impl AsRef<Path>) -> Result<Self, BundleListingCacheError> {
        let cache_directory = cache_directory.as_ref();
        if cache_directory.as_os_str().is_empty()
            || cache_directory.to_string_lossy().trim().is_empty()
        {
            return Err(BundleListingCacheError::InvalidArgument(
                "A bundle cache directory is required.".to_owned(),
            ));
        }

        Ok(Self {
            cache_directory: absolute_lexical_path(cache_directory)?,
            tool_fingerprint: NATIVE_TOOL_FINGERPRINT.to_owned(),
            cache_key_locks: Mutex::new(HashMap::new()),
        })
    }

    /// Create a cache whose identity also includes two external listing-tool
    /// files, matching the C# executable/companion constructor.
    pub fn with_tool_files(
        cache_directory: impl AsRef<Path>,
        executable_path: impl AsRef<Path>,
        companion_path: impl AsRef<Path>,
    ) -> Result<Self, BundleListingCacheError> {
        let mut cache = Self::new(cache_directory)?;
        let executable_hash = sha256_file(&absolute_lexical_path(executable_path.as_ref())?)?;
        let companion_hash = sha256_file(&absolute_lexical_path(companion_path.as_ref())?)?;
        cache.tool_fingerprint =
            composite_hash(&[NATIVE_TOOL_FINGERPRINT, &executable_hash, &companion_hash]);
        Ok(cache)
    }

    /// Resolve the default application cache directory below the supplied
    /// executable/base directory.
    pub fn default_cache_directory(application_base: impl AsRef<Path>) -> PathBuf {
        application_base
            .as_ref()
            .join("Data")
            .join(CACHE_FOLDER_NAME)
    }

    pub fn cache_directory(&self) -> &Path {
        &self.cache_directory
    }

    /// Return the cached or freshly listed paths. A valid POTATO70 index is
    /// read natively and does not invoke `listing_factory`.
    pub fn get_or_create<F, E>(
        &self,
        bundle_path: impl AsRef<Path>,
        listing_factory: F,
    ) -> Result<BundleListingCacheResult, BundleListingCacheError>
    where
        F: Fn(&Path) -> Result<Vec<String>, E>,
        E: fmt::Display,
    {
        let bundle_path = bundle_path.as_ref();
        if bundle_path.as_os_str().is_empty() || bundle_path.to_string_lossy().trim().is_empty() {
            return Err(BundleListingCacheError::InvalidArgument(
                "A bundle path is required.".to_owned(),
            ));
        }

        let full_bundle_path = absolute_lexical_path(bundle_path)?;
        let mut stream = File::open(&full_bundle_path)?;
        let bundle_length = stream.metadata()?.len();
        let identity = inspect_listing_identity(&mut stream, &full_bundle_path)?;
        let bundle_sha256 = identity.fingerprint;
        let schema_text = CACHE_SCHEMA_VERSION.to_string();
        let length_text = bundle_length.to_string();
        let cache_key = composite_hash(&[
            &schema_text,
            &length_text,
            &bundle_sha256,
            &self.tool_fingerprint,
        ]);
        let cache_path = self.cache_directory.join(format!("{cache_key}.json"));
        let key_lock = {
            let mut locks = self
                .cache_key_locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            locks
                .entry(cache_key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = key_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if let Some(paths) = self.try_read(&cache_path, bundle_length, &bundle_sha256) {
            return Ok(BundleListingCacheResult {
                paths,
                cache_hit: true,
                bundle_sha256,
            });
        }

        let paths = match identity.native_paths {
            Some(paths) => paths,
            None => listing_factory(&full_bundle_path)
                .map_err(|error| BundleListingCacheError::ListingFailed(error.to_string()))?,
        };
        validate_paths(&paths)?;

        let entry = BundleListingCacheEntry {
            schema_version: CACHE_SCHEMA_VERSION,
            bundle_length,
            bundle_sha256: bundle_sha256.clone(),
            tool_fingerprint: self.tool_fingerprint.clone(),
            paths_sha256: compute_paths_sha256(&paths),
            paths: Some(paths.clone()),
        };
        self.try_write_atomically(&cache_path, &entry);

        Ok(BundleListingCacheResult {
            paths,
            cache_hit: false,
            bundle_sha256,
        })
    }

    fn try_read(
        &self,
        cache_path: &Path,
        expected_length: u64,
        expected_bundle_sha256: &str,
    ) -> Option<Vec<String>> {
        if !cache_path.is_file() {
            return None;
        }

        let entry = match fs::read(cache_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<BundleListingCacheEntry>(&bytes).ok())
        {
            Some(entry) => entry,
            None => {
                delete_invalid_entry(cache_path);
                return None;
            }
        };

        let Some(paths) = entry.paths else {
            delete_invalid_entry(cache_path);
            return None;
        };

        if entry.schema_version != CACHE_SCHEMA_VERSION
            || entry.bundle_length != expected_length
            || entry.bundle_sha256 != expected_bundle_sha256
            || entry.tool_fingerprint != self.tool_fingerprint
            || validate_paths(&paths).is_err()
            || entry.paths_sha256 != compute_paths_sha256(&paths)
        {
            delete_invalid_entry(cache_path);
            return None;
        }

        Some(paths)
    }

    // Cache persistence is an optimization. A failed write means the next
    // scan lists the bundle again, matching the C# failure boundary.
    fn try_write_atomically(&self, cache_path: &Path, entry: &BundleListingCacheEntry) {
        let Ok(bytes) = serde_json::to_vec(entry) else {
            return;
        };
        if fs::create_dir_all(&self.cache_directory).is_err() {
            return;
        }

        let temporary_path = unique_sibling(cache_path, ".tmp");
        let write_result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            replace_file(&temporary_path, cache_path)
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&temporary_path);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BundleListingCacheEntry {
    #[serde(default)]
    schema_version: i32,
    #[serde(default)]
    bundle_length: u64,
    #[serde(default)]
    bundle_sha256: String,
    #[serde(default)]
    tool_fingerprint: String,
    #[serde(default)]
    paths_sha256: String,
    #[serde(default)]
    paths: Option<Vec<String>>,
}

struct BundleListingIdentity {
    fingerprint: String,
    native_paths: Option<Vec<String>>,
}

fn inspect_listing_identity(
    stream: &mut File,
    description: &Path,
) -> Result<BundleListingIdentity, BundleListingCacheError> {
    let stream_length = stream.metadata()?.len();
    stream.seek(SeekFrom::Start(0))?;

    if stream_length >= POTATO_HEADER_SIZE {
        let mut header = [0u8; POTATO_HEADER_SIZE as usize];
        stream.read_exact(&mut header)?;
        if &header[..8] == b"POTATO70" {
            let table_size = u32::from_le_bytes(header[16..20].try_into().expect("fixed header"));
            let table_end = POTATO_HEADER_SIZE + u64::from(table_size);
            if table_size > 0 && table_end <= stream_length {
                let description_text = description.to_string_lossy();
                let entries = read_index_from(stream, description_text.as_ref())?;
                let native_paths = entries.into_iter().map(|entry| entry.path).collect();
                let mut hasher = Sha256::new();
                hasher.update(header);
                stream.seek(SeekFrom::Start(POTATO_HEADER_SIZE))?;
                hash_exact_bytes(stream, &mut hasher, u64::from(table_size))?;
                return Ok(BundleListingIdentity {
                    fingerprint: hex_upper(&hasher.finalize()),
                    native_paths: Some(native_paths),
                });
            }
        }
    }

    stream.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; HASH_BUFFER_SIZE];
    loop {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Ok(BundleListingIdentity {
        fingerprint: hex_upper(&hasher.finalize()),
        native_paths: None,
    })
}

fn hash_exact_bytes<R: Read>(
    reader: &mut R,
    hasher: &mut Sha256,
    mut remaining: u64,
) -> io::Result<()> {
    let mut buffer = [0u8; HASH_BUFFER_SIZE];
    while remaining > 0 {
        let requested = usize::try_from(remaining.min(buffer.len() as u64)).unwrap_or(buffer.len());
        reader.read_exact(&mut buffer[..requested])?;
        hasher.update(&buffer[..requested]);
        remaining -= requested as u64;
    }
    Ok(())
}

fn validate_paths(paths: &[String]) -> Result<(), BundleListingCacheError> {
    if paths.iter().any(|path| path.trim().is_empty()) {
        return Err(BundleListingCacheError::InvalidData(
            "The cached bundle listing contains an empty resource path.".to_owned(),
        ));
    }
    Ok(())
}

fn compute_paths_sha256(paths: &[String]) -> String {
    let mut hasher = Sha256::new();
    for path in paths {
        let bytes = path.as_bytes();
        hasher.update((bytes.len() as u32).to_le_bytes());
        hasher.update(bytes);
    }
    hex_upper(&hasher.finalize())
}

fn composite_hash(values: &[&str]) -> String {
    let joined = values.join("\n");
    hex_upper(&Sha256::digest(joined.as_bytes()))
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; HASH_BUFFER_SIZE];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_upper(&hasher.finalize()))
}

fn hex_upper(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0F) as usize] as char);
    }
    output
}

fn delete_invalid_entry(path: &Path) {
    let _ = fs::remove_file(path);
}

fn unique_sibling(path: &Path, suffix: &str) -> PathBuf {
    let id = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "bundle-cache".to_owned());
    path.with_file_name(format!("{name}.{}.{}{suffix}", std::process::id(), id))
}

fn replace_file(temporary_path: &Path, destination: &Path) -> io::Result<()> {
    match fs::symlink_metadata(destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return fs::rename(temporary_path, destination);
        }
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Bundle listing cache destination is not a regular file.",
            ));
        }
        Ok(_) => {}
    }

    // `rename` replaces an existing file atomically on Unix but not on
    // Windows. Move the old cache aside first, then restore it if installing
    // the new cache fails.
    let backup_path = unique_sibling(destination, ".bak");
    fs::rename(destination, &backup_path)?;
    match fs::rename(temporary_path, destination) {
        Ok(()) => {
            let _ = fs::remove_file(backup_path);
            Ok(())
        }
        Err(error) => {
            let _ = fs::rename(&backup_path, destination);
            Err(error)
        }
    }
}

fn absolute_lexical_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    Ok(normalized)
}

/// One bundle requested by a mod scan. `order` is the stable index assigned by
/// the caller; results are returned in request-list order, as in C#.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleScanRequest {
    pub order: i32,
    pub mod_name: String,
    pub bundle_path: String,
}

/// The completed listing for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleScanResult {
    pub request: BundleScanRequest,
    pub paths: Vec<String>,
    pub cache_hit: bool,
    pub bundle_sha256: String,
}

/// Errors from a parallel bundle scan. The first error in request order is
/// returned after all active workers have stopped.
#[derive(Debug)]
pub enum BundleScanError {
    InvalidWorkerCount,
    MissingBundle(PathBuf),
    Cache(BundleListingCacheError),
    Listing {
        bundle_path: PathBuf,
        message: String,
    },
    WorkerPanicked,
}

impl fmt::Display for BundleScanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkerCount => {
                formatter.write_str("The bundle scan worker count must be at least one.")
            }
            Self::MissingBundle(path) => write!(
                formatter,
                "A bundle disappeared during conflict scanning: {}",
                path.display()
            ),
            Self::Cache(error) => write!(formatter, "{error}"),
            Self::Listing {
                bundle_path,
                message,
            } => {
                write!(
                    formatter,
                    "Unable to list bundle '{}': {message}",
                    bundle_path.display()
                )
            }
            Self::WorkerPanicked => formatter.write_str("A bundle scan worker panicked."),
        }
    }
}

impl std::error::Error for BundleScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cache(error) => Some(error),
            _ => None,
        }
    }
}

impl From<BundleListingCacheError> for BundleScanError {
    fn from(error: BundleListingCacheError) -> Self {
        Self::Cache(error)
    }
}

/// Read bundle listings concurrently while preserving the caller's order.
pub struct BundleScanCoordinator {
    cache: Option<Arc<BundleListingCache>>,
    worker_count: usize,
}

impl fmt::Debug for BundleScanCoordinator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BundleScanCoordinator")
            .field("has_cache", &self.cache.is_some())
            .field("worker_count", &self.worker_count)
            .finish()
    }
}

impl BundleScanCoordinator {
    pub const DEFAULT_WORKER_COUNT: usize = 4;

    pub fn new(cache: Option<Arc<BundleListingCache>>) -> Self {
        Self {
            cache,
            worker_count: Self::DEFAULT_WORKER_COUNT,
        }
    }

    pub fn with_worker_count(
        cache: Option<Arc<BundleListingCache>>,
        worker_count: usize,
    ) -> Result<Self, BundleScanError> {
        if worker_count < 1 {
            return Err(BundleScanError::InvalidWorkerCount);
        }
        Ok(Self {
            cache,
            worker_count,
        })
    }

    /// Scan all requested bundles. The optional progress callback is invoked
    /// from worker threads and may therefore be called concurrently.
    pub fn scan<F, E>(
        &self,
        requests: &[BundleScanRequest],
        listing_factory: F,
        progress: Option<&(dyn Fn(usize, &BundleScanRequest) + Sync)>,
    ) -> Result<Vec<BundleScanResult>, BundleScanError>
    where
        F: Fn(&Path) -> Result<Vec<String>, E> + Sync,
        E: fmt::Display,
    {
        if requests.is_empty() {
            return Ok(Vec::new());
        }

        let next_index = AtomicUsize::new(0);
        let completed = AtomicUsize::new(0);
        let slots = Mutex::new(
            (0..requests.len())
                .map(|_| None)
                .collect::<Vec<Option<Result<BundleScanResult, BundleScanError>>>>(),
        );
        let worker_count = self.worker_count.min(requests.len());

        let worker_panicked = thread::scope(|scope| {
            let mut handles = Vec::with_capacity(worker_count);
            for _ in 0..worker_count {
                let slots = &slots;
                let next_index = &next_index;
                let completed = &completed;
                let cache = &self.cache;
                let listing_factory = &listing_factory;
                let progress = progress;
                handles.push(scope.spawn(move || loop {
                    let index = next_index.fetch_add(1, Ordering::Relaxed);
                    if index >= requests.len() {
                        break;
                    }

                    let request = &requests[index];
                    let bundle_path = PathBuf::from(&request.bundle_path);
                    let result = if !bundle_path.is_file() {
                        Err(BundleScanError::MissingBundle(bundle_path.clone()))
                    } else if let Some(cache) = cache {
                        cache
                            .get_or_create(&bundle_path, |path| {
                                listing_factory(path).map_err(|error| error.to_string())
                            })
                            .map(|listing| BundleScanResult {
                                request: request.clone(),
                                paths: listing.paths,
                                cache_hit: listing.cache_hit,
                                bundle_sha256: listing.bundle_sha256,
                            })
                            .map_err(BundleScanError::from)
                    } else {
                        listing_factory(&bundle_path)
                            .map(|paths| BundleScanResult {
                                request: request.clone(),
                                paths,
                                cache_hit: false,
                                bundle_sha256: String::new(),
                            })
                            .map_err(|error| BundleScanError::Listing {
                                bundle_path: bundle_path.clone(),
                                message: error.to_string(),
                            })
                    };

                    let succeeded = result.is_ok();
                    if let Ok(mut results) = slots.lock() {
                        results[index] = Some(result);
                    } else {
                        break;
                    }

                    if succeeded {
                        let completed_count = completed.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Some(progress) = progress {
                            progress(completed_count, request);
                        }
                    }
                }));
            }

            let mut panicked = false;
            for handle in handles {
                panicked |= handle.join().is_err();
            }
            panicked
        });

        if worker_panicked {
            return Err(BundleScanError::WorkerPanicked);
        }

        let results = slots
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut ordered = Vec::with_capacity(requests.len());
        for slot in results {
            match slot {
                Some(Ok(result)) => ordered.push(result),
                Some(Err(error)) => return Err(error),
                None => return Err(BundleScanError::WorkerPanicked),
            }
        }
        Ok(ordered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temporary_directory(label: &str) -> PathBuf {
        let id = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "smr-bundle-scan-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_bundle(path: &Path, resource_name: &str) {
        let mut bytes = vec![0u8; 32 + 304 + 4];
        bytes[..8].copy_from_slice(b"POTATO70");
        bytes[16..20].copy_from_slice(&304u32.to_le_bytes());
        let name = resource_name.as_bytes();
        bytes[32..32 + name.len()].copy_from_slice(name);
        bytes[32 + 272..32 + 280].copy_from_slice(&336i64.to_le_bytes());
        bytes[32 + 280..32 + 284].copy_from_slice(&4i32.to_le_bytes());
        bytes[32 + 284..32 + 288].copy_from_slice(&4i32.to_le_bytes());
        bytes[32 + 292..32 + 296].copy_from_slice(&0u32.to_le_bytes());
        bytes[336..340].copy_from_slice(b"data");
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn native_potato_listing_is_cached_without_calling_the_factory() {
        let root = temporary_directory("native-cache");
        let bundle = root.join("base.bundle");
        write_bundle(&bundle, "scripts\\player.ws");
        let cache = BundleListingCache::new(root.join("cache")).unwrap();
        let factory_calls = AtomicUsize::new(0);

        let first = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                factory_calls.fetch_add(1, Ordering::Relaxed);
                Ok(vec!["wrong.ws".to_owned()])
            })
            .unwrap();
        let second = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                factory_calls.fetch_add(1, Ordering::Relaxed);
                Ok(vec!["wrong.ws".to_owned()])
            })
            .unwrap();

        assert_eq!(first.paths, vec!["scripts\\player.ws"]);
        assert!(!first.cache_hit);
        assert!(second.cache_hit);
        assert_eq!(first.bundle_sha256, second.bundle_sha256);
        assert_eq!(factory_calls.load(Ordering::Relaxed), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_bundle_formats_use_the_listing_factory_and_full_file_hash() {
        let root = temporary_directory("fallback-cache");
        let bundle = root.join("legacy.bundle");
        fs::write(&bundle, b"legacy bundle bytes").unwrap();
        let cache = BundleListingCache::new(root.join("cache")).unwrap();
        let calls = AtomicUsize::new(0);

        let first = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(vec!["scripts\\legacy.ws".to_owned()])
            })
            .unwrap();
        let second = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(vec!["wrong.ws".to_owned()])
            })
            .unwrap();

        assert_eq!(first.paths, vec!["scripts\\legacy.ws"]);
        assert!(!first.cache_hit);
        assert!(second.cache_hit);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(first.bundle_sha256, second.bundle_sha256);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_cache_entries_are_rebuilt() {
        let root = temporary_directory("corrupt-cache");
        let bundle = root.join("base.bundle");
        write_bundle(&bundle, "scripts\\player.ws");
        let cache = BundleListingCache::new(root.join("cache")).unwrap();
        let first = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                Ok(Vec::new())
            })
            .unwrap();
        let cache_file = fs::read_dir(cache.cache_directory())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        fs::write(&cache_file, b"not-json").unwrap();

        let second = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                Ok(Vec::new())
            })
            .unwrap();
        assert!(!second.cache_hit);
        assert_eq!(first.paths, second.paths);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn changed_bundle_table_produces_a_new_cache_identity() {
        let root = temporary_directory("changed-cache");
        let bundle = root.join("base.bundle");
        write_bundle(&bundle, "scripts\\before.ws");
        let cache = BundleListingCache::new(root.join("cache")).unwrap();
        let first = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                Ok(Vec::new())
            })
            .unwrap();
        write_bundle(&bundle, "scripts\\after.ws");
        let second = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                Ok(Vec::new())
            })
            .unwrap();

        assert!(!second.cache_hit);
        assert_ne!(first.bundle_sha256, second.bundle_sha256);
        assert_eq!(second.paths, vec!["scripts\\after.ws"]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn external_tool_fingerprint_invalidates_fallback_listings() {
        let root = temporary_directory("tool-fingerprint");
        let bundle = root.join("legacy.bundle");
        let executable = root.join("listing-tool.exe");
        let companion = root.join("listing-tool.dll");
        fs::write(&bundle, b"legacy bundle").unwrap();
        fs::write(&executable, b"tool version one").unwrap();
        fs::write(&companion, b"companion").unwrap();
        let cache =
            BundleListingCache::with_tool_files(root.join("cache"), &executable, &companion)
                .unwrap();
        let first = cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                Ok(vec!["scripts\\legacy.ws".to_owned()])
            })
            .unwrap();
        fs::write(&executable, b"tool version two").unwrap();
        let changed_cache =
            BundleListingCache::with_tool_files(root.join("cache"), &executable, &companion)
                .unwrap();
        let second = changed_cache
            .get_or_create(&bundle, |_| -> Result<Vec<String>, String> {
                Ok(vec!["scripts\\legacy.ws".to_owned()])
            })
            .unwrap();

        assert!(!first.cache_hit);
        assert!(!second.cache_hit);
        assert_eq!(first.bundle_sha256, second.bundle_sha256);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parallel_scans_share_a_fallback_cache_miss() {
        let root = temporary_directory("shared-cache-miss");
        let bundle = root.join("legacy.bundle");
        fs::write(&bundle, b"legacy bundle").unwrap();
        let cache = Arc::new(BundleListingCache::new(root.join("cache")).unwrap());
        let coordinator = BundleScanCoordinator::with_worker_count(Some(cache), 2).unwrap();
        let requests = (0..2)
            .map(|order| BundleScanRequest {
                order,
                mod_name: format!("mod-{order}"),
                bundle_path: bundle.to_string_lossy().into_owned(),
            })
            .collect::<Vec<_>>();
        let factory_calls = AtomicUsize::new(0);
        let results = coordinator
            .scan(
                &requests,
                |_| -> Result<Vec<String>, String> {
                    factory_calls.fetch_add(1, Ordering::Relaxed);
                    Ok(vec!["scripts\\legacy.ws".to_owned()])
                },
                None,
            )
            .unwrap();

        assert_eq!(factory_calls.load(Ordering::Relaxed), 1);
        assert_eq!(results.len(), 2);
        assert_eq!(results.iter().filter(|result| result.cache_hit).count(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scanner_returns_results_in_request_order_and_reports_progress() {
        let root = temporary_directory("scan-order");
        let first_bundle = root.join("first.bundle");
        let second_bundle = root.join("second.bundle");
        write_bundle(&first_bundle, "scripts\\first.ws");
        write_bundle(&second_bundle, "scripts\\second.ws");
        let coordinator = BundleScanCoordinator::with_worker_count(None, 2).unwrap();
        let requests = vec![
            BundleScanRequest {
                order: 9,
                mod_name: "first".to_owned(),
                bundle_path: first_bundle.to_string_lossy().into_owned(),
            },
            BundleScanRequest {
                order: 3,
                mod_name: "second".to_owned(),
                bundle_path: second_bundle.to_string_lossy().into_owned(),
            },
        ];
        let progress_count = AtomicUsize::new(0);
        let results = coordinator
            .scan(
                &requests,
                |path| crate::bundle_file::list_paths(path).map_err(|error| error.to_string()),
                Some(&|_, _| {
                    progress_count.fetch_add(1, Ordering::Relaxed);
                }),
            )
            .unwrap();

        assert_eq!(results[0].request.order, 9);
        assert_eq!(results[1].request.order, 3);
        assert_eq!(results[0].paths, vec!["scripts\\first.ws"]);
        assert_eq!(results[1].paths, vec!["scripts\\second.ws"]);
        assert_eq!(progress_count.load(Ordering::Relaxed), 2);
        assert!(results.iter().all(|result| !result.cache_hit));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scanner_rejects_missing_bundles_and_zero_workers() {
        let root = temporary_directory("scan-errors");
        let request = BundleScanRequest {
            order: 0,
            mod_name: "missing".to_owned(),
            bundle_path: root.join("missing.bundle").to_string_lossy().into_owned(),
        };
        let coordinator = BundleScanCoordinator::new(None);
        let result = coordinator.scan(
            &[request],
            |_| -> Result<Vec<String>, String> { Ok(Vec::new()) },
            None,
        );
        assert!(matches!(result, Err(BundleScanError::MissingBundle(_))));
        assert!(matches!(
            BundleScanCoordinator::with_worker_count(None, 0),
            Err(BundleScanError::InvalidWorkerCount)
        ));
        let _ = fs::remove_dir_all(root);
    }
}
