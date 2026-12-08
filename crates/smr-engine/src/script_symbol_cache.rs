//! Persistent cache for compiled `.rsblob` semantic symbols and dependency metadata.
//!
//! This is the Rust counterpart of `FileIndex/ScriptSymbolCache.cs`. Cache
//! entries are keyed by the source bytes and parser fingerprint, normalized
//! before hashing, checked again after parsing, and written through a flushed
//! temporary file. Cache I/O is deliberately best-effort: a cache failure is
//! a miss, never a reason to reject a successfully parsed blob.

use crate::blob_dependency_analysis::BlobDependencyMetadata;
use crate::scoped_script_member::{normalize_type, ScopedScriptMember};
use crate::script_symbols::ScriptSymbolKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const CACHE_SCHEMA_VERSION: i32 = 5;
const CACHE_FOLDER_NAME: &str = "RsBlob Symbol Cache";
const BLOB_PARSER_FINGERPRINT: &str = "SCRIPT-MERGER-REMASTERED-RSBLOB-SYMBOLS-V8-SCOPED-MEMBERS";
static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(1);

/// One semantic symbol discovered in a compiled blob.
///
/// Field names and the numeric `Kind` encoding match the C# record so the
/// persisted cache can be read by either implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ScriptSemanticSymbol {
    pub key: String,
    pub kind: ScriptSymbolKind,
    #[serde(default)]
    pub member: Option<ScopedScriptMember>,
}

impl ScriptSemanticSymbol {
    pub fn new(key: impl Into<String>, kind: ScriptSymbolKind) -> Self {
        Self {
            key: key.into(),
            kind,
            member: None,
        }
    }
}

/// Output of a symbol-reader invocation before it is normalized and cached.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptSymbolParseResult {
    pub symbols: Vec<ScriptSemanticSymbol>,
    pub dependencies: BlobDependencyMetadata,
}

impl ScriptSymbolParseResult {
    pub fn symbols_only(symbols: Vec<ScriptSemanticSymbol>) -> Self {
        Self {
            symbols,
            dependencies: BlobDependencyMetadata::default(),
        }
    }
}

/// Result returned to the scanner after either a cache hit or a parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsBlobSymbolCacheResult {
    pub symbols: Vec<ScriptSemanticSymbol>,
    pub cache_hit: bool,
    pub source_sha256: String,
    pub dependencies: BlobDependencyMetadata,
}

/// Errors that prevent the source from being parsed or validated.
///
/// Cache read/write errors are intentionally not exposed here: they degrade to
/// a cache miss and the caller still receives the freshly parsed result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptSymbolCacheError {
    InvalidPath(String),
    Io(String),
    InvalidData(String),
    Parser(String),
}

impl fmt::Display for ScriptSymbolCacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(message)
            | Self::Io(message)
            | Self::InvalidData(message)
            | Self::Parser(message) => f.write_str(message),
        }
    }
}

impl Error for ScriptSymbolCacheError {}

impl From<io::Error> for ScriptSymbolCacheError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

