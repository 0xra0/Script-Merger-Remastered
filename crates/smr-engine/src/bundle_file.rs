//! POTATO70 bundle index reading and resource extraction.
//!
//! This is the native Rust counterpart of `PotatoBundleIndexReader` and the
//! file-oriented portion of `RemasteredBundleFile`. The index reader accepts
//! both observed record layouts, validates every path/range before accepting a
//! layout, and keeps resource extraction bounded by the original 512 MiB cap.

use flate2::read::ZlibDecoder;
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

const HEADER_SIZE: u64 = 32;
const NAME_SIZE: usize = 256;
pub const MAXIMUM_RESOURCE_SIZE: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemasteredBundleEntry {
    pub path: String,
    pub offset: i64,
    pub length: i32,
    pub packed_length: i32,
    pub crc: u32,
    pub codec: u32,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemasteredBundleResource {
    pub path: String,
    pub content: Vec<u8>,
}

#[derive(Debug)]
pub enum BundleFileError {
    Io(io::Error),
    InvalidArgument(String),
    InvalidData(String),
    NotFound(String),
    UnsupportedCodec { resource_path: String, codec: u32 },
    OutputPathEscapes,
}

impl fmt::Display for BundleFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::InvalidArgument(message)
            | Self::InvalidData(message)
            | Self::NotFound(message) => formatter.write_str(message),
            Self::UnsupportedCodec {
                resource_path,
                codec,
            } => write!(
                formatter,
                "Bundle resource '{resource_path}' uses unsupported compression codec {codec}."
            ),
            Self::OutputPathEscapes => {
                formatter.write_str("The extracted resource would escape its output directory.")
            }
        }
    }
}

impl std::error::Error for BundleFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for BundleFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Clone, Copy)]
struct RecordLayout {
    record_size: usize,
    offset_offset: usize,
    offset_is_64_bit: bool,
    length_offset: usize,
    packed_length_offset: usize,
    crc_offset: usize,
    codec_offset: usize,
    flags_offset: Option<usize>,
}

const RECORD_LAYOUTS: [RecordLayout; 2] = [
    RecordLayout {
        record_size: 304,
        offset_offset: 272,
        offset_is_64_bit: true,
        length_offset: 280,
        packed_length_offset: 284,
        crc_offset: 288,
        codec_offset: 292,
        flags_offset: Some(296),
    },
    RecordLayout {
        record_size: 320,
        offset_offset: 284,
        offset_is_64_bit: false,
        length_offset: 276,
        packed_length_offset: 280,
        crc_offset: 312,
        codec_offset: 316,
        flags_offset: None,
    },
];

/// `PotatoBundleIndexReader.NormalizeResourcePath`.
///
/// Bundle paths are stored with Windows separators regardless of the host.
/// Rooted paths, drive-relative paths, empty components, `.` and `..` are
/// rejected before they can be used for extraction.
pub fn normalize_resource_path(resource_path: &str) -> Result<String, BundleFileError> {
    if resource_path.trim().is_empty() {
        return Err(BundleFileError::InvalidArgument(
            "A bundle resource path is required.".to_owned(),
        ));
    }

    let normalized = resource_path.trim().replace('/', "\\");
    let bytes = normalized.as_bytes();
    let has_drive_prefix = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';

    if normalized.starts_with('\\')
        || has_drive_prefix
        || normalized
            .split('\\')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(BundleFileError::InvalidArgument(
            "The bundle resource path must be a safe relative path.".to_owned(),
        ));
    }

    Ok(normalized)
}

