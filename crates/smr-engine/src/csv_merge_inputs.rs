//! `Tools/CsvMergeInputs.cs` — align parsed CSV rows before text merging so
//! moving an effect does not appear to edit it, and stage temporary copies for
//! the editor while preserving source bundles and existing output.
//!
//! The C# class is `IDisposable` and deletes its staging directory on
//! dispose; the Rust port keeps the same explicit `dispose` plus a `Drop`
//! guard so early returns cannot leak the directory.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// `CsvMergePlan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvMergePlan {
    pub vanilla: Option<Vec<u8>>,
    pub first: Vec<u8>,
    pub second: Vec<u8>,
    pub structured: bool,
    pub conflict_rows: Vec<String>,
}

/// `CsvMergeInputs`.
#[derive(Debug, Default)]
pub struct CsvMergeInputs {
    first_path: String,
    second_path: String,
    vanilla_path: Option<String>,
    has_conflicts: bool,
    directory: Option<PathBuf>,
    output_padding: usize,
}

const MAXIMUM_INPUT_BYTES: usize = 16 * 1024 * 1024;

struct DecodedInput {
    /// `None` when the input could not be decoded strictly.
    bytes: Option<Vec<u8>>,
    text: Option<String>,
    bom: bool,
}

impl DecodedInput {
    fn undecodable(bytes: Option<Vec<u8>>) -> Self {
        Self {
            bytes,
            text: None,
            bom: false,
        }
    }
}

impl CsvMergeInputs {
    fn new(first: String, second: String, vanilla: Option<String>) -> Self {
        Self {
            first_path: first,
            second_path: second,
            vanilla_path: vanilla,
            has_conflicts: false,
            directory: None,
            output_padding: 0,
        }
    }

    /// `CsvMergeInputs.Prepare`: stage temporary CSV copies for the editor.
    pub fn prepare(
        first: &str,
        second: &str,
        vanilla: Option<&str>,
        output_path: &str,
        temporary_root: &str,
    ) -> Result<Self, String> {
        let mut inputs = Self::new(
            first.to_owned(),
            second.to_owned(),
            vanilla.map(str::to_owned),
        );

        if !Path::new(output_path)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
        {
            return Ok(inputs);
        }

        let paths = [Some(first), Some(second), vanilla];
        if paths.iter().flatten().any(|path| {
            std::fs::metadata(path)
                .map(|metadata| metadata.len())
                .unwrap_or(0)
                > MAXIMUM_INPUT_BYTES as u64
        }) {
            return Ok(inputs);
        }

        let first_bytes = std::fs::read(first).map_err(|error| error.to_string())?;
        let second_bytes = std::fs::read(second).map_err(|error| error.to_string())?;
        let vanilla_bytes = match vanilla {
            Some(path) => Some(std::fs::read(path).map_err(|error| error.to_string())?),
            None => None,
        };
        let plan = analyze(vanilla_bytes.as_deref(), &first_bytes, &second_bytes);

        inputs.has_conflicts = !plan.conflict_rows.is_empty();
        inputs.output_padding = if plan.structured {
            0
        } else {
            padding_length(&first_bytes).max(padding_length(&second_bytes))
        };

        let result = (|| -> Result<(), String> {
            inputs.first_path =
                inputs.stage(first, &first_bytes, &plan.first, "First", temporary_root)?;
            inputs.second_path = inputs.stage(
                second,
                &second_bytes,
                &plan.second,
                "Second",
                temporary_root,
            )?;

            if let Some(path) = vanilla {
                let bytes = vanilla_bytes.as_deref().expect("vanilla bytes");
                let prepared = plan.vanilla.as_deref().expect("vanilla plan");
                inputs.vanilla_path =
                    Some(inputs.stage(path, bytes, prepared, "Vanilla", temporary_root)?);
            }

            Ok(())
        })();

        if result.is_err() {
            inputs.dispose();
            return Err(result.unwrap_err());
        }

        Ok(inputs)
    }