/// Reuses parsed symbol projections until the source bytes or parser contract
/// changes. Concurrent requests for the same cache identity share one parse.
pub struct RsBlobSymbolCache {
    cache_directory: PathBuf,
    cache_key_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl RsBlobSymbolCache {
    pub const CURRENT_SCHEMA_VERSION: i32 = CACHE_SCHEMA_VERSION;

    pub fn new(cache_directory: impl AsRef<Path>) -> Result<Self, ScriptSymbolCacheError> {
        let directory = cache_directory.as_ref();
        if directory.as_os_str().is_empty() {
            return Err(ScriptSymbolCacheError::InvalidPath(
                "A script-symbol cache directory is required.".to_owned(),
            ));
        }
        Ok(Self {
            cache_directory: full_path(directory)?,
            cache_key_locks: Mutex::new(HashMap::new()),
        })
    }

    /// Default location corresponding to `AppContext.BaseDirectory/Data`.
    pub fn default_cache_directory() -> Result<PathBuf, ScriptSymbolCacheError> {
        let executable = std::env::current_exe()?;
        let base = executable.parent().ok_or_else(|| {
            ScriptSymbolCacheError::InvalidPath(
                "The application directory could not be determined.".to_owned(),
            )
        })?;
        Ok(base.join("Data").join(CACHE_FOLDER_NAME))
    }

    pub fn cache_directory(&self) -> &Path {
        &self.cache_directory
    }

    /// Compatibility path for symbol-only consumers. Its parser fingerprint
    /// is deliberately distinct from the full dependency-index fingerprint.
    pub fn get_or_create<F>(
        &self,
        source_path: impl AsRef<Path>,
        mut symbol_factory: F,
    ) -> Result<RsBlobSymbolCacheResult, ScriptSymbolCacheError>
    where
        F: FnMut() -> Result<Vec<ScriptSemanticSymbol>, ScriptSymbolCacheError>,
    {
        let mut factory = || symbol_factory().map(ScriptSymbolParseResult::symbols_only);
        self.get_or_create_core(source_path.as_ref(), false, &mut factory)
    }

    /// Cache symbols and the dependency metadata produced by a complete index.
    pub fn get_or_create_index<F>(
        &self,
        source_path: impl AsRef<Path>,
        mut index_factory: F,
    ) -> Result<RsBlobSymbolCacheResult, ScriptSymbolCacheError>
    where
        F: FnMut() -> Result<ScriptSymbolParseResult, ScriptSymbolCacheError>,
    {
        self.get_or_create_core(source_path.as_ref(), true, &mut index_factory)
    }

    fn get_or_create_core<F>(
        &self,
        source_path: &Path,
        include_dependencies: bool,
        symbol_factory: &mut F,
    ) -> Result<RsBlobSymbolCacheResult, ScriptSymbolCacheError>
    where
        F: FnMut() -> Result<ScriptSymbolParseResult, ScriptSymbolCacheError>,
    {
        let source_path = full_path(source_path)?;
        let parser_fingerprint = format!(
            "{}{}",
            BLOB_PARSER_FINGERPRINT,
            if include_dependencies {
                "-FULL"
            } else {
                "-SYMBOLS"
            }
        );

        // The source may be replaced while the reader is working. Recompute its
        // identity once and retry exactly once, matching the C# implementation.
        for attempt in 0..2 {
            let identity = compute_identity(&source_path)?;
            let schema_version = CACHE_SCHEMA_VERSION.to_string();
            let source_length = identity.length.to_string();
            let cache_key = compute_composite_hash(&[
                schema_version.as_str(),
                source_length.as_str(),
                identity.sha256.as_str(),
                parser_fingerprint.as_str(),
            ]);
            let cache_path = self.cache_directory.join(format!("{cache_key}.json"));
            let key_lock = self.lock_for(&cache_key);
            let _guard = key_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if let Some((symbols, dependencies)) =
                try_read(&cache_path, &identity, &parser_fingerprint)
            {
                return Ok(RsBlobSymbolCacheResult {
                    symbols,
                    cache_hit: true,
                    source_sha256: identity.sha256,
                    dependencies,
                });
            }

            let parsed = symbol_factory()?;
            let symbols = normalize_symbols(parsed.symbols)?;
            let dependencies = normalize_dependencies(parsed.dependencies)?;
            let after_parse = compute_identity(&source_path)?;

            if after_parse != identity {
                if attempt == 0 {
                    continue;
                }
                return Err(ScriptSymbolCacheError::Io(
                    "The script source changed while its symbols were being indexed.".to_owned(),
                ));
            }

            let entry = ScriptSymbolCacheEntry {
                schema_version: CACHE_SCHEMA_VERSION,
                source_length: identity.length,
                source_sha256: identity.sha256.clone(),
                parser_fingerprint,
                symbols_sha256: compute_symbols_sha256(&symbols)?,
                symbols: Some(symbols.clone()),
                dependencies: Some(dependencies.clone()),
                dependencies_sha256: compute_dependencies_sha256(&dependencies)?,
            };
            // A cache write is optional. The successful parse remains usable.
            let _ = try_write_atomically(&cache_path, &entry);

            return Ok(RsBlobSymbolCacheResult {
                symbols,
                cache_hit: false,
                source_sha256: identity.sha256,
                dependencies,
            });
        }

        Err(ScriptSymbolCacheError::Io(
            "The script source could not be indexed from a stable snapshot.".to_owned(),
        ))
    }

    fn lock_for(&self, cache_key: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .cache_key_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            locks
                .entry(cache_key.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceIdentity {
    length: i64,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ScriptSymbolCacheEntry {
    schema_version: i32,
    source_length: i64,
    source_sha256: String,
    parser_fingerprint: String,
    symbols_sha256: String,
    #[serde(default = "default_symbols")]
    symbols: Option<Vec<ScriptSemanticSymbol>>,
    dependencies: Option<BlobDependencyMetadata>,
    dependencies_sha256: String,
}

fn default_symbols() -> Option<Vec<ScriptSemanticSymbol>> {
    Some(Vec::new())
}

fn full_path(path: &Path) -> Result<PathBuf, ScriptSymbolCacheError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn compute_identity(path: &Path) -> Result<SourceIdentity, ScriptSymbolCacheError> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let length = i64::try_from(length).map_err(|_| {
        ScriptSymbolCacheError::InvalidData(
            "The script source is too large to be indexed.".to_owned(),
        )
    })?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(SourceIdentity {
        length,
        sha256: digest_hex(hash.finalize()),
    })
}

fn normalize_symbols(
    symbols: Vec<ScriptSemanticSymbol>,
) -> Result<Vec<ScriptSemanticSymbol>, ScriptSymbolCacheError> {
    let mut normalized = Vec::<ScriptSemanticSymbol>::new();
    let mut positions = HashMap::<String, usize>::new();

    for mut symbol in symbols {
        if symbol.key.trim().is_empty() {
            return Err(ScriptSymbolCacheError::InvalidData(
                "Invalid cached script symbol.".to_owned(),
            ));
        }
        if let Some(member) = symbol.member.as_ref() {
            if member.owner.trim().is_empty()
                || member.name.trim().is_empty()
                || !member
                    .key()
                    .map_err(|error| ScriptSymbolCacheError::InvalidData(error.to_string()))?
                    .eq_ignore_ascii_case(&symbol.key)
                || member.kind() != symbol.kind
            {
                return Err(ScriptSymbolCacheError::InvalidData(
                    "Invalid cached scoped member.".to_owned(),
                ));
            }
            normalize_type(&member.type_name)
                .map_err(|error| ScriptSymbolCacheError::InvalidData(error.to_string()))?;
        }

        let key = symbol.key.to_uppercase();
        if let Some(index) = positions.get(&key).copied() {
            let existing = &mut normalized[index];
            existing.kind = ScriptSymbolKind::from_bits(existing.kind.bits() | symbol.kind.bits());
            // GroupBy(...).Last().Member in the C# implementation, including a
            // final null member replacing an earlier non-null member.
            existing.member = symbol.member.take();
        } else {
            positions.insert(key, normalized.len());
            normalized.push(symbol);
        }
    }

    normalized.sort_by(|left, right| ordinal_ignore_case_cmp(&left.key, &right.key));
    Ok(normalized)
}

fn normalize_dependencies(
    mut value: BlobDependencyMetadata,
) -> Result<BlobDependencyMetadata, ScriptSymbolCacheError> {
    if value.types.iter().any(|item| item.trim().is_empty())
        || value
            .requirements
            .iter()
            .any(|item| item.key.trim().is_empty())
    {
        return Err(ScriptSymbolCacheError::InvalidData(
            "The script-symbol cache contains invalid dependency metadata.".to_owned(),
        ));
    }

    value
        .types
        .sort_by(|left, right| ordinal_ignore_case_cmp(left, right));
    value
        .types
        .dedup_by(|left, right| left.to_uppercase() == right.to_uppercase());

    let mut seen_requirements = HashSet::new();
    value
        .requirements
        .retain(|item| seen_requirements.insert((item.key.clone(), item.kind)));
    value.requirements.sort_by(|left, right| {
        ordinal_ignore_case_cmp(&left.key, &right.key)
            .then_with(|| (left.kind as u8).cmp(&(right.kind as u8)))
    });

    for definition in &value.enums {
        if definition.name.trim().is_empty()
            || definition
                .members
                .iter()
                .any(|member| member.name.trim().is_empty())
        {
            return Err(ScriptSymbolCacheError::InvalidData(
                "The script-symbol cache contains invalid enum metadata.".to_owned(),
            ));
        }
    }
    value
        .enums
        .sort_by(|left, right| ordinal_cmp(&left.name, &right.name));

    if value
        .type_parents
        .iter()
        .any(|parent| parent.name.trim().is_empty() || parent.parent.trim().is_empty())
    {
        return Err(ScriptSymbolCacheError::InvalidData(
            "Invalid cached class inheritance.".to_owned(),
        ));
    }
    let mut seen_parents = HashSet::new();
    value
        .type_parents
        .retain(|parent| seen_parents.insert((parent.name.clone(), parent.parent.clone())));
    value
        .type_parents
        .sort_by(|left, right| ordinal_cmp(&left.name, &right.name));

    Ok(value)
}

fn try_read(
    cache_path: &Path,
    expected_identity: &SourceIdentity,
    expected_parser_fingerprint: &str,
) -> Option<(Vec<ScriptSemanticSymbol>, BlobDependencyMetadata)> {
    if !cache_path.exists() {
        return None;
    }

    let result = (|| -> Result<_, ScriptSymbolCacheError> {
        let bytes = fs::read(cache_path)?;
        let entry: ScriptSymbolCacheEntry = serde_json::from_slice(&bytes)
            .map_err(|error| ScriptSymbolCacheError::InvalidData(error.to_string()))?;
        if entry.schema_version != CACHE_SCHEMA_VERSION
            || entry.source_length != expected_identity.length
            || entry.source_sha256 != expected_identity.sha256
            || entry.parser_fingerprint != expected_parser_fingerprint
        {
            return Err(ScriptSymbolCacheError::InvalidData(
                "The script-symbol cache identity does not match.".to_owned(),
            ));
        }

        let symbols = normalize_symbols(entry.symbols.ok_or_else(|| {
            ScriptSymbolCacheError::InvalidData(
                "The script-symbol cache contains no symbol list.".to_owned(),
            )
        })?)?;
        let dependencies = normalize_dependencies(entry.dependencies.ok_or_else(|| {
            ScriptSymbolCacheError::InvalidData(
                "The script-symbol cache contains no dependency metadata.".to_owned(),
            )
        })?)?;

        if entry.symbols_sha256 != compute_symbols_sha256(&symbols)?
            || entry.dependencies_sha256 != compute_dependencies_sha256(&dependencies)?
        {
            return Err(ScriptSymbolCacheError::InvalidData(
                "The script-symbol cache integrity check failed.".to_owned(),
            ));
        }
        Ok((symbols, dependencies))
    })();

    match result {
        Ok(value) => Some(value),
        Err(_) => {
            delete_invalid_entry(cache_path);
            None
        }
    }
}

fn try_write_atomically(cache_path: &Path, entry: &ScriptSymbolCacheEntry) -> io::Result<()> {
    let parent = cache_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let sequence = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = cache_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("script-symbol-cache.json");
    let temporary = parent.join(format!(
        ".{file_name}.{}.{}.{}.tmp",
        std::process::id(),
        timestamp,
        sequence
    ));

    let result = (|| -> io::Result<()> {
        let bytes = serde_json::to_vec(entry)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);

        #[cfg(windows)]
        if cache_path.exists() {
            fs::remove_file(cache_path)?;
        }
        fs::rename(&temporary, cache_path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn delete_invalid_entry(cache_path: &Path) {
    let _ = fs::remove_file(cache_path);
}

fn compute_symbols_sha256(
    symbols: &[ScriptSemanticSymbol],
) -> Result<String, ScriptSymbolCacheError> {
    let mut hash = Sha256::new();
    for symbol in symbols {
        if symbol.key.trim().is_empty() {
            return Err(ScriptSymbolCacheError::InvalidData(
                "The script-symbol cache contains an empty key.".to_owned(),
            ));
        }
        let key_bytes = symbol.key.as_bytes();
        let key_length = i32::try_from(key_bytes.len()).map_err(|_| {
            ScriptSymbolCacheError::InvalidData(
                "A script-symbol key is too large to cache.".to_owned(),
            )
        })?;
        hash.update(key_length.to_le_bytes());
        hash.update(key_bytes);
        hash.update((symbol.kind.bits() as i32).to_le_bytes());
        hash.update(serialize_json(&symbol.member)?.as_bytes());
    }
    Ok(digest_hex(hash.finalize()))
}

fn compute_dependencies_sha256(
    dependencies: &BlobDependencyMetadata,
) -> Result<String, ScriptSymbolCacheError> {
    let serialized = serialize_json(dependencies)?;
    Ok(digest_hex(Sha256::digest(serialized.as_bytes())))
}

fn compute_composite_hash(values: &[&str]) -> String {
    digest_hex(Sha256::digest(values.join("\n").as_bytes()))
}

/// A `serde_json` formatter that escapes strings exactly like the C#
/// `System.Text.Json` default encoder, so the serialized bytes match the
/// reference byte-for-byte (the double quote itself becomes `\u0022`).
#[derive(Default)]
struct SystemTextJsonFormatter;

impl serde_json::ser::Formatter for SystemTextJsonFormatter {
    // serde only routes the minimal JSON escapes through `write_char_escape`;
    // everything else arrives as a plain fragment, so the HTML-sensitive and
    // non-ASCII escaping happens there.
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> std::io::Result<()>
    where
        W: ?Sized + std::io::Write,
    {
        for character in fragment.chars() {
            match character {
                '\'' => writer.write_all(b"\\u0027")?,
                '&' => writer.write_all(b"\\u0026")?,
                '+' => writer.write_all(b"\\u002B")?,
                '<' => writer.write_all(b"\\u003C")?,
                '>' => writer.write_all(b"\\u003E")?,
                '`' => writer.write_all(b"\\u0060")?,
                character if (character as u32) >= 0x7F => {
                    let mut units = [0u16; 2];
                    for unit in character.encode_utf16(&mut units) {
                        write!(writer, "\\u{unit:04X}")?;
                    }
                }
                character => write!(writer, "{character}")?,
            }
        }
        Ok(())
    }

    fn write_char_escape<W>(
        &mut self,
        writer: &mut W,
        char_escape: serde_json::ser::CharEscape,
    ) -> std::io::Result<()>
    where
        W: ?Sized + std::io::Write,
    {
        use serde_json::ser::CharEscape::*;
        match char_escape {
            Quote => writer.write_all(b"\\u0022"),
            ReverseSolidus => writer.write_all(b"\\\\"),
            Backspace => writer.write_all(b"\\b"),
            FormFeed => writer.write_all(b"\\f"),
            LineFeed => writer.write_all(b"\\n"),
            CarriageReturn => writer.write_all(b"\\r"),
            Tab => writer.write_all(b"\\t"),
            AsciiControl(byte) => write!(writer, "\\u00{:02X}", byte),
            Solidus => writer.write_all(b"/"),
        }
    }
}

/// Serialize with the C# System.Text.Json escaping, matching the bytes the
/// reference writes into cache files and hashes.
fn serialize_json<T: Serialize>(value: &T) -> Result<String, ScriptSymbolCacheError> {
    let mut buffer = Vec::new();
    {
        let mut serializer =
            serde_json::Serializer::with_formatter(&mut buffer, SystemTextJsonFormatter);
        value
            .serialize(&mut serializer)
            .map_err(|error| ScriptSymbolCacheError::InvalidData(error.to_string()))?;
    }
    Ok(String::from_utf8(buffer)
        .map_err(|error| ScriptSymbolCacheError::InvalidData(error.to_string()))?)
}

fn digest_hex(bytes: impl AsRef<[u8]>) -> String {
    bytes
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_uppercase()
        .encode_utf16()
        .cmp(right.to_uppercase().encode_utf16())
}

fn ordinal_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_dependency_analysis::{
        BlobDependencyEnumDefinition, BlobDependencyRequirement, BlobDependencyRequirementKind,
        BlobDependencyTypeParent,
    };
    use std::sync::atomic::{AtomicUsize, Ordering as TestOrdering};
    use std::thread;
    use std::time::Duration;

    static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(1);

    fn temporary_directory(label: &str) -> PathBuf {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "smr-script-symbol-cache-{label}-{}-{sequence}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn symbol(key: &str, kind: ScriptSymbolKind) -> ScriptSemanticSymbol {
        ScriptSemanticSymbol::new(key, kind)
    }

    fn source(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
    }

    fn cache(root: &Path) -> RsBlobSymbolCache {
        RsBlobSymbolCache::new(root.join("cache")).unwrap()
    }

    #[test]
    fn cache_miss_is_persisted_and_the_second_request_is_a_hit() {
        let root = temporary_directory("miss-hit");
        let source_path = root.join("precompiled.rsblob");
        source(&source_path, b"blob-a");
        let cache = cache(&root);
        let calls = AtomicUsize::new(0);

        let first = cache
            .get_or_create(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(vec![symbol(
                    "Classes\\Actor",
                    ScriptSymbolKind::STRUCT_DEFINITION,
                )])
            })
            .unwrap();
        let second = cache
            .get_or_create(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(Vec::new())
            })
            .unwrap();

        assert!(!first.cache_hit);
        assert!(second.cache_hit);
        assert_eq!(first.source_sha256, second.source_sha256);
        assert_eq!(second.symbols, first.symbols);
        assert_eq!(calls.load(TestOrdering::SeqCst), 1);
    }

    #[test]
    fn source_sha256_matches_the_standard_sha256_digest() {
        let root = temporary_directory("sha");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"abc");
        let result = cache(&root)
            .get_or_create(&source_path, || Ok(Vec::new()))
            .unwrap();
        assert_eq!(
            result.source_sha256,
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn changing_source_bytes_invalidates_the_previous_entry() {
        let root = temporary_directory("invalidate");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"before");
        let cache = cache(&root);
        let calls = AtomicUsize::new(0);
        cache
            .get_or_create(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(vec![symbol("Before", ScriptSymbolKind::GLOBAL_FUNCTION)])
            })
            .unwrap();
        source(&source_path, b"after!");
        let result = cache
            .get_or_create(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(vec![symbol("After", ScriptSymbolKind::GLOBAL_FUNCTION)])
            })
            .unwrap();
        assert!(!result.cache_hit);
        assert_eq!(result.symbols[0].key, "After");
        assert_eq!(calls.load(TestOrdering::SeqCst), 2);
    }

    #[test]
    fn source_change_during_parse_retries_once_against_a_stable_snapshot() {
        let root = temporary_directory("retry");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"initial");
        let cache = cache(&root);
        let calls = AtomicUsize::new(0);
        let result = cache
            .get_or_create(&source_path, || {
                let attempt = calls.fetch_add(1, TestOrdering::SeqCst);
                if attempt == 0 {
                    let mut bytes = fs::read(&source_path).unwrap();
                    bytes.extend_from_slice(b"-changed");
                    fs::write(&source_path, bytes).unwrap();
                    Ok(vec![symbol("Stale", ScriptSymbolKind::GLOBAL_FUNCTION)])
                } else {
                    Ok(vec![symbol("Stable", ScriptSymbolKind::GLOBAL_FUNCTION)])
                }
            })
            .unwrap();
        assert_eq!(calls.load(TestOrdering::SeqCst), 2);
        assert_eq!(result.symbols[0].key, "Stable");
        assert_eq!(
            result.source_sha256,
            digest_hex(Sha256::digest(fs::read(source_path).unwrap()))
        );
    }

    #[test]
    fn symbol_only_and_full_dependency_modes_use_distinct_fingerprints() {
        let root = temporary_directory("fingerprints");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"same bytes");
        let cache = cache(&root);
        let calls = AtomicUsize::new(0);
        for _ in 0..2 {
            cache
                .get_or_create(&source_path, || {
                    calls.fetch_add(1, TestOrdering::SeqCst);
                    Ok(Vec::new())
                })
                .unwrap();
        }
        for _ in 0..2 {
            cache
                .get_or_create_index(&source_path, || {
                    calls.fetch_add(1, TestOrdering::SeqCst);
                    Ok(ScriptSymbolParseResult::default())
                })
                .unwrap();
        }
        assert_eq!(calls.load(TestOrdering::SeqCst), 2);
    }

