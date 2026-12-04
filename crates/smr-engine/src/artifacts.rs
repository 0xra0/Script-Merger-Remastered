//! Persistent, integrity-checked artifacts used by blob merge planning.
//!
//! This is the Rust counterpart of `BlobMergeArtifacts`. Cache failures are
//! deliberately non-fatal: corrupt, missing, oversized, or unwritable entries
//! are treated as misses and the caller recomputes the comparison.

use crate::blob_merging::MergeBodyComparison;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Uncompressed cache payload limit, matching the C# artifact cache.
pub const MAXIMUM_ARTIFACT_BYTES: usize = 128 * 1024 * 1024;
/// Maximum number of persistent artifact files retained for this engine build.
pub const MAXIMUM_DISK_FILES: usize = 64;
/// Maximum total compressed size retained for this engine build.
pub const MAXIMUM_DISK_BYTES: u64 = 32 * 1024 * 1024;

// Bump this whenever merge comparison semantics or the on-disk payload changes.
// The fingerprint is stored in every filename, invalidating artifacts from old
// implementations without making cache migration part of merge correctness.
const ENGINE_SEMANTICS: &str = "ScriptMergerRemastered/rust/blob-body-artifacts/v1";
const PAYLOAD_MAGIC: &[u8; 8] = b"SMRBC01\0";
const PAYLOAD_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArtifactCacheStats {
    pub hits: u64,
    pub builds: u64,
    pub writes: u64,
    pub corruptions: u64,
    pub pruned_files: u64,
}

/// A bounded cache for validated method-body comparison artifacts.
///
/// Files use the same outer envelope as the C# cache: a 32-byte SHA-256 of
/// the uncompressed payload followed by a GZip stream. The inner payload is a
/// small versioned binary record rather than polymorphic AST JSON because the
/// Rust body-comparison artifact contains only three strings.
#[derive(Debug)]
pub struct BlobMergeArtifactCache {
    directory: PathBuf,
    engine_fingerprint: String,
    memory: HashMap<PathBuf, Vec<u8>>,
    memory_bytes: usize,
    stats: ArtifactCacheStats,
}