    pub fn first_path(&self) -> &str {
        &self.first_path
    }

    pub fn second_path(&self) -> &str {
        &self.second_path
    }

    pub fn vanilla_path(&self) -> Option<&str> {
        self.vanilla_path.as_deref()
    }

    pub fn has_conflicts(&self) -> bool {
        self.has_conflicts
    }

    fn stage(
        &mut self,
        source: &str,
        original: &[u8],
        prepared: &[u8],
        label: &str,
        root: &str,
    ) -> Result<String, String> {
        if original == prepared {
            return Ok(source.to_owned());
        }

        let directory = self
            .directory
            .get_or_insert_with(|| {
                Path::new(root).to_path_buf().join(format!(
                    "csv-{}",
                    crate::blob_merge_transaction::new_guid().replace('-', "")
                ))
            })
            .clone();
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;

        let path = directory.join(format!("{label}.csv"));

        std::fs::write(&path, prepared).map_err(|error| error.to_string())?;

        Ok(path.to_string_lossy().into_owned())
    }

    /// `CsvMergeInputs.Dispose`.
    pub fn dispose(&mut self) {
        if let Some(directory) = &self.directory {
            if directory.is_dir() {
                let _ = std::fs::remove_dir_all(directory);
            }
        }

        self.directory = None;
    }

    /// Decoding strips trailing zero bytes; restore them when saving an
    /// unstructured merge.
    pub fn restore_output_padding(&self, output_path: &str) -> Result<(), String> {
        if self.output_padding == 0 || !Path::new(output_path).is_file() {
            return Ok(());
        }

        let mut output = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(output_path)
            .map_err(|error| error.to_string())?;
        let length = output.metadata().map_err(|error| error.to_string())?.len();
        let mut existing = 0usize;

        let mut position = length;
        while position > 0 && existing < self.output_padding {
            position -= 1;
            output
                .seek(SeekFrom::Start(position))
                .map_err(|error| error.to_string())?;
            let mut byte = [0u8; 1];

            if output.read_exact(&mut byte).is_err() || byte[0] != 0 {
                break;
            }

            existing += 1;
        }

        if existing < self.output_padding {
            output
                .seek(SeekFrom::End(0))
                .map_err(|error| error.to_string())?;
            output
                .write_all(&vec![0u8; self.output_padding - existing])
                .map_err(|error| error.to_string())?;
        }

        Ok(())
    }
}

impl Drop for CsvMergeInputs {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn padding_length(bytes: &[u8]) -> usize {
    let decoded = decode(Some(bytes));

    match decoded.text {
        None => 0,
        Some(_) => bytes.len() - decoded.bytes.as_deref().map_or(0, <[u8]>::len),
    }
}

/// `CsvMergeInputs.Decode`: strip trailing zero bytes and reject non-strict
/// UTF-8 or embedded NUL characters.
fn decode(bytes: Option<&[u8]>) -> DecodedInput {
    let bytes = match bytes {
        None => return DecodedInput::undecodable(None),
        Some(bytes) => bytes,
    };

    if bytes.len() > MAXIMUM_INPUT_BYTES {
        return DecodedInput::undecodable(Some(bytes.to_vec()));
    }

    let mut end = bytes.len();

    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }

    if end == 0 && !bytes.is_empty() {
        return DecodedInput::undecodable(Some(bytes.to_vec()));
    }

    let bom = end >= 3 && bytes[0] == 0xef && bytes[1] == 0xbb && bytes[2] == 0xbf;
    let start = if bom { 3 } else { 0 };

    let text = match std::str::from_utf8(&bytes[start..end]) {
        Ok(text) => text.to_owned(),
        Err(_) => {
            return DecodedInput {
                bytes: Some(bytes.to_vec()),
                text: None,
                bom,
            }
        }
    };

    if text.contains('\0') {
        return DecodedInput {
            bytes: Some(bytes.to_vec()),
            text: None,
            bom,
        };
    }