    #[test]
    fn duplicate_symbol_keys_combine_flags_and_keep_the_last_member() {
        let first = ScriptSemanticSymbol {
            key: "Fields\\Actor\\Health".to_owned(),
            kind: ScriptSymbolKind::FIELD_DEFINITION,
            member: None,
        };
        let last = ScriptSemanticSymbol {
            key: "fields\\actor\\health".to_owned(),
            kind: ScriptSymbolKind::ADDED_FIELD,
            member: None,
        };
        let values = normalize_symbols(vec![first, last]).unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].key, "Fields\\Actor\\Health");
        assert_eq!(
            values[0].kind,
            ScriptSymbolKind::FIELD_DEFINITION | ScriptSymbolKind::ADDED_FIELD
        );
        assert_eq!(values[0].member, None);
    }

    #[test]
    fn normalized_symbols_are_sorted_case_insensitively() {
        let values = normalize_symbols(vec![
            symbol("Zed", ScriptSymbolKind::GLOBAL_FUNCTION),
            symbol("alpha", ScriptSymbolKind::GLOBAL_FUNCTION),
            symbol("Beta", ScriptSymbolKind::GLOBAL_FUNCTION),
        ])
        .unwrap();
        assert_eq!(
            values
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "Beta", "Zed"]
        );
    }

    #[test]
    fn dependency_types_are_case_insensitively_deduplicated_and_sorted() {
        let value = BlobDependencyMetadata {
            types: vec!["zType".to_owned(), "Actor".to_owned(), "actor".to_owned()],
            ..BlobDependencyMetadata::default()
        };
        let normalized = normalize_dependencies(value).unwrap();
        assert_eq!(normalized.types, vec!["Actor", "zType"]);
    }

    #[test]
    fn dependency_requirements_are_exactly_deduplicated_and_sorted_by_key_then_kind() {
        let value = BlobDependencyMetadata {
            requirements: vec![
                BlobDependencyRequirement {
                    key: "z".to_owned(),
                    kind: BlobDependencyRequirementKind::Function,
                },
                BlobDependencyRequirement {
                    key: "A".to_owned(),
                    kind: BlobDependencyRequirementKind::Type,
                },
                BlobDependencyRequirement {
                    key: "A".to_owned(),
                    kind: BlobDependencyRequirementKind::BaseClass,
                },
                BlobDependencyRequirement {
                    key: "A".to_owned(),
                    kind: BlobDependencyRequirementKind::Type,
                },
                BlobDependencyRequirement {
                    key: "a".to_owned(),
                    kind: BlobDependencyRequirementKind::Type,
                },
            ],
            ..BlobDependencyMetadata::default()
        };
        let normalized = normalize_dependencies(value).unwrap();
        assert_eq!(normalized.requirements.len(), 4);
        assert_eq!(
            normalized.requirements[0].kind,
            BlobDependencyRequirementKind::BaseClass
        );
        assert_eq!(
            normalized.requirements[1].kind,
            BlobDependencyRequirementKind::Type
        );
        assert_eq!(normalized.requirements[2].key, "a");
    }

    #[test]
    fn enum_definitions_sort_by_ordinal_name_and_preserve_member_order() {
        let value = BlobDependencyMetadata {
            enums: vec![
                BlobDependencyEnumDefinition {
                    name: "Zed".to_owned(),
                    members: Vec::new(),
                },
                BlobDependencyEnumDefinition {
                    name: "Alpha".to_owned(),
                    members: Vec::new(),
                },
            ],
            ..BlobDependencyMetadata::default()
        };
        let normalized = normalize_dependencies(value).unwrap();
        assert_eq!(normalized.enums[0].name, "Alpha");
        assert_eq!(normalized.enums[1].name, "Zed");
    }

    #[test]
    fn duplicate_type_parent_records_are_removed_without_case_folding() {
        let value = BlobDependencyMetadata {
            type_parents: vec![
                BlobDependencyTypeParent {
                    name: "Actor".to_owned(),
                    parent: "Entity".to_owned(),
                },
                BlobDependencyTypeParent {
                    name: "Actor".to_owned(),
                    parent: "Entity".to_owned(),
                },
                BlobDependencyTypeParent {
                    name: "actor".to_owned(),
                    parent: "Entity".to_owned(),
                },
            ],
            ..BlobDependencyMetadata::default()
        };
        let normalized = normalize_dependencies(value).unwrap();
        assert_eq!(normalized.type_parents.len(), 2);
    }

    #[test]
    fn invalid_member_key_or_kind_is_rejected() {
        let mut value = symbol("Fields\\Actor\\Health", ScriptSymbolKind::FIELD_DEFINITION);
        value.member = Some(ScopedScriptMember {
            owner: "Actor".to_owned(),
            name: "Speed".to_owned(),
            type_name: "int".to_owned(),
            flags: 0,
            binding: String::new(),
            value: String::new(),
            is_default: false,
            is_annotation: false,
        });
        assert!(normalize_symbols(vec![value]).is_err());
    }

    #[test]
    fn cache_entry_with_modified_symbols_digest_is_discarded_and_reparsed() {
        let root = temporary_directory("tamper");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"tamper me");
        let cache = cache(&root);
        cache
            .get_or_create(&source_path, || {
                Ok(vec![symbol("Original", ScriptSymbolKind::GLOBAL_FUNCTION)])
            })
            .unwrap();
        let cache_file = fs::read_dir(root.join("cache"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut entry: serde_json::Value =
            serde_json::from_slice(&fs::read(&cache_file).unwrap()).unwrap();
        entry["SymbolsSha256"] = serde_json::Value::String("00".repeat(32));
        fs::write(&cache_file, serde_json::to_vec(&entry).unwrap()).unwrap();
        let calls = AtomicUsize::new(0);
        let result = cache
            .get_or_create(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(vec![symbol("Reparsed", ScriptSymbolKind::GLOBAL_FUNCTION)])
            })
            .unwrap();
        assert!(!result.cache_hit);
        assert_eq!(result.symbols[0].key, "Reparsed");
        assert_eq!(calls.load(TestOrdering::SeqCst), 1);
    }

    #[test]
    fn malformed_json_cache_entry_is_a_miss_not_a_parse_failure() {
        let root = temporary_directory("malformed");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"malformed cache");
        let cache = cache(&root);
        cache
            .get_or_create(&source_path, || Ok(Vec::new()))
            .unwrap();
        let cache_file = fs::read_dir(root.join("cache"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        fs::write(&cache_file, b"{not-json").unwrap();
        let calls = AtomicUsize::new(0);
        let result = cache
            .get_or_create(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(Vec::new())
            })
            .unwrap();
        assert!(!result.cache_hit);
        assert_eq!(calls.load(TestOrdering::SeqCst), 1);
    }

    #[test]
    fn missing_dependency_metadata_in_a_cache_entry_is_rejected() {
        let root = temporary_directory("missing-deps");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"metadata");
        let cache = cache(&root);
        cache
            .get_or_create_index(&source_path, || Ok(ScriptSymbolParseResult::default()))
            .unwrap();
        let cache_file = fs::read_dir(root.join("cache"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut entry: serde_json::Value =
            serde_json::from_slice(&fs::read(&cache_file).unwrap()).unwrap();
        entry["Dependencies"] = serde_json::Value::Null;
        fs::write(&cache_file, serde_json::to_vec(&entry).unwrap()).unwrap();
        let calls = AtomicUsize::new(0);
        let result = cache
            .get_or_create_index(&source_path, || {
                calls.fetch_add(1, TestOrdering::SeqCst);
                Ok(ScriptSymbolParseResult::default())
            })
            .unwrap();
        assert!(!result.cache_hit);
        assert_eq!(calls.load(TestOrdering::SeqCst), 1);
    }

    #[test]
    fn failed_cache_writes_do_not_discard_successful_parse_results() {
        let root = temporary_directory("write-failure");
        let source_path = root.join("source.rsblob");
        let cache_directory = root.join("not-a-directory");
        source(&source_path, b"cache writes are optional");
        fs::write(&cache_directory, b"file").unwrap();
        let cache = RsBlobSymbolCache::new(&cache_directory).unwrap();
        let calls = AtomicUsize::new(0);
        for _ in 0..2 {
            let result = cache
                .get_or_create(&source_path, || {
                    calls.fetch_add(1, TestOrdering::SeqCst);
                    Ok(vec![symbol(
                        "StillAvailable",
                        ScriptSymbolKind::GLOBAL_FUNCTION,
                    )])
                })
                .unwrap();
            assert!(!result.cache_hit);
            assert_eq!(result.symbols[0].key, "StillAvailable");
        }
        assert_eq!(calls.load(TestOrdering::SeqCst), 2);
    }

    #[test]
    fn concurrent_requests_for_the_same_identity_parse_only_once() {
        let root = temporary_directory("concurrent");
        let source_path = root.join("source.rsblob");
        source(&source_path, b"one concurrent parse");
        let cache = Arc::new(cache(&root));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for _ in 0..6 {
            let cache = Arc::clone(&cache);
            let calls = Arc::clone(&calls);
            let source_path = source_path.clone();
            threads.push(thread::spawn(move || {
                cache
                    .get_or_create(source_path, || {
                        calls.fetch_add(1, TestOrdering::SeqCst);
                        thread::sleep(Duration::from_millis(30));
                        Ok(vec![symbol("Shared", ScriptSymbolKind::GLOBAL_FUNCTION)])
                    })
                    .unwrap()
            }));
        }
        for thread in threads {
            assert_eq!(thread.join().unwrap().symbols[0].key, "Shared");
        }
        assert_eq!(calls.load(TestOrdering::SeqCst), 1);
    }

    #[test]
    fn cached_json_uses_csharp_pascal_case_and_numeric_enum_values() {
        let value = ScriptSemanticSymbol {
            key: "Fields\\Actor\\Health".to_owned(),
            kind: ScriptSymbolKind::FIELD_DEFINITION,
            member: Some(ScopedScriptMember {
                owner: "Actor".to_owned(),
                name: "Health".to_owned(),
                type_name: "int".to_owned(),
                flags: 7,
                binding: String::new(),
                value: String::new(),
                is_default: false,
                is_annotation: false,
            }),
        };
        assert_eq!(
            serialize_json(&value).unwrap(),
            // The formatter escapes every double quote, matching the bytes
            // C# System.Text.Json writes into the cache entry.
            r#"{"Key":"Fields\\Actor\\Health","Kind":512,"Member":{"Owner":"Actor","Name":"Health","Type":"int","Flags":7,"Binding":"","Value":"","IsDefault":false,"IsAnnotation":false}}"#
        );
    }

    #[test]
    fn dotnet_json_escaping_matches_scoped_member_contract_for_unicode_and_html() {
        assert_eq!(
            serialize_json(&serde_json::json!({ "Name": "é<>&'😀" })).unwrap(),
            r#"{"Name":"\u00E9\u003C\u003E\u0026\u0027\uD83D\uDE00"}"#
        );
    }

    #[test]
    fn requirement_kind_serializes_as_the_csharp_numeric_enum() {
        let value = BlobDependencyRequirement {
            key: "Functions\\Global\\Run".to_owned(),
            kind: BlobDependencyRequirementKind::Function,
        };
        assert_eq!(
            serialize_json(&value).unwrap(),
            r#"{"Key":"Functions\\Global\\Run","Kind":2}"#
        );
        assert!(serde_json::from_str::<BlobDependencyRequirement>(
            r#"{\u0022Key\u0022:\u0022x\u0022,\u0022Kind\u0022:9}"#
        )
        .is_err());
    }
}