impl BlobMergeArtifactCache {
    /// Create a cache under the supplied `.../Artifacts` directory.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self::with_engine_fingerprint(directory, &sha256_hex(ENGINE_SEMANTICS.as_bytes()))
    }

    /// Constructor exposed for deterministic invalidation tests and future
    /// engine-version migrations. Fingerprints must be 64 hexadecimal digits.
    pub fn for_application_storage(application_storage: impl AsRef<Path>) -> Self {
        Self::new(application_storage.as_ref().join("Cache").join("Artifacts"))
    }

    pub fn with_engine_fingerprint(directory: impl Into<PathBuf>, fingerprint: &str) -> Self {
        let fingerprint = if is_sha256_hex(fingerprint) {
            fingerprint.to_ascii_uppercase()
        } else {
            sha256_hex(fingerprint.as_bytes())
        };
        Self {
            directory: directory.into(),
            engine_fingerprint: fingerprint,
            memory: HashMap::new(),
            memory_bytes: 0,
            stats: ArtifactCacheStats::default(),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn engine_fingerprint(&self) -> &str {
        &self.engine_fingerprint
    }

    pub fn stats(&self) -> ArtifactCacheStats {
        self.stats
    }

    pub fn record_build(&mut self) {
        self.stats.builds = self.stats.builds.saturating_add(1);
    }

    /// Read a body-comparison artifact. Any cache-specific failure is a miss.
    pub fn read_body_comparison(
        &mut self,
        kind: &str,
        identity: &str,
    ) -> Option<MergeBodyComparison> {
        let path = self.file_path(kind, identity);
        let payload = if let Some(bytes) = self.memory.get(&path) {
            bytes.clone()
        } else {
            match self.read_payload(&path) {
                Some(bytes) => {
                    self.remember(path.clone(), bytes.clone());
                    bytes
                }
                None => return None,
            }
        };

        match decode_comparison(&payload) {
            Ok(value) => {
                self.stats.hits = self.stats.hits.saturating_add(1);
                Some(value)
            }
            Err(_) => {
                self.stats.corruptions = self.stats.corruptions.saturating_add(1);
                self.memory_remove(&path);
                let _ = fs::remove_file(path);
                None
            }
        }
    }

    /// Save a body-comparison artifact. Returns false when persistence fails;
    /// callers must still use the successfully computed in-memory result.
    pub fn write_body_comparison(
        &mut self,
        kind: &str,
        identity: &str,
        value: &MergeBodyComparison,
    ) -> bool {
        let payload = match encode_comparison(value) {
            Ok(bytes) if bytes.len() <= MAXIMUM_ARTIFACT_BYTES => bytes,
            _ => return false,
        };
        let path = self.file_path(kind, identity);
        let digest = Sha256::digest(&payload);
        let temporary = self.temporary_path(&path);

        let write_result = (|| -> io::Result<()> {
            fs::create_dir_all(&self.directory)?;
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            let mut output = file;
            output.write_all(&digest)?;
            let mut encoder = GzEncoder::new(output, Compression::fast());
            encoder.write_all(&payload)?;
            let output = encoder.finish()?;
            output.sync_all()?;
            drop(output);

            // A cache entry is immutable for a given identity. If an older or
            // corrupt file exists, replace it; a missing cache entry is harmless.
            if path.exists() {
                fs::remove_file(&path)?;
            }
            fs::rename(&temporary, &path)?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&temporary);
            return false;
        }

        self.remember(path, payload);
        self.stats.writes = self.stats.writes.saturating_add(1);
        self.prune();
        true
    }

    /// Remove only the process-local decoded cache. Persistent files remain.
    pub fn clear_memory(&mut self) {
        self.memory.clear();
        self.memory_bytes = 0;
    }

    /// Apply the original 64-file / 32-MiB retention policy and remove entries
    /// written by older engine fingerprints.
    pub fn prune(&mut self) {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        let mut current = Vec::<(PathBuf, u64, SystemTime)>::new();

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            let Some((engine, _identity)) = parse_cache_name(name) else {
                continue;
            };
            if engine != self.engine_fingerprint {
                if fs::remove_file(&path).is_ok() {
                    self.memory_remove(&path);
                    self.stats.pruned_files = self.stats.pruned_files.saturating_add(1);
                }
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            current.push((
                path,
                metadata.len(),
                metadata.modified().unwrap_or(UNIX_EPOCH),
            ));
        }

        current.sort_by(|left, right| right.2.cmp(&left.2));
        let mut retained_bytes = 0_u64;
        for (index, (path, size, _)) in current.into_iter().enumerate() {
            retained_bytes = retained_bytes.saturating_add(size);
            if index >= MAXIMUM_DISK_FILES || retained_bytes > MAXIMUM_DISK_BYTES {
                if fs::remove_file(&path).is_ok() {
                    self.memory_remove(&path);
                    self.stats.pruned_files = self.stats.pruned_files.saturating_add(1);
                }
            }
        }
    }

    fn file_path(&self, kind: &str, identity: &str) -> PathBuf {
        let mut key = Vec::with_capacity(kind.len() + identity.len() + 1);
        key.extend_from_slice(kind.as_bytes());
        key.push(b'\n');
        key.extend_from_slice(identity.as_bytes());
        self.directory.join(format!(
            "{}-{}.cache.gz",
            self.engine_fingerprint,
            sha256_hex(&key)
        ))
    }

    fn read_payload(&mut self, path: &Path) -> Option<Vec<u8>> {
        let metadata = fs::metadata(path).ok()?;
        // Bound compressed input too; a pathological file is never expanded.
        if metadata.len() > MAXIMUM_ARTIFACT_BYTES as u64 + 1024 * 1024 {
            self.stats.corruptions = self.stats.corruptions.saturating_add(1);
            let _ = fs::remove_file(path);
            return None;
        }
        let mut input = File::open(path).ok()?;
        let mut expected = [0_u8; 32];
        if input.read_exact(&mut expected).is_err() {
            drop(input);
            self.stats.corruptions = self.stats.corruptions.saturating_add(1);
            let _ = fs::remove_file(path);
            return None;
        }

        let decoder = GzDecoder::new(input);
        let mut limited = decoder.take(MAXIMUM_ARTIFACT_BYTES as u64 + 1);
        let mut payload = Vec::new();
        let read_result = limited.read_to_end(&mut payload);
        drop(limited);
        if read_result.is_err() || payload.len() > MAXIMUM_ARTIFACT_BYTES {
            self.stats.corruptions = self.stats.corruptions.saturating_add(1);
            let _ = fs::remove_file(path);
            return None;
        }
        let actual = Sha256::digest(&payload);
        if actual.as_slice() != expected.as_slice() {
            self.stats.corruptions = self.stats.corruptions.saturating_add(1);
            let _ = fs::remove_file(path);
            return None;
        }
        Some(payload)
    }

    fn remember(&mut self, path: PathBuf, bytes: Vec<u8>) {
        if bytes.len() > MAXIMUM_ARTIFACT_BYTES {
            return;
        }
        if self.memory_bytes.saturating_add(bytes.len()) > MAXIMUM_ARTIFACT_BYTES {
            self.clear_memory();
        }
        let added = bytes.len();
        if let Some(previous) = self.memory.insert(path, bytes) {
            self.memory_bytes = self.memory_bytes.saturating_sub(previous.len());
        }
        self.memory_bytes = self.memory_bytes.saturating_add(added);
    }

    fn memory_remove(&mut self, path: &Path) {
        if let Some(previous) = self.memory.remove(path) {
            self.memory_bytes = self.memory_bytes.saturating_sub(previous.len());
        }
    }

    fn temporary_path(&self, destination: &Path) -> PathBuf {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        let name = format!(
            ".{}.{}.{}.tmp",
            destination
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("artifact"),
            std::process::id(),
            stamp ^ u128::from(sequence)
        );
        destination.with_file_name(name)
    }
}

fn encode_comparison(value: &MergeBodyComparison) -> Result<Vec<u8>, ()> {
    let mut output = Vec::with_capacity(
        PAYLOAD_MAGIC.len()
            + 4
            + value.input.len()
            + value.source.len()
            + value.contract.len()
            + 12,
    );
    output.extend_from_slice(PAYLOAD_MAGIC);
    output.extend_from_slice(&PAYLOAD_VERSION.to_le_bytes());
    write_string(&mut output, &value.input)?;
    write_string(&mut output, &value.source)?;
    write_string(&mut output, &value.contract)?;
    Ok(output)
}

fn decode_comparison(bytes: &[u8]) -> Result<MergeBodyComparison, ()> {
    let mut cursor = 0_usize;
    if take(bytes, &mut cursor, PAYLOAD_MAGIC.len())? != PAYLOAD_MAGIC {
        return Err(());
    }
    let version = u32::from_le_bytes(take(bytes, &mut cursor, 4)?.try_into().map_err(|_| ())?);
    if version != PAYLOAD_VERSION {
        return Err(());
    }
    let input = read_string(bytes, &mut cursor)?;
    let source = read_string(bytes, &mut cursor)?;
    let contract = read_string(bytes, &mut cursor)?;
    if cursor != bytes.len() {
        return Err(());
    }
    Ok(MergeBodyComparison {
        input,
        source,
        contract,
    })
}

fn write_string(output: &mut Vec<u8>, value: &str) -> Result<(), ()> {
    let length = u32::try_from(value.len()).map_err(|_| ())?;
    output.extend_from_slice(&length.to_le_bytes());
    output.extend_from_slice(value.as_bytes());
    Ok(())
}

fn read_string(bytes: &[u8], cursor: &mut usize) -> Result<String, ()> {
    let length = u32::from_le_bytes(take(bytes, cursor, 4)?.try_into().map_err(|_| ())?);
    let value = take(bytes, cursor, length as usize)?;
    String::from_utf8(value.to_vec()).map_err(|_| ())
}

fn take<'a>(bytes: &'a [u8], cursor: &mut usize, length: usize) -> Result<&'a [u8], ()> {
    let end = cursor.checked_add(length).ok_or(())?;
    let value = bytes.get(*cursor..end).ok_or(())?;
    *cursor = end;
    Ok(value)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02X}");
    }
    output
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_cache_name(name: &str) -> Option<(&str, &str)> {
    let stem = name.strip_suffix(".cache.gz")?;
    let (engine, identity) = stem.split_once('-')?;
    if !is_sha256_hex(engine) || !is_sha256_hex(identity) {
        return None;
    }
    Some((engine, identity))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_directory() -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("smr-artifact-test-{}-{id}", std::process::id()))
    }

    fn sample() -> MergeBodyComparison {
        MergeBodyComparison {
            input: "function:Actor.Run".into(),
            source: "function Run() { return; }".into(),
            contract: "Actor.Run|flags=3|locals=0".into(),
        }
    }

    #[test]
    fn persistent_artifact_round_trips_through_gzip_and_sha256() {
        let directory = temporary_directory();
        let mut cache = BlobMergeArtifactCache::new(&directory);
        let expected = sample();
        assert!(cache.write_body_comparison("body-comparison", "identity", &expected));
        cache.clear_memory();
        assert_eq!(
            cache.read_body_comparison("body-comparison", "identity"),
            Some(expected)
        );
        assert_eq!(cache.stats().hits, 1);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn a_different_identity_does_not_reuse_an_artifact() {
        let directory = temporary_directory();
        let mut cache = BlobMergeArtifactCache::new(&directory);
        assert!(cache.write_body_comparison("body-comparison", "first", &sample()));
        cache.clear_memory();
        assert!(cache
            .read_body_comparison("body-comparison", "second")
            .is_none());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn corrupt_checksum_is_a_cache_miss_and_removes_the_entry() {
        let directory = temporary_directory();
        let mut cache = BlobMergeArtifactCache::new(&directory);
        assert!(cache.write_body_comparison("body-comparison", "identity", &sample()));
        let path = cache.file_path("body-comparison", "identity");
        cache.clear_memory();
        let mut bytes = fs::read(&path).unwrap();
        bytes[0] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        assert!(cache
            .read_body_comparison("body-comparison", "identity")
            .is_none());
        assert!(!path.exists());
        assert_eq!(cache.stats().corruptions, 1);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn pruning_removes_artifacts_from_other_engine_fingerprints() {
        let directory = temporary_directory();
        let mut old = BlobMergeArtifactCache::with_engine_fingerprint(&directory, &"A".repeat(64));
        assert!(old.write_body_comparison("body-comparison", "identity", &sample()));
        let old_path = old.file_path("body-comparison", "identity");
        let mut current =
            BlobMergeArtifactCache::with_engine_fingerprint(&directory, &"B".repeat(64));
        current.prune();
        assert!(!old_path.exists());
        assert_eq!(current.stats().pruned_files, 1);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn sha256_hex_uses_the_standard_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn engine_fingerprint_changes_the_cache_path() {
        let directory = temporary_directory();
        let first = BlobMergeArtifactCache::with_engine_fingerprint(&directory, &"A".repeat(64));
        let second = BlobMergeArtifactCache::with_engine_fingerprint(&directory, &"B".repeat(64));
        assert_ne!(
            first.file_path("body-comparison", "identity"),
            second.file_path("body-comparison", "identity")
        );
    }
}