    DecodedInput {
        bytes: Some(bytes[..end].to_vec()),
        text: Some(text),
        bom,
    }
}

fn encode(text: &str, bom: bool) -> Vec<u8> {
    let joined = if bom {
        format!("\u{feff}{text}")
    } else {
        text.to_owned()
    };

    joined.into_bytes()
}

fn quote(value: &str, delimiter: char) -> String {
    if value.contains(delimiter) || value.contains('"') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// `CsvMergeInputs.FindEffectGroups`.
fn find_effect_groups(header: &[String]) -> Vec<Vec<usize>> {
    let mut groups = Vec::new();

    for slot in 1..=5 {
        let columns: Vec<Option<usize>> = ["effect", "priority", "prob", "strength", "type"]
            .iter()
            .map(|suffix| {
                header
                    .iter()
                    .position(|column| *column == format!("{slot}_{suffix}"))
            })
            .collect();

        if columns.iter().all(|column| column.is_some()) {
            groups.push(
                columns
                    .into_iter()
                    .map(|column| column.expect("present"))
                    .collect(),
            );
        }
    }

    groups
}

/// Carry an edit to the effect's new slot. Moving the same effect to
/// different slots remains a conflict.
fn prepare_moved_effects(
    original: &[String],
    left: &[String],
    right: &[String],
    groups: &[Vec<usize>],
    merged: &mut [String],
) -> (bool, HashSet<usize>) {
    let mut columns = HashSet::new();

    let left_moves = find_moves(original, left, groups);
    let right_moves = find_moves(original, right, groups);

    let disagree = left_moves
        .iter()
        .any(|(source, target)| right_moves.get(source).is_some_and(|other| other != target));
    if disagree {
        return (true, columns);
    }

    let applied = apply(
        original,
        left,
        right,
        &left_moves,
        &right_moves,
        groups,
        merged,
        &mut columns,
    ) || apply(
        original,
        right,
        left,
        &right_moves,
        &left_moves,
        groups,
        merged,
        &mut columns,
    );

    (applied, columns)
}

fn apply(
    original: &[String],
    moved: &[String],
    edited: &[String],
    moves: &HashMap<usize, usize>,
    other_moves: &HashMap<usize, usize>,
    groups: &[Vec<usize>],
    merged: &mut [String],
    columns: &mut HashSet<usize>,
) -> bool {
    for (&source, &target) in moves {
        let from = &groups[source];
        let to = &groups[target];

        if same_group(&group_values(original, from), &group_values(edited, from)) {
            continue;
        }

        if other_moves
            .get(&source)
            .is_some_and(|other_target| *other_target == target)
        {
            continue;
        }

        // Only carry a path change when the original effect is otherwise
        // unchanged.
        if edited[from[0]] == original[from[0]]
            || edited[from[0]].is_empty()
            || from[1..]
                .iter()
                .any(|column| edited[*column] != original[*column])
            || to.iter().any(|column| edited[*column] != original[*column])
            || groups
                .iter()
                .filter(|group| edited[group[0]] == edited[from[0]])
                .count()
                != 1
        {
            return true;
        }

        if moves.iter().any(|(other_source, other_target)| {
            *other_source != source && (*other_source == target || *other_target == source)
        }) || from
            .iter()
            .chain(to.iter())
            .any(|column| columns.contains(column))
        {
            return true;
        }

        for field in 0..from.len() {
            merged[from[field]] = moved[from[field]].clone();
            merged[to[field]] = edited[from[field]].clone();
            columns.insert(from[field]);
            columns.insert(to[field]);
        }
    }

    false
}

fn group_values<'a>(row: &'a [String], group: &[usize]) -> Vec<&'a String> {
    group.iter().map(|column| &row[*column]).collect()
}

fn same_group(left: &[&String], right: &[&String]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(one, two)| one == two)
}

