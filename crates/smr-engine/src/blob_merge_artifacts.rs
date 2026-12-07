//! Process-lifetime artifact cache for expensive derived data.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeArtifacts.cs`. A bad
//! cache entry can always be rebuilt, so reads treat missing or unreadable
//! data as a cache miss. The C# implementation also persists gzip-compressed
//! entries on disk with size caps; the Rust port keeps the memory tier only —
//! a documented platform difference that cannot affect correctness.

use std::collections::HashMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::merge_build::hash_bytes;

/// `BlobMergeArtifacts.MaximumBytes`: the largest single memory entry.
pub const MAXIMUM_BYTES: usize = 128 * 1024 * 1024;
/// `BlobMergeArtifacts.MaximumDiskFiles` (the disk tier is not implemented in
/// the Rust port).
pub const MAXIMUM_DISK_FILES: usize = 64;
/// `BlobMergeArtifacts.MaximumDiskBytes`.
pub const MAXIMUM_DISK_BYTES: u64 = 32 * 1024 * 1024;

struct ArtifactState {
    memory: HashMap<(String, String), Vec<u8>>,
    hits: HashMap<String, u64>,
    builds: HashMap<String, u64>,
}

fn state() -> &'static Mutex<ArtifactState> {
    static STATE: std::sync::OnceLock<Mutex<ArtifactState>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(ArtifactState {
            memory: HashMap::new(),
            hits: HashMap::new(),
            builds: HashMap::new(),
        })
    })
}

/// `BlobMergeArtifacts.Identity`: a stable hash over the JSON encoding of the
/// value. Anonymous shapes are hashed through `serde_json::Value` so field
/// order follows construction order.
pub fn identity(value: &serde_json::Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    hash_bytes(&bytes)
}

/// `BlobMergeArtifacts.Get`: read a cached value or build and remember it.
pub fn get<T>(
    kind: &str,
    identity: &str,
    create: impl FnOnce() -> Result<T, String>,
) -> Result<T, String>
where
    T: serde::Serialize + serde::de::DeserializeOwned + Clone,
{
    if let Some(value) = read::<T>(kind, identity) {
        return Ok(value);
    }

    record_build(kind);

    let value = create()?;

    write(kind, identity, &value);

    Ok(value)
}

/// Read a cached value without building one.
pub fn read_cached<T>(kind: &str, identity: &str) -> Option<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned + Clone,
{
    read(kind, identity)
}

fn read<T>(kind: &str, identity: &str) -> Option<T>
where
    T: serde::de::DeserializeOwned,
{
    let mut guard = state().lock().ok()?;
    let key = (kind.to_owned(), identity.to_owned());
    let bytes = guard.memory.get(&key)?.clone();
    drop(guard);

    let value: T = serde_json::from_slice(&bytes).ok()?;
    if let Ok(mut guard) = state().lock() {
        *guard.hits.entry(kind.to_owned()).or_insert(0) += 1;
    }
    Some(value)
}

/// Write a value to the artifact cache.
pub fn write_cached<T>(kind: &str, identity: &str, value: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + Clone,
{
    write(kind, identity, value)
}

fn write<T>(kind: &str, identity: &str, value: &T)
where
    T: serde::Serialize,
{
    let Ok(bytes) = serde_json::to_vec(value) else {
        return;
    };
    if bytes.len() > MAXIMUM_BYTES {
        return;
    }

    if let Ok(mut guard) = state().lock() {
        guard
            .memory
            .insert((kind.to_owned(), identity.to_owned()), bytes);
    }
}

/// `BlobMergeArtifacts.ClearMemory`.
pub fn clear_memory() {
    if let Ok(mut guard) = state().lock() {
        guard.memory.clear();
    }
}

/// `BlobMergeArtifacts.Hits`.
pub fn hits(kind: &str) -> u64 {
    state()
        .lock()
        .map(|guard| *guard.hits.get(kind).unwrap_or(&0))
        .unwrap_or(0)
}

/// `BlobMergeArtifacts.Builds`.
pub fn builds(kind: &str) -> u64 {
    state()
        .lock()
        .map(|guard| *guard.builds.get(kind).unwrap_or(&0))
        .unwrap_or(0)
}

/// `RecordBuild`.
pub fn record_build(kind: &str) {
    if let Ok(mut guard) = state().lock() {
        *guard.builds.entry(kind.to_owned()).or_insert(0) += 1;
    }
}

/// The number of remembered entries, for tests and diagnostics.
pub fn memory_entry_count() -> usize {
    state().lock().map(|guard| guard.memory.len()).unwrap_or(0)
}

/// Digest helper used by identity computations (kept local to mirror the C#
/// `MergeBuilder.Hash` contract).
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::{builds, clear_memory, get, hits, identity, memory_entry_count};
    use serde_json::json;

    #[test]
    fn caches_values_per_identity_and_counts_hits() {
        clear_memory();
        let kind = "test-value";
        let key = identity(&json!({ "A": 1 }));

        let first = get::<Vec<String>>(kind, &key, || Ok(vec!["one".to_owned()])).unwrap();
        let second = get::<Vec<String>>(kind, &key, || Err("should not build".to_owned())).unwrap();

        assert_eq!(first, second);
        assert_eq!(builds(kind), 1);
        assert_eq!(hits(kind), 1);
        assert_eq!(memory_entry_count(), 1);

        // A different identity builds separately.
        let other = identity(&json!({ "A": 2 }));
        let third = get::<Vec<String>>(kind, &other, || Ok(vec!["two".to_owned()])).unwrap();
        assert_eq!(third, vec!["two".to_owned()]);
        assert_eq!(builds(kind), 2);

        clear_memory();
        assert_eq!(memory_entry_count(), 0);
    }

    #[test]
    fn identity_changes_with_the_payload() {
        let one = identity(&json!({ "Types": [{ "Key": "a" }] }));
        let two = identity(&json!({ "Types": [{ "Key": "b" }] }));
        assert_ne!(one, two);
        assert_eq!(one, identity(&json!({ "Types": [{ "Key": "a" }] })));
    }
}
