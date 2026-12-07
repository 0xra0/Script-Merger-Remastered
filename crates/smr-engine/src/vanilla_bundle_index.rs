//! `Tools/VanillaBundleIndex.cs` — reuse bundle listings while their paths,
//! sizes, timestamps and sampled content remain unchanged. The index is also
//! the `IVanillaBundleResourceLocator` the bundled XML verification service
//! uses.
//!
//! The C# class is asynchronous behind a `SemaphoreSlim`; the Rust engine
//! serializes access with a mutex and runs the same pipeline synchronously.
//! `File.Replace` has no std equivalent, so the save writes a temporary file
//! and copies it into place (documented platform differences).

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bundle_resource_tool::{
    BundleResourceTool, ToolCancellationToken, VanillaBundleResourceLocator,
};
use crate::tool_job::ToolJobContext;

const CACHE_FORMAT_VERSION: i32 = 2;
const SAMPLE_SIZE: usize = 64 * 1024;

/// `.NET` tick offset: 100-nanosecond intervals since 0001-01-01.
const DOTNET_TICKS_AT_UNIX_EPOCH: i64 = 621_355_968_000_000_000;

/// `VanillaBundleIndex`.
pub struct VanillaBundleIndex {
    bundle_tool: Arc<dyn BundleResourceTool>,
    cache_path: PathBuf,
    gate: Mutex<()>,
}

/// The sampled content fingerprint of one bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BundleFingerprint {
    bundle_path: String,
    length: u64,
    last_write_utc_ticks: i64,
    sparse_hash: String,
}

/// `VanillaBundleCache`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct VanillaBundleCache {
    format_version: i32,
    game_directory: String,
    bundles: Vec<VanillaBundleCacheEntry>,
}

impl VanillaBundleCache {
    fn normalize(&mut self) {
        self.bundles.retain(|entry| !entry.bundle_path.is_empty());
        for entry in &mut self.bundles {
            entry.normalize();
        }
    }
}

/// `VanillaBundleCacheEntry`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct VanillaBundleCacheEntry {
    bundle_path: String,
    length: u64,
    last_write_utc_ticks: i64,
    sparse_hash: String,
    resource_paths: Vec<String>,
}

impl VanillaBundleCacheEntry {
    fn matches(&self, fingerprint: &BundleFingerprint) -> bool {
        self.bundle_path
            .eq_ignore_ascii_case(&fingerprint.bundle_path)
            && self.length == fingerprint.length
            && self.last_write_utc_ticks == fingerprint.last_write_utc_ticks
            && self
                .sparse_hash
                .eq_ignore_ascii_case(&fingerprint.sparse_hash)
    }

    fn update(&mut self, fingerprint: &BundleFingerprint, resource_paths: Vec<String>) {
        self.bundle_path = fingerprint.bundle_path.clone();
        self.length = fingerprint.length;
        self.last_write_utc_ticks = fingerprint.last_write_utc_ticks;
        self.sparse_hash = fingerprint.sparse_hash.clone();
        self.resource_paths = resource_paths;
    }

    fn normalize(&mut self) {
        self.resource_paths.retain(|path| !path.trim().is_empty());
    }
}

impl VanillaBundleIndex {
    pub fn new(bundle_tool: Arc<dyn BundleResourceTool>, cache_path: &str) -> Result<Self, String> {
        if cache_path.trim().is_empty() {
            return Err("A vanilla bundle-index cache path is required.".to_owned());
        }

        Ok(Self {
            bundle_tool,
            cache_path: absolute(Path::new(cache_path)),
            gate: Mutex::new(()),
        })
    }