/// `PotatoBundleIndexReader.ReadIndex(Stream, description)`.
pub fn read_index_from<R: Read + Seek>(
    stream: &mut R,
    description: &str,
) -> Result<Vec<RemasteredBundleEntry>, BundleFileError> {
    let stream_length = stream.seek(SeekFrom::End(0))?;
    if stream_length < HEADER_SIZE {
        return Err(BundleFileError::InvalidData(format!(
            "'{description}' is too small to be a Remastered bundle."
        )));
    }

    stream.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; HEADER_SIZE as usize];
    stream.read_exact(&mut header)?;
    if &header[..8] != b"POTATO70" {
        return Err(BundleFileError::InvalidData(format!(
            "'{description}' does not have a POTATO70 bundle signature."
        )));
    }

    let table_size = read_u32(&header, 16);
    let table_end = HEADER_SIZE + u64::from(table_size);
    if table_size == 0 || table_end > stream_length {
        return Err(BundleFileError::InvalidData(format!(
            "'{description}' has an invalid Remastered bundle record table."
        )));
    }

    let mut valid_indexes = Vec::new();
    for layout in RECORD_LAYOUTS {
        if !table_size.is_multiple_of(layout.record_size as u32) {
            continue;
        }
        stream.seek(SeekFrom::Start(HEADER_SIZE))?;
        match read_index_for_layout(stream, stream_length, table_size, layout) {
            Ok(entries) => valid_indexes.push(entries),
            Err(BundleFileError::InvalidData(_)) | Err(BundleFileError::InvalidArgument(_)) => {
                // The other unmarked record layout may still validate.
            }
            Err(BundleFileError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                // The other unmarked record layout may still validate.
            }
            Err(error) => return Err(error),
        }
    }

    match valid_indexes.len() {
        1 => Ok(valid_indexes.remove(0)),
        count if count > 1 => Err(BundleFileError::InvalidData(format!(
            "'{description}' has an ambiguous Remastered bundle record layout."
        ))),
        _ => Err(BundleFileError::InvalidData(format!(
            "'{description}' does not use a supported 304-byte or 320-byte Remastered bundle record layout."
        ))),
    }
}

/// `PotatoBundleIndexReader.ReadIndex(string)` and `RemasteredBundleFile.ReadIndex(string)`.
pub fn read_index(
    bundle_path: impl AsRef<Path>,
) -> Result<Vec<RemasteredBundleEntry>, BundleFileError> {
    let bundle_path = bundle_path.as_ref();
    if bundle_path.as_os_str().is_empty() || bundle_path.to_string_lossy().trim().is_empty() {
        return Err(BundleFileError::InvalidArgument(
            "A bundle path is required.".to_owned(),
        ));
    }
    let full_path = absolute_lexical_path(bundle_path)?;
    let mut stream = File::open(&full_path)?;
    read_index_from(&mut stream, &full_path.to_string_lossy())
}

/// `RemasteredBundleFile.ListPaths`.
pub fn list_paths(bundle_path: impl AsRef<Path>) -> Result<Vec<String>, BundleFileError> {
    Ok(read_index(bundle_path)?
        .into_iter()
        .map(|entry| entry.path)
        .collect())
}

/// `RemasteredBundleFile.ReadResources`.
///
/// Results follow bundle index order, not the order of the requested paths.
pub fn read_resources<I, S>(
    bundle_path: impl AsRef<Path>,
    resource_paths: I,
) -> Result<Vec<RemasteredBundleResource>, BundleFileError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let bundle_path = bundle_path.as_ref();
    if bundle_path.as_os_str().is_empty() {
        return Err(BundleFileError::InvalidArgument(
            "A bundle path is required.".to_owned(),
        ));
    }
    let bundle_path = absolute_lexical_path(bundle_path)?;
    let requested: HashSet<String> = resource_paths
        .into_iter()
        .map(|path| {
            normalize_resource_path(path.as_ref()).map(|path| ordinal_ignore_case_key(&path))
        })
        .collect::<Result<_, _>>()?;

    if requested.is_empty() {
        return Ok(Vec::new());
    }

    let mut stream = File::open(&bundle_path)?;
    let entries = read_index_from(&mut stream, &bundle_path.to_string_lossy())?;
    let mut resources = Vec::new();

    for entry in entries {
        if !requested.contains(&ordinal_ignore_case_key(&entry.path)) {
            continue;
        }
        let content = read_entry_payload(&mut stream, &entry)?;
        resources.push(RemasteredBundleResource {
            path: entry.path,
            content,
        });
    }

    Ok(resources)
}