/// Only treat a group as moved when its values identify one destination
/// unambiguously.
fn find_moves(
    original: &[String],
    changed: &[String],
    groups: &[Vec<usize>],
) -> HashMap<usize, usize> {
    let mut moves = HashMap::new();

    for source in 0..groups.len() {
        let from = &groups[source];

        if original[from[0]].is_empty()
            || same_group(&group_values(original, from), &group_values(changed, from))
            || groups
                .iter()
                .filter(|group| original[group[0]] == original[from[0]])
                .count()
                != 1
        {
            continue;
        }

        let matches: Vec<usize> = (0..groups.len())
            .filter(|target| {
                same_group(
                    &group_values(original, from),
                    &group_values(changed, &groups[*target]),
                )
            })
            .collect();

        if matches.len() == 1
            && matches[0] != source
            && groups
                .iter()
                .filter(|group| changed[group[0]] == original[from[0]])
                .count()
                == 1
        {
            moves.insert(source, matches[0]);
        }
    }

    moves
}

/// Keep raw rows and line endings so unchanged content can be written back
/// exactly.
#[derive(Debug, Default)]
struct Table {
    rows: Vec<Vec<String>>,
    raw_rows: Vec<String>,
    line_ending: String,
    terminated: bool,
}

impl Table {
    fn header(&self) -> &[String] {
        &self.rows[0]
    }

    fn keys(&self) -> impl Iterator<Item = &str> {
        self.rows[1..].iter().map(|row| row[0].as_str())
    }

    fn join<'a>(&self, rows: impl Iterator<Item = &'a String>) -> String {
        let joined: Vec<&str> = rows.map(String::as_str).collect();
        let mut text = joined.join(&self.line_ending);

        if self.terminated {
            text.push_str(&self.line_ending);
        }

        text
    }

    /// Alignment needs unique keys and consistently shaped rows.
    fn parse(text: &str, delimiter: char) -> Option<Self> {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines: Vec<&str> = normalized.split('\n').collect();
        let mut terminated = lines.last().is_some_and(|last| last.is_empty());

        if terminated {
            lines.pop();
        }

        if lines.len() < 2 {
            return None;
        }

        let mut table = Self {
            line_ending: if text.contains("\r\n") {
                "\r\n".to_owned()
            } else if text.contains('\r') {
                "\r".to_owned()
            } else {
                "\n".to_owned()
            },
            terminated,
            raw_rows: lines.iter().map(|line| (*line).to_owned()).collect(),
            rows: Vec::new(),
        };

        for line in &lines {
            let fields = parse_record(line, delimiter)?;
            table.rows.push(fields);
        }

        let header = table.header().to_vec();
        let keys: Vec<&str> = table.keys().collect();

        if header.len() < 2
            || !header[0].eq_ignore_ascii_case("name")
            || header.iter().any(|column| column.trim().is_empty())
            || {
                let mut distinct = header.clone();
                distinct.sort();
                distinct.dedup();
                distinct.len() != header.len()
            }
            || table.rows.iter().any(|row| row.len() != header.len())
            || keys.iter().any(|key| key.trim().is_empty())
            || {
                let mut distinct = keys.to_vec();
                distinct.sort_unstable();
                distinct.dedup();
                distinct.len() != table.rows.len() - 1
            }
        {
            return None;
        }

        Some(table)
    }
}

fn parse_record(line: &str, delimiter: char) -> Option<Vec<String>> {
    let mut fields = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut closed = false;
    let characters: Vec<char> = line.chars().collect();

    let mut index = 0usize;
    while index < characters.len() {
        let character = characters[index];

        if quoted {
            if character != '"' {
                value.push(character);
            } else if index + 1 < characters.len() && characters[index + 1] == '"' {
                value.push('"');
                index += 1;
            } else {
                quoted = false;
                closed = true;
            }
        } else if character == delimiter {
            fields.push(std::mem::take(&mut value));
            closed = false;
        } else if closed {
            return None;
        } else if character == '"' {
            if !value.is_empty() {
                return None;
            }

            quoted = true;
        } else {
            value.push(character);
        }

        index += 1;
    }

    if quoted {
        return None;
    }

    fields.push(value);

    Some(fields)
}