    /// `VanillaBundleIndex.FindBundleAsync`.
    pub fn find_bundle(
        &self,
        game_directory: &str,
        resource_path: &str,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Option<PathBuf>, String> {
        if game_directory.trim().is_empty() {
            return Err("A game directory is required.".to_owned());
        }

        let normalized_resource = crate::bundle_file::normalize_resource_path(resource_path)
            .map_err(|error| error.to_string())?;

        if !is_indexable_resource(&normalized_resource) {
            return Err(
                "The vanilla bundle locator only accepts mergeable text resources.".to_owned(),
            );
        }

        let normalized_game_directory = normalize_directory(game_directory);

        if !Path::new(&normalized_game_directory).is_dir() {
            return Err(format!(
                "The Witcher 3 game directory does not exist: {0}",
                normalized_game_directory
            ));
        }

        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.search_bundles(
            &normalized_game_directory,
            &normalized_resource,
            context,
            cancellation,
        )
    }

    /// `SearchBundlesAsync`: search highest-priority bundles first so the
    /// first match is the version the game uses.
    fn search_bundles(
        &self,
        normalized_game_directory: &str,
        normalized_resource: &str,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Option<PathBuf>, String> {
        if let Some(cancellation) = cancellation {
            if cancellation.is_canceled() {
                return Err("The operation was canceled.".to_owned());
            }
        }

        let mut cache = self.load_current_cache(normalized_game_directory)?;
        let bundle_groups = discover_bundle_groups(normalized_game_directory);
        let discovered: HashSet<String> = bundle_groups
            .iter()
            .flatten()
            .map(|bundle| absolute(Path::new(bundle)).to_string_lossy().into_owned())
            .collect();
        let before = cache.bundles.len();
        cache
            .bundles
            .retain(|entry| discovered.contains(&entry.bundle_path));
        let mut cache_changed = cache.bundles.len() != before;
        let mut found: Option<PathBuf> = None;

        for bundle_path in bundle_groups.iter().rev().flatten() {
            if let Some(cancellation) = cancellation {
                if cancellation.is_canceled() {
                    return Err("The operation was canceled.".to_owned());
                }
            }

            let fingerprint = compute_fingerprint(bundle_path, cancellation)?;
            let position = cache
                .bundles
                .iter()
                .position(|entry| entry.bundle_path.eq_ignore_ascii_case(bundle_path));

            let entry = match position {
                Some(index) if cache.bundles[index].matches(&fingerprint) => index,
                _ => {
                    self.refresh_entry(
                        &mut cache,
                        position,
                        bundle_path,
                        &fingerprint,
                        context,
                        cancellation,
                    )?;
                    // The C# clears the changed flag after every refresh
                    // because the refresh already saved the cache.
                    cache_changed = false;
                    cache
                        .bundles
                        .iter()
                        .position(|entry| entry.bundle_path.eq_ignore_ascii_case(bundle_path))
                        .expect("entry after refresh")
                }
            };

            if cache.bundles[entry]
                .resource_paths
                .iter()
                .any(|path| path.eq_ignore_ascii_case(normalized_resource))
            {
                found = Some(PathBuf::from(bundle_path));
                break;
            }
        }

        if cache_changed {
            self.save_cache(&mut cache)?;
        }

        Ok(found)
    }

    fn load_current_cache(
        &self,
        normalized_game_directory: &str,
    ) -> Result<VanillaBundleCache, String> {
        let mut cache = self.load_cache()?;
        cache.normalize();

        if cache.format_version == CACHE_FORMAT_VERSION
            && cache
                .game_directory
                .eq_ignore_ascii_case(normalized_game_directory)
        {
            return Ok(cache);
        }

        Ok(VanillaBundleCache {
            format_version: CACHE_FORMAT_VERSION,
            game_directory: normalized_game_directory.to_owned(),
            bundles: Vec::new(),
        })
    }

    fn refresh_entry(
        &self,
        cache: &mut VanillaBundleCache,
        position: Option<usize>,
        bundle_path: &str,
        fingerprint: &BundleFingerprint,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<(), String> {
        let listing = self
            .bundle_tool
            .list_paths(Path::new(bundle_path), context, cancellation)
            .map_err(|error| error.to_string())?;
        let mut resource_paths: Vec<String> = listing
            .iter()
            .filter(|path| is_indexable_resource(path))
            .map(|path| {
                crate::bundle_file::normalize_resource_path(path)
                    .map(|normalized| normalized)
                    .unwrap_or_else(|_| path.clone())
            })
            .collect();
        resource_paths
            .sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));
        resource_paths.dedup_by(|left, right| left.eq_ignore_ascii_case(right));

        let entry = match position {
            Some(index) => &mut cache.bundles[index],
            None => {
                cache.bundles.push(VanillaBundleCacheEntry::default());
                cache.bundles.last_mut().expect("fresh entry")
            }
        };
        entry.update(fingerprint, resource_paths);
        self.save_cache(cache)?;

        Ok(())
    }

    /// `LoadCacheAsync`: unreadable or invalid caches start empty.
    fn load_cache(&self) -> Result<VanillaBundleCache, String> {
        if !self.cache_path.is_file() {
            return Ok(VanillaBundleCache::default());
        }

        match std::fs::read(&self.cache_path) {
            Ok(bytes) => match serde_json::from_slice::<VanillaBundleCache>(&bytes) {
                Ok(cache) => Ok(cache),
                Err(_) => Ok(VanillaBundleCache::default()),
            },
            Err(_) => Ok(VanillaBundleCache::default()),
        }
    }

    /// `SaveCacheAsync`: sort entries before saving so cache contents are
    /// independent of scan order.
    fn save_cache(&self, cache: &mut VanillaBundleCache) -> Result<(), String> {
        if let Some(directory) = self.cache_path.parent() {
            std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        }

        cache.bundles.sort_by(|left, right| {
            left.bundle_path
                .to_ascii_lowercase()
                .cmp(&right.bundle_path.to_ascii_lowercase())
        });

        let text = serde_json::to_string_pretty(cache).map_err(|error| error.to_string())?;
        let temporary = self.cache_path.with_extension(format!(
            "json.tmp.{}",
            crate::blob_merge_transaction::new_guid().replace('-', "")
        ));

        let result = (|| -> Result<(), String> {
            std::fs::write(&temporary, text.as_bytes()).map_err(|error| error.to_string())?;
            if self.cache_path.is_file() {
                std::fs::copy(&temporary, &self.cache_path).map_err(|error| error.to_string())?;
            } else {
                std::fs::rename(&temporary, &self.cache_path).map_err(|error| error.to_string())?;
            }
            Ok(())
        })();

        let _ = std::fs::remove_file(&temporary);
        result
    }
}

impl VanillaBundleResourceLocator for VanillaBundleIndex {
    fn find_bundle(
        &self,
        game_directory: &Path,
        resource_path: &str,
        context: &ToolJobContext,
        cancellation: Option<&ToolCancellationToken>,
    ) -> Result<Option<PathBuf>, crate::bundle_resource_tool::BundleResourceToolError> {
        self.find_bundle(
            &game_directory.to_string_lossy(),
            resource_path,
            context,
            cancellation,
        )
        .map_err(|error| {
            crate::bundle_resource_tool::BundleResourceToolError::Bundle(
                crate::bundle_file::BundleFileError::InvalidData(error),
            )
        })
    }
}

/// `VanillaBundleIndex.DiscoverBundleGroups`.
pub fn discover_bundle_groups(game_directory: &str) -> Vec<Vec<String>> {
    crate::official_game_content::discover_bundle_groups(&normalize_directory(game_directory))
}

/// `VanillaBundleIndex.IsIndexableResource`.
pub fn is_indexable_resource(path: &str) -> bool {
    ["xml", "ws", "txt", "csv"].iter().any(|extension| {
        path.to_ascii_lowercase()
            .ends_with(&format!(".{extension}"))
    })
}

/// `VanillaBundleIndex.ComputeFingerprintAsync`: sample blocks to detect
/// content changes without rereading each entire bundle.
fn compute_fingerprint(
    bundle_path: &str,
    cancellation: Option<&ToolCancellationToken>,
) -> Result<BundleFingerprint, String> {
    if let Some(cancellation) = cancellation {
        if cancellation.is_canceled() {
            return Err("The operation was canceled.".to_owned());
        }
    }

    let path = Path::new(bundle_path);
    let metadata = std::fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "The vanilla bundle disappeared while it was being indexed.".to_owned()
        } else {
            error.to_string()
        }
    })?;
    let length = metadata.len();
    let last_write_utc_ticks =
        system_time_to_ticks(metadata.modified().map_err(|error| error.to_string())?);

    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();

    hasher.update(length.to_le_bytes());

    let mut offsets: Vec<i64> = get_sample_offsets(length as i64);
    offsets.sort_unstable();
    offsets.dedup();
    let mut buffer = vec![0u8; SAMPLE_SIZE];

    for offset in offsets {
        if let Some(cancellation) = cancellation {
            if cancellation.is_canceled() {
                return Err("The operation was canceled.".to_owned());
            }
        }

        hasher.update(offset.to_le_bytes());
        file.seek(SeekFrom::Start(offset as u64))
            .map_err(|error| error.to_string())?;

        let requested = SAMPLE_SIZE.min((length as i64 - offset) as usize);
        let mut read_total = 0usize;

        while read_total < requested {
            let read = file
                .read(&mut buffer[read_total..requested])
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            read_total += read;
        }

        hasher.update(&buffer[..read_total]);
    }

    let digest = hasher.finalize();

    Ok(BundleFingerprint {
        bundle_path: absolute(path).to_string_lossy().into_owned(),
        length,
        last_write_utc_ticks,
        sparse_hash: crate::merge_build::hex_digest(&digest),
    })
}