/// `RemasteredBundleFile.Extract`.
pub fn extract_resource(
    bundle_path: impl AsRef<Path>,
    resource_path: &str,
    output_directory: impl AsRef<Path>,
) -> Result<PathBuf, BundleFileError> {
    let normalized_path = normalize_resource_path(resource_path)?;
    let bundle_path = bundle_path.as_ref();
    if bundle_path.as_os_str().is_empty() {
        return Err(BundleFileError::InvalidArgument(
            "A bundle path is required.".to_owned(),
        ));
    }
    let bundle_path = absolute_lexical_path(bundle_path)?;
    let entries = read_index(&bundle_path)?;
    let entry = entries
        .into_iter()
        .find(|candidate| ordinal_ignore_case_eq(&candidate.path, &normalized_path))
        .ok_or_else(|| {
            BundleFileError::NotFound(format!(
                "The resource '{normalized_path}' is not present in the bundle."
            ))
        })?;

    let mut stream = File::open(&bundle_path)?;
    let unpacked = read_entry_payload(&mut stream, &entry)?;
    let output_path = get_output_path(output_directory.as_ref(), &normalized_path)?;
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut output = File::create(&output_path)?;
    output.write_all(&unpacked)?;
    output.flush()?;

    Ok(output_path)
}

fn read_index_for_layout<R: Read + Seek>(
    stream: &mut R,
    stream_length: u64,
    table_size: u32,
    layout: RecordLayout,
) -> Result<Vec<RemasteredBundleEntry>, BundleFileError> {
    let record_count = (table_size as usize) / layout.record_size;
    let mut entries = Vec::new();
    entries.try_reserve(record_count).map_err(|error| {
        BundleFileError::InvalidData(format!("Unable to allocate bundle index: {error}"))
    })?;
    let mut paths = HashSet::new();
    let mut record = vec![0u8; layout.record_size];
    let table_end = HEADER_SIZE + u64::from(table_size);

    for index in 0..record_count {
        stream.read_exact(&mut record)?;
        let terminator = record[..NAME_SIZE]
            .iter()
            .position(|byte| *byte == 0)
            .filter(|terminator| *terminator > 0)
            .ok_or_else(|| {
                BundleFileError::InvalidData(format!(
                    "Bundle record {index} has an empty or unterminated path."
                ))
            })?;
        let decoded_path = std::str::from_utf8(&record[..terminator]).map_err(|error| {
            BundleFileError::InvalidData(format!(
                "Bundle record {index} has an invalid UTF-8 path: {error}"
            ))
        })?;
        let path = normalize_resource_path(decoded_path).map_err(|error| {
            BundleFileError::InvalidData(format!(
                "Bundle record {index} has an invalid path: {error}"
            ))
        })?;

        if !paths.insert(ordinal_ignore_case_key(&path)) {
            return Err(BundleFileError::InvalidData(format!(
                "Bundle contains the resource path more than once: {path}"
            )));
        }

        let offset = if layout.offset_is_64_bit {
            let value = u64::from_le_bytes(
                record[layout.offset_offset..layout.offset_offset + 8]
                    .try_into()
                    .expect("fixed-width offset field"),
            );
            i64::try_from(value).map_err(|_| {
                BundleFileError::InvalidData(format!(
                    "Bundle record {index} has an offset outside the supported range."
                ))
            })?
        } else {
            i64::from(read_u32(&record, layout.offset_offset))
        };
        let length = checked_i32(read_u32(&record, layout.length_offset), index, "length")?;
        let packed_length = checked_i32(
            read_u32(&record, layout.packed_length_offset),
            index,
            "packed length",
        )?;
        let crc = read_u32(&record, layout.crc_offset);
        let codec = read_u32(&record, layout.codec_offset);
        let flags = layout
            .flags_offset
            .map(|offset| read_u32(&record, offset))
            .unwrap_or(0);
        let stored_length = if codec == 0 { length } else { packed_length };
        let payload_end = u64::try_from(offset)
            .ok()
            .and_then(|offset| offset.checked_add(stored_length as u64));

        if length < 0
            || packed_length < 0
            || offset < table_end as i64
            || payload_end.is_none_or(|end| end > stream_length)
        {
            return Err(BundleFileError::InvalidData(format!(
                "Bundle record {index} has invalid payload bounds."
            )));
        }

        entries.push(RemasteredBundleEntry {
            path,
            offset,
            length,
            packed_length,
            crc,
            codec,
            flags,
        });
    }

    Ok(entries)
}