/// Fall back to the original bytes when the tables cannot be aligned reliably.
pub fn analyze(vanilla: Option<&[u8]>, first: &[u8], second: &[u8]) -> CsvMergePlan {
    let a = decode(vanilla);
    let b = decode(Some(first));
    let c = decode(Some(second));
    let fallback = |conflict_rows: Vec<String>| CsvMergePlan {
        vanilla: a.bytes.clone(),
        first: b.bytes.clone().expect("first bytes"),
        second: c.bytes.clone().expect("second bytes"),
        structured: false,
        conflict_rows,
    };

    let (Some(base_text), Some(first_text), Some(second_text)) =
        (a.text.as_ref(), b.text.as_ref(), c.text.as_ref())
    else {
        return fallback(Vec::new());
    };

    for delimiter in [';', ','] {
        let (Some(base_table), Some(first_table), Some(second_table)) = (
            Table::parse(base_text, delimiter),
            Table::parse(first_text, delimiter),
            Table::parse(second_text, delimiter),
        ) else {
            continue;
        };

        if base_table.header() != first_table.header()
            || base_table.header() != second_table.header()
            || base_table.keys().ne(first_table.keys())
            || base_table.keys().ne(second_table.keys())
        {
            continue;
        }

        let mut first_rows = vec![base_table.raw_rows[0].clone()];
        let mut second_rows = vec![base_table.raw_rows[0].clone()];
        let mut conflicts = Vec::new();
        let effect_groups = find_effect_groups(base_table.header());

        for row in 1..base_table.rows.len() {
            let original = base_table.rows[row].clone();
            let left = first_table.rows[row].clone();
            let right = second_table.rows[row].clone();
            let mut merged = vec![String::new(); original.len()];
            let (mut conflict, relocated_columns) =
                prepare_moved_effects(&original, &left, &right, &effect_groups, &mut merged);

            for column in 0..original.len() {
                if relocated_columns.contains(&column) {
                    continue;
                }

                if left[column] == right[column] || right[column] == original[column] {
                    merged[column] = left[column].clone();
                } else if left[column] == original[column] {
                    merged[column] = right[column].clone();
                } else {
                    conflict = true;
                }
            }

            // Effect, type and priority must move together.
            conflict |= effect_groups.iter().any(|group| {
                !group
                    .iter()
                    .all(|column| relocated_columns.contains(column))
                    && group
                        .iter()
                        .any(|column| left[*column] != original[*column])
                    && group
                        .iter()
                        .any(|column| right[*column] != original[*column])
                    && group.iter().any(|column| left[*column] != right[*column])
            });

            if conflict {
                conflicts.push(original[0].clone());
                first_rows.push(first_table.raw_rows[row].clone());
                second_rows.push(second_table.raw_rows[row].clone());

                continue;
            }

            let raw = if merged == original {
                base_table.raw_rows[row].clone()
            } else if merged == left {
                first_table.raw_rows[row].clone()
            } else if merged == right {
                second_table.raw_rows[row].clone()
            } else {
                merged
                    .iter()
                    .map(|value| quote(value, delimiter))
                    .collect::<Vec<_>>()
                    .join(&delimiter.to_string())
            };

            first_rows.push(raw.clone());
            second_rows.push(raw);
        }

        return CsvMergePlan {
            vanilla: a.bytes.clone(),
            first: encode(&base_table.join(first_rows.iter()), b.bom),
            second: encode(&base_table.join(second_rows.iter()), c.bom),
            structured: true,
            conflict_rows: conflicts,
        };
    }

    fallback(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-csv-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    const HEADER: &str = "name,1_effect,1_priority,1_prob,1_strength,1_type,2_effect,2_priority,2_prob,2_strength,2_type";

    #[test]
    fn plain_row_edits_merge_structured_without_conflicts() {
        let base =
            format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,\nshield,ice,5,0.2,1,frost,,,,,\n");
        // Left edits the priority of the first effect; right is unchanged.
        let first =
            format!("{HEADER}\nsword,fire,11,0.5,3,xy,,,,,\nshield,ice,5,0.2,1,frost,,,,,\n");
        let second = base.clone();

        let plan = analyze(Some(base.as_bytes()), first.as_bytes(), second.as_bytes());

        assert!(plan.structured);
        assert!(plan.conflict_rows.is_empty());
        // Both sides receive the merged rows with the original line endings.
        assert_eq!(plan.first, plan.second);
        assert_eq!(
            String::from_utf8(plan.first).unwrap(),
            format!("{HEADER}\nsword,fire,11,0.5,3,xy,,,,,\nshield,ice,5,0.2,1,frost,,,,,\n")
        );
    }

    #[test]
    fn moving_an_effect_between_slots_is_carried() {
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        // Left moves the effect into slot 2; right keeps the original.
        let first = format!("{HEADER}\nsword,,,,,,fire,10,0.5,3,xy");
        let second = base.clone();

        let plan = analyze(Some(base.as_bytes()), first.as_bytes(), second.as_bytes());

        assert!(plan.structured);
        assert!(plan.conflict_rows.is_empty());
        let merged = String::from_utf8(plan.first).unwrap();
        assert!(merged.contains("sword,,,,,,fire,10,0.5,3,xy"));
    }

    #[test]
    fn competing_edits_to_the_same_effect_conflict() {
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        // Left and right edit the same column differently.
        let first = format!("{HEADER}\nsword,fire,11,0.5,3,xy,,,,,");
        let second = format!("{HEADER}\nsword,fire,12,0.5,3,xy,,,,,");

        let plan = analyze(Some(base.as_bytes()), first.as_bytes(), second.as_bytes());

        assert!(plan.structured);
        assert_eq!(plan.conflict_rows, vec!["sword".to_owned()]);
        // Conflicting rows keep each side's raw row.
        assert!(String::from_utf8(plan.first)
            .unwrap()
            .contains("sword,fire,11"));
        assert!(String::from_utf8(plan.second)
            .unwrap()
            .contains("sword,fire,12"));
    }

    #[test]
    fn mismatched_shapes_fall_back_to_the_original_bytes() {
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        // The second input has a different key set.
        let second = format!("{HEADER}\nshield,ice,5,0.2,1,frost,,,,,");

        let plan = analyze(Some(base.as_bytes()), base.as_bytes(), second.as_bytes());

        assert!(!plan.structured);
        assert!(plan.conflict_rows.is_empty());
        assert_eq!(plan.first, base.as_bytes());
        assert_eq!(plan.second, second.as_bytes());
    }

    #[test]
    fn invalid_or_embedded_nul_input_falls_back() {
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        let broken: Vec<u8> = base.bytes().chain([0xff, 0xfe]).collect();
        let nul_text = format!("{HEADER}\nsword,fire,10,0.5,3,xy,\0,,,,");

        let plan = analyze(None, base.as_bytes(), &nul_text.into_bytes());
        assert!(!plan.structured);

        let plan = analyze(None, base.as_bytes(), &broken);
        assert!(!plan.structured);
        assert_eq!(plan.second, broken);
    }

    #[test]
    fn trailing_zeros_and_bom_are_decoded() {
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        let mut with_bom = vec![0xef, 0xbb, 0xbf];
        with_bom.extend_from_slice(base.as_bytes());

        let plan = analyze(Some(base.as_bytes()), base.as_bytes(), &with_bom);
        assert!(plan.structured);
        // The BOM is preserved on the re-encoded output.
        assert_eq!(&plan.second[..3], &[0xef, 0xbb, 0xbf]);

        // Trailing zero padding is stripped from the decoded text.
        let mut padded = base.clone().into_bytes();
        padded.extend_from_slice(&[0u8; 4]);
        // Padded input decodes the same text, so the merge is structured and
        // the re-encoded output drops the padding (restored by the caller
        // only for unstructured merges).
        let plan = analyze(Some(base.as_bytes()), base.as_bytes(), &padded);
        assert!(plan.structured);
        assert_eq!(plan.second, base.as_bytes());
        assert_eq!(padding_length(&padded), 4);
    }

    #[test]
    fn quoting_preserves_fields_with_delimiters_and_quotes() {
        assert_eq!(quote("plain", ','), "plain");
        assert_eq!(quote("a,b", ','), "\"a,b\"");
        assert_eq!(quote("say \"hi\"", ','), "\"say \"\"hi\"\"\"");
        assert_eq!(quote("a;b", ','), "a;b");
        assert_eq!(quote("a;b", ';'), "\"a;b\"");

        // Round-trip through the record parser.
        let fields = parse_record("\"a,\"\"b\"\",\",second", ',').unwrap();
        assert_eq!(fields, vec!["a,\"b\",".to_owned(), "second".to_owned()]);

        // A quote inside unquoted text is rejected.
        assert!(parse_record("con\"text,x", ',').is_none());
        // An unclosed quoted field is rejected.
        assert!(parse_record("\"open", ',').is_none());
    }

    #[test]
    fn effect_groups_need_every_column() {
        let header: Vec<String> = HEADER.split(',').map(str::to_owned).collect();
        let groups = find_effect_groups(&header);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0], vec![1, 2, 3, 4, 5]);
        assert_eq!(groups[1], vec![6, 7, 8, 9, 10]);

        // A partial slot is ignored.
        let header: Vec<String> = "name,1_effect,1_priority"
            .split(',')
            .map(str::to_owned)
            .collect();
        assert!(find_effect_groups(&header).is_empty());
    }

    #[test]
    fn prepare_stages_changed_inputs_and_keeps_unchanged_paths() {
        let root = unique_root("prepare");
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        // The trailing newline makes the re-encoded bytes differ from the source.
        let first = format!("{HEADER}\nsword,fire,11,0.5,3,xy,,,,,\n");
        let first_path = root.join("first.csv");
        let second_path = root.join("second.csv");
        let vanilla_path = root.join("vanilla.csv");
        std::fs::write(&first_path, &first).unwrap();
        std::fs::write(&second_path, &base).unwrap();
        std::fs::write(&vanilla_path, &base).unwrap();
        let output_path = root.join("merged.csv");

        let mut inputs = CsvMergeInputs::prepare(
            &first_path.to_string_lossy(),
            &second_path.to_string_lossy(),
            Some(&vanilla_path.to_string_lossy()),
            &output_path.to_string_lossy(),
            &root.to_string_lossy(),
        )
        .unwrap();

        assert!(!inputs.has_conflicts());
        // Both merge outputs carry the merged rows and are staged; the
        // unchanged vanilla keeps its source path.
        assert!(inputs.first_path().ends_with("First.csv"));
        assert!(inputs.second_path().ends_with("Second.csv"));
        assert_eq!(
            inputs.vanilla_path(),
            Some(vanilla_path.to_string_lossy().as_ref())
        );
        let staged = std::fs::read(inputs.first_path()).unwrap();
        // The staged bytes carry the base table's line-ending shape (no
        // trailing terminator), so they differ from the source file.
        assert_eq!(
            String::from_utf8(staged).unwrap(),
            format!("{HEADER}\nsword,fire,11,0.5,3,xy,,,,,")
        );
        let staged_second = std::fs::read(inputs.second_path()).unwrap();
        assert_eq!(
            String::from_utf8(staged_second).unwrap(),
            format!("{HEADER}\nsword,fire,11,0.5,3,xy,,,,,")
        );

        inputs.dispose();
        assert!(!Path::new(inputs.first_path()).is_file());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn prepare_skips_non_csv_and_oversized_inputs() {
        let root = unique_root("skip");
        let base = format!("{HEADER}\nsword,fire,10,0.5,3,xy,,,,,");
        let first_path = root.join("first.txt");
        std::fs::write(&first_path, &base).unwrap();

        // A non-CSV output path leaves the inputs untouched.
        let inputs = CsvMergeInputs::prepare(
            &first_path.to_string_lossy(),
            &first_path.to_string_lossy(),
            None,
            &root.join("merged.txt").to_string_lossy(),
            &root.to_string_lossy(),
        )
        .unwrap();
        assert!(!inputs.has_conflicts());
        assert_eq!(inputs.first_path(), first_path.to_string_lossy());
        drop(inputs);

        // Inputs larger than the limit leave the inputs untouched.
        let big_path = root.join("big.csv");
        std::fs::write(&big_path, vec![b'a'; MAXIMUM_INPUT_BYTES + 1]).unwrap();
        let inputs = CsvMergeInputs::prepare(
            &first_path.to_string_lossy(),
            &big_path.to_string_lossy(),
            None,
            &root.join("merged.csv").to_string_lossy(),
            &root.to_string_lossy(),
        )
        .unwrap();
        assert_eq!(inputs.first_path(), first_path.to_string_lossy());
        drop(inputs);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn restore_output_padding_appends_missing_zeroes() {
        let root = unique_root("padding");
        // Text with four trailing NUL bytes: the padding the decoder strips.
        let mut bytes = b"name,value\nsword,fire\n".to_vec();
        bytes.extend_from_slice(&[0u8; 4]);
        let first_path = root.join("first.csv");
        std::fs::write(&first_path, &bytes).unwrap();
        let output_path = root.join("out.csv");

        let inputs = CsvMergeInputs::prepare(
            &first_path.to_string_lossy(),
            &first_path.to_string_lossy(),
            None,
            &output_path.to_string_lossy(),
            &root.to_string_lossy(),
        )
        .unwrap();

        // The output starts without padding and is restored afterwards.
        std::fs::write(&output_path, b"name,value\nsword,fire\n").unwrap();
        inputs
            .restore_output_padding(&output_path.to_string_lossy())
            .unwrap();
        let restored = std::fs::read(&output_path).unwrap();
        assert_eq!(&restored[..restored.len() - 4], b"name,value\nsword,fire\n");
        assert!(restored[restored.len() - 4..].iter().all(|byte| *byte == 0));

        // Restoring twice is idempotent: existing zeros count towards the pad.
        inputs
            .restore_output_padding(&output_path.to_string_lossy())
            .unwrap();
        assert_eq!(std::fs::read(&output_path).unwrap(), restored);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn table_parse_requires_unique_keys_and_shaped_rows() {
        // Two columns minimum, unique non-empty keys, name header.
        assert!(Table::parse("name,size\nsword,3\nshield,2", ',').is_some());
        assert!(Table::parse("Name,size\nsword,3", ',').is_some());
        // One column is rejected.
        assert!(Table::parse("name\nsword\nshield", ',').is_none());
        // The first header column must be the name.
        assert!(Table::parse("size,name\n3,sword", ',').is_none());
        // Duplicate keys are rejected.
        assert!(Table::parse("name,size\nsword,3\nsword,2", ',').is_none());
        // A ragged row is rejected.
        assert!(Table::parse("name,size\nsword,3\nshield", ',').is_none());
        // A whitespace key is rejected.
        assert!(Table::parse("name,size\n ,3", ',').is_none());
        // Line endings are preserved for the join.
        let table = Table::parse("name,size\r\nsword,3\r\n", ',').unwrap();
        assert_eq!(table.line_ending, "\r\n");
        assert!(table.terminated);
        assert_eq!(
            table.join(table.raw_rows.iter()),
            "name,size\r\nsword,3\r\n"
        );
    }
}