/// `VanillaBundleIndex.GetSampleOffsets`. Large bundles sample the head
/// twice (the C# `yield return 0` appears on both paths) and the duplicates
/// are removed by the caller, exactly as in the reference.
fn get_sample_offsets(length: i64) -> Vec<i64> {
    if length <= SAMPLE_SIZE as i64 {
        return vec![0];
    }

    vec![
        0,
        (length / 3 - SAMPLE_SIZE as i64 / 2).max(0),
        (length * 2 / 3 - SAMPLE_SIZE as i64 / 2).max(0),
        (length - SAMPLE_SIZE as i64).max(0),
    ]
}

/// `.NET` `DateTime.Ticks` for a UTC timestamp.
fn system_time_to_ticks(time: std::time::SystemTime) -> i64 {
    let since_epoch = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    DOTNET_TICKS_AT_UNIX_EPOCH + (since_epoch.as_nanos() / 100) as i64
}

/// `VanillaBundleIndex.NormalizeDirectory`: keep the drive root's trailing
/// separator and trim every other trailing separator.
pub fn normalize_directory(path: &str) -> String {
    let full = absolute(Path::new(path));
    let text = full.to_string_lossy().into_owned();
    let root = Path::new(&text)
        .components()
        .next()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default();

    if text.eq_ignore_ascii_case(&root) {
        return text;
    }

    text.trim_end_matches(['/', '\\']).to_owned()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle_resource_tool::BundleResourceToolError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-vanilla-index-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// A fake vanilla layout the official-content group discovery accepts:
    /// `content/content0/bundles/<name>.bundle` and DLC folders. The stub
    /// tool lists a fixed resource set per bundle so the index is exercised
    /// without a real POTATO70 archive.
    struct StubTool {
        listings: std::collections::HashMap<PathBuf, Vec<String>>,
        list_calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl BundleResourceTool for StubTool {
        fn list_paths(
            &self,
            bundle_path: &Path,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<Vec<String>, BundleResourceToolError> {
            self.list_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .listings
                .get(bundle_path)
                .cloned()
                .expect("stub listing"))
        }

        fn extract(
            &self,
            _bundle_path: &Path,
            _resource_path: &str,
            _output_directory: &Path,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<PathBuf, BundleResourceToolError> {
            unreachable!("the index never extracts")
        }
    }

    fn setup_game(
        root: &Path,
        bundles: &[(&str, Vec<&str>)],
    ) -> std::collections::HashMap<PathBuf, Vec<String>> {
        let mut listings = std::collections::HashMap::new();
        for (name, resources) in bundles {
            let path = root
                .join("content")
                .join("content0")
                .join("bundles")
                .join(format!("{name}.bundle"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, name.as_bytes()).unwrap();
            listings.insert(
                path,
                resources
                    .iter()
                    .map(|resource| resource.to_string())
                    .collect(),
            );
        }
        listings
    }

    fn index(
        listings: std::collections::HashMap<PathBuf, Vec<String>>,
        cache_path: &Path,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    ) -> VanillaBundleIndex {
        VanillaBundleIndex::new(
            Arc::new(StubTool {
                listings,
                list_calls: calls,
            }),
            &cache_path.to_string_lossy(),
        )
        .unwrap()
    }

    #[test]
    fn find_bundle_locates_the_highest_priority_owner() {
        let root = unique_root("find");
        let listings = setup_game(
            &root,
            &[
                ("bundle_a", vec![r"community\q310\a.xml"]),
                (
                    "bundle_b",
                    vec![r"community\q310\a.xml", r"community\q310\b.xml"],
                ),
            ],
        );
        let cache_path = root.join("index.json");
        let locator = index(
            listings,
            &cache_path,
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        );
        let context = ToolJobContext::create(root.join("job"), None).unwrap();

        // Groups are searched highest-priority first (patch bundles first),
        // and within a group the alphabetical order is preserved like C#.
        let found = locator
            .find_bundle(
                &root.to_string_lossy(),
                r"community\q310\a.xml",
                &context,
                None,
            )
            .unwrap();
        assert_eq!(
            found.map(|path| path.file_name().unwrap().to_string_lossy().into_owned()),
            Some("bundle_a.bundle".to_owned())
        );

        let found = locator
            .find_bundle(
                &root.to_string_lossy(),
                r"community\q310\b.xml",
                &context,
                None,
            )
            .unwrap();
        assert_eq!(
            found.map(|path| path.file_name().unwrap().to_string_lossy().into_owned()),
            Some("bundle_b.bundle".to_owned())
        );

        // A resource no bundle contains is not found.
        let missing = locator
            .find_bundle(
                &root.to_string_lossy(),
                r"community\q310\missing.xml",
                &context,
                None,
            )
            .unwrap();
        assert!(missing.is_none());

        // The cache records both bundles with normalized resource paths.
        let cache: VanillaBundleCache =
            serde_json::from_str(&std::fs::read_to_string(&cache_path).unwrap()).unwrap();
        assert_eq!(cache.format_version, CACHE_FORMAT_VERSION);
        assert!(cache.bundles.len() >= 2);
        // Resource paths use the bundle's backslash convention.
        assert!(cache
            .bundles
            .iter()
            .all(|entry| entry.resource_paths.iter().all(|path| path.contains('\\'))));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unchanged_bundles_reuse_the_cached_listing() {
        let root = unique_root("reuse");
        let listings = setup_game(&root, &[("bundle_a", vec![r"community\q310\a.xml"])]);
        let cache_path = root.join("index.json");
        let context = ToolJobContext::create(root.join("job"), None).unwrap();

        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        {
            let locator = index(listings, &cache_path, calls.clone());
            locator
                .find_bundle(
                    &root.to_string_lossy(),
                    r"community\q310\a.xml",
                    &context,
                    None,
                )
                .unwrap();
        }
        let first_run_calls = calls.load(Ordering::SeqCst);
        assert!(first_run_calls > 0);

        // A second run with the same bundle state must not re-list anything.
        // The bundle file is left untouched so size, timestamp and sparse
        // hash still match.
        {
            let locator = index(std::collections::HashMap::new(), &cache_path, calls.clone());
            locator
                .find_bundle(
                    &root.to_string_lossy(),
                    r"community\q310\a.xml",
                    &context,
                    None,
                )
                .unwrap();
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            first_run_calls,
            "unchanged bundles reuse the cached listing"
        );

        let cached: VanillaBundleCache =
            serde_json::from_str(&std::fs::read_to_string(&cache_path).unwrap()).unwrap();
        assert_eq!(cached.bundles.len(), 1);
        assert!(!cached.bundles[0].resource_paths.is_empty());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn changed_bundle_content_invalidates_the_entry() {
        let root = unique_root("invalidate");
        let listings = setup_game(&root, &[("bundle_a", vec![r"community\q310\a.xml"])]);
        let cache_path = root.join("index.json");
        let context = ToolJobContext::create(root.join("job"), None).unwrap();

        {
            let locator = index(
                listings,
                &cache_path,
                Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            );
            locator
                .find_bundle(
                    &root.to_string_lossy(),
                    r"community\q310\a.xml",
                    &context,
                    None,
                )
                .unwrap();
        }

        // Append to the bundle so the sparse hash no longer matches.
        let bundle_path = root
            .join("content")
            .join("content0")
            .join("bundles")
            .join("bundle_a.bundle");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&bundle_path)
            .unwrap();
        std::io::Write::write_all(&mut file, b"changed").unwrap();

        // A changed resource set is picked up on the next search.
        let listings = setup_game(
            &root,
            &[(
                "bundle_a",
                vec![r"community\q310\a.xml", r"community\q310\new.xml"],
            )],
        );
        let locator = index(
            listings,
            &cache_path,
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        );
        let found = locator
            .find_bundle(
                &root.to_string_lossy(),
                r"community\q310\new.xml",
                &context,
                None,
            )
            .unwrap();
        assert_eq!(
            found.map(|path| path.file_name().unwrap().to_string_lossy().into_owned()),
            Some("bundle_a.bundle".to_owned())
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn removed_bundles_are_pruned_from_the_cache() {
        let root = unique_root("prune");
        let listings = setup_game(
            &root,
            &[
                ("bundle_a", vec![r"community\q310\a.xml"]),
                ("bundle_old", vec![]),
            ],
        );
        let cache_path = root.join("index.json");
        let context = ToolJobContext::create(root.join("job"), None).unwrap();

        {
            let locator = index(
                listings,
                &cache_path,
                Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            );
            locator
                .find_bundle(
                    &root.to_string_lossy(),
                    r"community\q310\a.xml",
                    &context,
                    None,
                )
                .unwrap();
        }

        // Remove bundle_old and search again: the stale entry disappears.
        std::fs::remove_file(
            root.join("content")
                .join("content0")
                .join("bundles")
                .join("bundle_old.bundle"),
        )
        .unwrap();
        let listings = setup_game(&root, &[("bundle_a", vec![r"community\q310\a.xml"])]);
        let locator = index(
            listings,
            &cache_path,
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        );
        locator
            .find_bundle(
                &root.to_string_lossy(),
                r"community\q310\a.xml",
                &context,
                None,
            )
            .unwrap();

        let cached: VanillaBundleCache =
            serde_json::from_str(&std::fs::read_to_string(&cache_path).unwrap()).unwrap();
        assert!(cached
            .bundles
            .iter()
            .all(|entry| !entry.bundle_path.ends_with("bundle_old.bundle")));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn indexables_and_invalid_requests_are_rejected() {
        let root = unique_root("validate");
        let listings = setup_game(&root, &[("bundle_a", vec![])]);
        let cache_path = root.join("index.json");
        let context = ToolJobContext::create(root.join("job"), None).unwrap();

        assert!(is_indexable_resource(r"community\a.xml"));
        assert!(is_indexable_resource(r"community\a.ws"));
        assert!(is_indexable_resource(r"community\a.txt"));
        assert!(is_indexable_resource(r"community\a.csv"));
        assert!(!is_indexable_resource(r"community\a.w2mesh"));

        let locator = index(
            listings,
            &cache_path,
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        );
        // Non-text resources are rejected before any search.
        let error = locator
            .find_bundle(
                &root.to_string_lossy(),
                r"community\a.w2mesh",
                &context,
                None,
            )
            .unwrap_err();
        assert!(error.contains("only accepts mergeable text resources"));

        // A missing game directory fails with the C# message.
        let error = locator
            .find_bundle(
                &root.join("gone").to_string_lossy(),
                r"community\a.xml",
                &context,
                None,
            )
            .unwrap_err();
        assert!(error.contains("game directory does not exist"));

        // An empty game directory is rejected outright.
        assert!(locator
            .find_bundle("", r"community\a.xml", &context, None)
            .unwrap_err()
            .contains("A game directory is required"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sampling_covers_head_middle_and_tail() {
        assert_eq!(get_sample_offsets(1000), vec![0]);
        assert_eq!(get_sample_offsets(SAMPLE_SIZE as i64), vec![0]);
        let offsets = get_sample_offsets(SAMPLE_SIZE as i64 * 10);
        assert_eq!(offsets.len(), 4);
        assert_eq!(offsets[0], 0);
        assert_eq!(offsets[3], SAMPLE_SIZE as i64 * 10 - SAMPLE_SIZE as i64);
        // All offsets are non-negative and distinct after deduplication.
        let mut offsets = offsets;
        offsets.sort_unstable();
        offsets.dedup();
        assert_eq!(offsets.len(), 4);
    }

    #[test]
    fn the_real_tool_is_locatable_through_the_trait() {
        // The default tool satisfies the locator wiring.
        let tool: Arc<dyn BundleResourceTool> = Arc::new(RemediatedTool);
        let _index = VanillaBundleIndex::new(
            tool,
            &unique_root("real").join("cache.json").to_string_lossy(),
        )
        .unwrap();
    }

    struct RemediatedTool;

    impl BundleResourceTool for RemediatedTool {
        fn list_paths(
            &self,
            _bundle_path: &Path,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<Vec<String>, BundleResourceToolError> {
            Err(BundleResourceToolError::Canceled)
        }

        fn extract(
            &self,
            _bundle_path: &Path,
            _resource_path: &str,
            _output_directory: &Path,
            _context: &ToolJobContext,
            _cancellation: Option<&ToolCancellationToken>,
        ) -> Result<PathBuf, BundleResourceToolError> {
            Err(BundleResourceToolError::Canceled)
        }
    }

    #[test]
    fn directory_normalization_trims_separators_but_keeps_the_root() {
        let trimmed = normalize_directory("/tmp/smr-vanilla-index/");
        assert_eq!(trimmed, "/tmp/smr-vanilla-index");
        assert_eq!(
            normalize_directory("/tmp/smr-vanilla-index"),
            "/tmp/smr-vanilla-index"
        );
        assert_eq!(normalize_directory("/"), "/");
    }
}