fn read_entry_payload(
    stream: &mut File,
    entry: &RemasteredBundleEntry,
) -> Result<Vec<u8>, BundleFileError> {
    let length = entry.length as usize;
    let packed_length = entry.packed_length as usize;
    if length > MAXIMUM_RESOURCE_SIZE || (entry.codec != 0 && packed_length > MAXIMUM_RESOURCE_SIZE)
    {
        return Err(BundleFileError::InvalidData(format!(
            "Bundle resource '{}' exceeds the {} byte extraction limit.",
            entry.path, MAXIMUM_RESOURCE_SIZE
        )));
    }

    let stored_length = if entry.codec == 0 {
        length
    } else {
        packed_length
    };
    let mut packed = vec![0u8; stored_length];
    stream.seek(SeekFrom::Start(entry.offset as u64))?;
    stream.read_exact(&mut packed)?;

    let unpacked = match entry.codec {
        0 => packed,
        1 => inflate_zlib(&packed, length, &entry.path)?,
        4 | 5 => decode_lz4_block(&packed, length, &entry.path)?,
        codec => {
            return Err(BundleFileError::UnsupportedCodec {
                resource_path: entry.path.clone(),
                codec,
            })
        }
    };

    if unpacked.len() != length {
        return Err(BundleFileError::InvalidData(format!(
            "Bundle resource '{}' decoded to {} bytes; expected {}.",
            entry.path,
            unpacked.len(),
            length
        )));
    }

    Ok(unpacked)
}

fn inflate_zlib(
    packed: &[u8],
    expected_length: usize,
    resource_path: &str,
) -> Result<Vec<u8>, BundleFileError> {
    let decoder = ZlibDecoder::new(Cursor::new(packed));
    let mut limited = decoder.take(expected_length as u64 + 1);
    let mut output = Vec::with_capacity(expected_length);
    limited.read_to_end(&mut output).map_err(|error| {
        BundleFileError::InvalidData(format!(
            "Bundle resource '{resource_path}' contains invalid zlib data: {error}"
        ))
    })?;
    if output.len() != expected_length {
        return Err(BundleFileError::InvalidData(format!(
            "Bundle resource '{resource_path}' decoded to {} bytes; expected {expected_length}.",
            output.len()
        )));
    }
    Ok(output)
}

fn decode_lz4_block(
    source: &[u8],
    expected_length: usize,
    resource_path: &str,
) -> Result<Vec<u8>, BundleFileError> {
    let mut destination = vec![0u8; expected_length];
    let mut source_offset = 0usize;
    let mut destination_offset = 0usize;

    while source_offset < source.len() {
        let token = source[source_offset];
        source_offset += 1;
        let literal_length =
            read_extended_length(source, &mut source_offset, usize::from(token >> 4))?;
        ensure_available(source.len(), source_offset, literal_length, "LZ4 literal")?;
        ensure_available(
            destination.len(),
            destination_offset,
            literal_length,
            "LZ4 output",
        )?;
        destination[destination_offset..destination_offset + literal_length]
            .copy_from_slice(&source[source_offset..source_offset + literal_length]);
        source_offset += literal_length;
        destination_offset += literal_length;

        if source_offset == source.len() {
            break;
        }

        ensure_available(source.len(), source_offset, 2, "LZ4 match offset")?;
        let match_offset = usize::from(u16::from_le_bytes([
            source[source_offset],
            source[source_offset + 1],
        ]));
        source_offset += 2;

        if match_offset == 0 || match_offset > destination_offset {
            return Err(BundleFileError::InvalidData(format!(
                "Bundle resource '{resource_path}' contains an invalid LZ4 match offset."
            )));
        }

        let match_length =
            read_extended_length(source, &mut source_offset, usize::from(token & 0x0f))?
                .checked_add(4)
                .ok_or_else(|| {
                    BundleFileError::InvalidData("LZ4 match length overflowed.".to_owned())
                })?;
        ensure_available(
            destination.len(),
            destination_offset,
            match_length,
            "LZ4 output",
        )?;

        for _ in 0..match_length {
            destination[destination_offset] = destination[destination_offset - match_offset];
            destination_offset += 1;
        }
    }

    if destination_offset != destination.len() {
        return Err(BundleFileError::InvalidData(format!(
            "Bundle resource '{resource_path}' LZ4 payload ended before the declared resource length."
        )));
    }

    Ok(destination)
}

fn read_extended_length(
    source: &[u8],
    offset: &mut usize,
    initial_length: usize,
) -> Result<usize, BundleFileError> {
    if initial_length != 15 {
        return Ok(initial_length);
    }

    let mut length = initial_length;
    loop {
        ensure_available(source.len(), *offset, 1, "LZ4 length")?;
        let extension = usize::from(source[*offset]);
        *offset += 1;
        length = length.checked_add(extension).ok_or_else(|| {
            BundleFileError::InvalidData("LZ4 extended length overflowed.".to_owned())
        })?;
        if extension != usize::from(u8::MAX) {
            return Ok(length);
        }
    }
}

fn ensure_available(
    total_length: usize,
    offset: usize,
    count: usize,
    description: &str,
) -> Result<(), BundleFileError> {
    if offset > total_length || count > total_length - offset {
        return Err(BundleFileError::InvalidData(format!(
            "The bundle contains a truncated or invalid {description} sequence."
        )));
    }
    Ok(())
}

fn get_output_path(
    output_directory: &Path,
    resource_path: &str,
) -> Result<PathBuf, BundleFileError> {
    if output_directory.as_os_str().is_empty() {
        return Err(BundleFileError::InvalidArgument(
            "An output directory is required.".to_owned(),
        ));
    }
    let root = absolute_lexical_path(output_directory)?;
    // Bundle paths use Windows separators on every platform. Translate them
    // before joining so Linux/macOS preserve the same directory hierarchy.
    let native_separator = std::path::MAIN_SEPARATOR.to_string();
    let native_resource_path = resource_path.replace('\\', &native_separator);
    let path = absolute_lexical_path(&root.join(native_resource_path))?;
    if !path.starts_with(&root) {
        return Err(BundleFileError::OutputPathEscapes);
    }
    Ok(path)
}

fn absolute_lexical_path(path: &Path) -> Result<PathBuf, BundleFileError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(value) => normalized.push(value),
        }
    }
    Ok(normalized)
}

fn checked_i32(value: u32, record_index: usize, field: &str) -> Result<i32, BundleFileError> {
    i32::try_from(value).map_err(|_| {
        BundleFileError::InvalidData(format!(
            "Bundle record {record_index} has an unsupported {field}."
        ))
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("fixed-width u32 field"),
    )
}

fn ordinal_ignore_case_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut uppercase = character.to_uppercase();
            let first = uppercase.next().unwrap_or(character);
            if uppercase.next().is_none() {
                first
            } else {
                character
            }
        })
        .collect()
}

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    ordinal_ignore_case_key(left) == ordinal_ignore_case_key(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    #[derive(Clone)]
    struct TestEntry {
        path: String,
        payload: Vec<u8>,
        unpacked_length: u32,
        codec: u32,
        crc: u32,
        flags: u32,
    }

    fn raw(path: &str, content: &[u8]) -> TestEntry {
        TestEntry {
            path: path.to_owned(),
            payload: content.to_vec(),
            unpacked_length: content.len() as u32,
            codec: 0,
            crc: 0x1234_5678,
            flags: 0x20,
        }
    }

    fn bundle(entries: &[TestEntry], record_size: usize) -> Vec<u8> {
        let table_size = entries.len() * record_size;
        let mut output = vec![0u8; HEADER_SIZE as usize + table_size];
        output[..8].copy_from_slice(b"POTATO70");
        output[16..20].copy_from_slice(&(table_size as u32).to_le_bytes());

        for (index, entry) in entries.iter().enumerate() {
            let record_start = HEADER_SIZE as usize + index * record_size;
            let offset = output.len() as u64;
            let record = &mut output[record_start..record_start + record_size];
            let path = entry.path.as_bytes();
            assert!(path.len() < NAME_SIZE);
            record[..path.len()].copy_from_slice(path);

            if record_size == 304 {
                record[272..280].copy_from_slice(&offset.to_le_bytes());
                record[280..284].copy_from_slice(&entry.unpacked_length.to_le_bytes());
                record[284..288].copy_from_slice(&(entry.payload.len() as u32).to_le_bytes());
                record[288..292].copy_from_slice(&entry.crc.to_le_bytes());
                record[292..296].copy_from_slice(&entry.codec.to_le_bytes());
                record[296..300].copy_from_slice(&entry.flags.to_le_bytes());
            } else {
                record[276..280].copy_from_slice(&entry.unpacked_length.to_le_bytes());
                record[280..284].copy_from_slice(&(entry.payload.len() as u32).to_le_bytes());
                record[284..288].copy_from_slice(&(offset as u32).to_le_bytes());
                record[312..316].copy_from_slice(&entry.crc.to_le_bytes());
                record[316..320].copy_from_slice(&entry.codec.to_le_bytes());
            }
            output.extend_from_slice(&entry.payload);
        }
        output
    }

    fn temp_dir() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "smr-bundle-file-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create test directory");
        path
    }

    fn zlib(content: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(content).expect("compress fixture");
        encoder.finish().expect("finish fixture")
    }

    #[test]
    fn reads_the_304_byte_layout_and_preserves_all_record_metadata() {
        let bytes = bundle(&[raw("content\\scripts\\a.ws", b"abc")], 304);
        let entries = read_index_from(&mut Cursor::new(bytes), "fixture.bundle").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "content\\scripts\\a.ws");
        assert_eq!(entries[0].offset, (HEADER_SIZE + 304) as i64);
        assert_eq!(entries[0].length, 3);
        assert_eq!(entries[0].packed_length, 3);
        assert_eq!(entries[0].crc, 0x1234_5678);
        assert_eq!(entries[0].codec, 0);
        assert_eq!(entries[0].flags, 0x20);
    }

    #[test]
    fn reads_the_320_byte_layout_and_defaults_missing_flags_to_zero() {
        let bytes = bundle(&[raw("content\\scripts\\legacy.ws", b"legacy")], 320);
        let entries = read_index_from(&mut Cursor::new(bytes), "legacy.bundle").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].offset, (HEADER_SIZE + 320) as i64);
        assert_eq!(entries[0].length, 6);
        assert_eq!(entries[0].flags, 0);
    }

    #[test]
    fn normalizes_forward_slashes_and_rejects_unsafe_paths() {
        assert_eq!(
            normalize_resource_path("  content/scripts/a.xml  ").unwrap(),
            "content\\scripts\\a.xml"
        );
        for path in [
            "",
            "   ",
            "/root.xml",
            "\\root.xml",
            "C:\\root.xml",
            "C:relative.xml",
            "a//b",
            "a/./b",
            "a/../b",
            "a/",
        ] {
            assert!(
                normalize_resource_path(path).is_err(),
                "accepted unsafe path {path:?}"
            );
        }
    }

    #[test]
    fn rejects_a_non_potato_signature() {
        let mut bytes = bundle(&[raw("a.ws", b"a")], 304);
        bytes[..8].copy_from_slice(b"NOTPOTAT");
        assert!(matches!(
            read_index_from(&mut Cursor::new(bytes), "bad.bundle"),
            Err(BundleFileError::InvalidData(_))
        ));
    }

    #[test]
    fn rejects_a_zero_or_out_of_file_record_table() {
        let mut zero = bundle(&[raw("a.ws", b"a")], 304);
        zero[16..20].copy_from_slice(&0u32.to_le_bytes());
        assert!(read_index_from(&mut Cursor::new(zero), "zero.bundle").is_err());

        let mut outside = bundle(&[raw("a.ws", b"a")], 304);
        outside[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_index_from(&mut Cursor::new(outside), "outside.bundle").is_err());
    }

    #[test]
    fn rejects_empty_unterminated_and_invalid_utf8_names() {
        let mut empty = bundle(&[raw("a.ws", b"a")], 304);
        empty[HEADER_SIZE as usize] = 0;
        assert!(read_index_from(&mut Cursor::new(empty), "empty.bundle").is_err());

        let mut invalid_utf8 = bundle(&[raw("a.ws", b"a")], 304);
        invalid_utf8[HEADER_SIZE as usize] = 0xff;
        assert!(read_index_from(&mut Cursor::new(invalid_utf8), "utf8.bundle").is_err());

        let long_path = "a".repeat(NAME_SIZE - 1);
        let mut unterminated = bundle(&[raw(&long_path, b"a")], 304);
        // The test fixture helper reserves a NUL after the path; fill the
        // complete 256-byte name field to model a missing terminator.
        unterminated[HEADER_SIZE as usize..HEADER_SIZE as usize + NAME_SIZE].fill(b'a');
        assert!(read_index_from(&mut Cursor::new(unterminated), "unterminated.bundle").is_err());
    }

    #[test]
    fn rejects_duplicate_resource_paths_ignoring_case() {
        let bytes = bundle(
            &[raw("content\\A.ws", b"a"), raw("CONTENT\\a.WS", b"b")],
            304,
        );
        assert!(read_index_from(&mut Cursor::new(bytes), "duplicate.bundle").is_err());
    }

    #[test]
    fn rejects_payload_ranges_that_overlap_the_header_or_table() {
        let mut bytes = bundle(&[raw("a.ws", b"a")], 304);
        bytes[HEADER_SIZE as usize + 272..HEADER_SIZE as usize + 280]
            .copy_from_slice(&0u64.to_le_bytes());
        assert!(read_index_from(&mut Cursor::new(bytes), "overlap.bundle").is_err());
    }

    #[test]
    fn rejects_lengths_that_do_not_fit_the_csharp_signed_integer_contract() {
        let mut bytes = bundle(&[raw("a.ws", b"a")], 304);
        let record = HEADER_SIZE as usize;
        bytes[record + 280..record + 284].copy_from_slice(&i32::MAX.wrapping_add(1).to_le_bytes());
        assert!(read_index_from(&mut Cursor::new(bytes), "large-length.bundle").is_err());
    }

    #[test]
    fn lists_paths_in_bundle_order() {
        let directory = temp_dir();
        let path = directory.join("paths.bundle");
        fs::write(
            &path,
            bundle(&[raw("first.ws", b"1"), raw("second.ws", b"2")], 304),
        )
        .unwrap();
        assert_eq!(list_paths(&path).unwrap(), vec!["first.ws", "second.ws"]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn reads_only_requested_resources_in_index_order_and_ignores_case() {
        let directory = temp_dir();
        let path = directory.join("resources.bundle");
        fs::write(
            &path,
            bundle(
                &[
                    raw("content\\a.ws", b"A"),
                    raw("content\\b.ws", b"B"),
                    raw("content\\c.ws", b"C"),
                ],
                304,
            ),
        )
        .unwrap();
        let resources = read_resources(&path, ["CONTENT/b.ws", "content/c.ws"]).unwrap();
        assert_eq!(
            resources
                .iter()
                .map(|item| item.path.as_str())
                .collect::<Vec<_>>(),
            vec!["content\\b.ws", "content\\c.ws"]
        );
        assert_eq!(resources[0].content.as_slice(), b"B");
        assert_eq!(resources[1].content.as_slice(), b"C");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn decodes_zlib_resources_and_checks_the_declared_length() {
        let content = b"<items><item id=\"one\" /></items>";
        let entry = TestEntry {
            path: "content\\items.xml".to_owned(),
            payload: zlib(content),
            unpacked_length: content.len() as u32,
            codec: 1,
            crc: 0,
            flags: 0,
        };
        let directory = temp_dir();
        let path = directory.join("zlib.bundle");
        fs::write(&path, bundle(&[entry], 304)).unwrap();
        let resources = read_resources(&path, ["content/items.xml"]).unwrap();
        assert_eq!(resources[0].content.as_slice(), content);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn decodes_lz4_overlap_copy_for_codec_four() {
        // Three literals followed by a six-byte match at offset three.
        let compressed = vec![0x32, b'a', b'b', b'c', 3, 0];
        let entry = TestEntry {
            path: "overlap.ws".to_owned(),
            payload: compressed,
            unpacked_length: 9,
            codec: 4,
            crc: 0,
            flags: 0,
        };
        let directory = temp_dir();
        let path = directory.join("lz4.bundle");
        fs::write(&path, bundle(&[entry], 304)).unwrap();
        assert_eq!(
            read_resources(&path, ["overlap.ws"]).unwrap()[0]
                .content
                .as_slice(),
            b"abcabcabc"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn decodes_lz4_extended_literal_length_for_codec_five() {
        let content = b"eighteen-byte-lz4!";
        assert_eq!(content.len(), 18);
        let mut compressed = vec![0xf0, 3];
        compressed.extend_from_slice(content);
        let entry = TestEntry {
            path: "extended.ws".to_owned(),
            payload: compressed,
            unpacked_length: content.len() as u32,
            codec: 5,
            crc: 0,
            flags: 0,
        };
        let directory = temp_dir();
        let path = directory.join("lz4-extended.bundle");
        fs::write(&path, bundle(&[entry], 304)).unwrap();
        assert_eq!(
            read_resources(&path, ["extended.ws"]).unwrap()[0]
                .content
                .as_slice(),
            content
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn decodes_lz4_extended_match_length() {
        // One literal followed by a 19-byte match at offset one.
        let entry = TestEntry {
            path: "extended-match.ws".to_owned(),
            payload: vec![0x1f, b'a', 1, 0, 0],
            unpacked_length: 20,
            codec: 5,
            crc: 0,
            flags: 0,
        };
        let directory = temp_dir();
        let path = directory.join("lz4-extended-match.bundle");
        fs::write(&path, bundle(&[entry], 304)).unwrap();
        assert_eq!(
            read_resources(&path, ["extended-match.ws"]).unwrap()[0]
                .content
                .as_slice(),
            b"aaaaaaaaaaaaaaaaaaaa"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_unsupported_compression_codecs() {
        let entry = TestEntry {
            path: "unsupported.ws".to_owned(),
            payload: vec![0],
            unpacked_length: 1,
            codec: 99,
            crc: 0,
            flags: 0,
        };
        let directory = temp_dir();
        let path = directory.join("unsupported.bundle");
        fs::write(&path, bundle(&[entry], 304)).unwrap();
        assert!(matches!(
            read_resources(&path, ["unsupported.ws"]),
            Err(BundleFileError::UnsupportedCodec { codec: 99, .. })
        ));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_truncated_and_invalid_lz4_match_sequences() {
        let truncated = TestEntry {
            path: "truncated.ws".to_owned(),
            payload: vec![0x10, b'a', 1],
            unpacked_length: 5,
            codec: 4,
            crc: 0,
            flags: 0,
        };
        let invalid_offset = TestEntry {
            path: "offset.ws".to_owned(),
            payload: vec![0x10, b'a', 0, 0],
            unpacked_length: 5,
            codec: 4,
            crc: 0,
            flags: 0,
        };
        let directory = temp_dir();
        for (name, entry) in [("truncated", truncated), ("offset", invalid_offset)] {
            let path = directory.join(format!("{name}.bundle"));
            fs::write(&path, bundle(&[entry], 304)).unwrap();
            assert!(read_resources(&path, [format!("{name}.ws")]).is_err());
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn extraction_writes_the_decoded_resource_under_the_selected_root() {
        let directory = temp_dir();
        let bundle_path = directory.join("extract.bundle");
        let output_root = directory.join("output");
        fs::write(
            &bundle_path,
            bundle(&[raw("content\\scripts\\a.ws", b"script")], 304),
        )
        .unwrap();
        let output = extract_resource(&bundle_path, "content/scripts/a.ws", &output_root).unwrap();
        assert!(output.starts_with(&output_root));
        assert_eq!(
            output,
            output_root.join("content").join("scripts").join("a.ws")
        );
        assert_eq!(fs::read(&output).unwrap(), b"script");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn extraction_rejects_traversal_before_creating_output_files() {
        let directory = temp_dir();
        let bundle_path = directory.join("extract.bundle");
        let output_root = directory.join("output");
        fs::write(&bundle_path, bundle(&[raw("safe.ws", b"safe")], 304)).unwrap();
        assert!(extract_resource(&bundle_path, "../escape.ws", &output_root).is_err());
        assert!(!output_root.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn reports_missing_resources_without_writing_output() {
        let directory = temp_dir();
        let bundle_path = directory.join("missing.bundle");
        let output_root = directory.join("output");
        fs::write(&bundle_path, bundle(&[raw("present.ws", b"yes")], 304)).unwrap();
        assert!(matches!(
            extract_resource(&bundle_path, "missing.ws", &output_root),
            Err(BundleFileError::NotFound(_))
        ));
        assert!(!output_root.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn empty_resource_requests_return_without_opening_the_bundle() {
        assert!(
            read_resources("this-file-does-not-exist.bundle", Vec::<String>::new())
                .unwrap()
                .is_empty()
        );
    }
}
