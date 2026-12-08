//! The built-in merge runner: parses the kdiff3 command line that
//! `game_tools::build_arguments` produces, runs the diff3 pipeline from
//! `pdiff.cpp`, the auto-merge from `MergeResultWindow::merge` and the
//! output writing from `EncodedData`, returning kdiff3-compatible exit
//! codes.
//!
//! Behavior of `--auto` (see `kdiff3.cpp:completeInit` and
//! `MergeResultWindow::saveDocument`):
//! * binary-equal inputs are copied raw,
//! * a clean merge writes the output file and returns 0,
//! * unsolved conflicts write no output and return 1 (the GUI kdiff3 would
//!   have opened for manual resolution is not available in the built-in
//!   merge).

// The port mirrors the KDiff3 C++ shapes statement for statement; splitting
// the faithful signatures would obscure the correspondence with the
// reference, so these style lints are accepted deliberately.
#![allow(clippy::too_many_arguments)]

pub mod diff3;
pub mod gnudiff;
pub mod merge;
pub mod source;

use crate::diff3::{Diff3LineList, LineData, SRC_A, SRC_B, SRC_C};
use crate::merge::{MergeBlockList, SRC_NONE};
use crate::source::{LineEndStyle, Source};

/// `e_LineEndStyle` values as configured via `--cs "LineEndStyle=..."`.
const LINE_END_STYLE_UNIX: i64 = 0;
const LINE_END_STYLE_DOS: i64 = 1;
const LINE_END_STYLE_AUTO_DETECT: i64 = 3;

#[derive(Debug, Clone, Copy)]
pub struct MergeOptions {
    /// WhiteSpace3FileMergeDefault: 0 = manual choice, 1 = A, 2 = B, 3 = C.
    pub white_space3_file_merge_default: i32,
    /// LineEndStyle: 0 = Unix, 1 = Dos, 3 = autodetect.
    pub line_end_style: i64,
}

impl Default for MergeOptions {
    fn default() -> Self {
        MergeOptions {
            white_space3_file_merge_default: 0,
            line_end_style: LINE_END_STYLE_AUTO_DETECT,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsedArguments {
    /// A, B and C file paths (C empty for two-file merges).
    pub file_a: String,
    pub file_b: String,
    pub file_c: String,
    pub output: String,
    pub auto: bool,
    pub options: MergeOptions,
}

/// Tokenize a kdiff3 argument string respecting double quotes.
fn tokenize(arguments: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for character in arguments.chars() {
        match character {
            '"' => in_quotes = !in_quotes,
            ' ' | '\t' if !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Parse the argument string produced by `game_tools::build_arguments`.
pub fn parse_arguments(arguments: &str) -> Result<ParsedArguments, String> {
    let tokens = tokenize(arguments);
    let mut files: Vec<String> = Vec::new();
    let mut output = String::new();
    let mut auto = false;
    let mut options = MergeOptions::default();

    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if token == "-o" {
            index += 1;
            output = tokens.get(index).cloned().ok_or("Missing -o value")?;
        } else if token == "--cs" {
            index += 1;
            let setting = tokens.get(index).cloned().ok_or("Missing --cs value")?;
            if let Some((key, value)) = setting.split_once('=') {
                if key == "WhiteSpace3FileMergeDefault" {
                    options.white_space3_file_merge_default = value.trim().parse().unwrap_or(0);
                } else if key == "LineEndStyle" {
                    options.line_end_style =
                        value.trim().parse().unwrap_or(LINE_END_STYLE_AUTO_DETECT);
                }
                // CreateBakFiles, FollowFileLinks, FollowDirLinks,
                // ShowInfoDialogs, ShowWhiteSpace, ShowWhiteSpaceCharacters,
                // EscapeKeyQuits do not affect the merge result.
            }
        } else if token == "--auto" {
            auto = true;
        } else if token == "--L1" || token == "--L2" || token == "--L3" {
            index += 1; // labels are display-only
        } else {
            files.push(token.clone());
        }
        index += 1;
    }

    if output.is_empty() {
        return Err("Option --auto used, but no output file specified.".to_owned());
    }

    let file_a = files.first().cloned().unwrap_or_default();
    let file_b = files.get(1).cloned().unwrap_or_default();
    let file_c = files.get(2).cloned().unwrap_or_default();
    Ok(ParsedArguments {
        file_a,
        file_b,
        file_c,
        output,
        auto,
        options,
    })
}

/// One merge source with its loaded data.
struct Loaded {
    source: Source,
}

impl Loaded {
    fn line_count(&self) -> i64 {
        self.source.line_count
    }
    fn data(&self) -> &[char] {
        &self.source.data
    }
    fn lines(&self) -> &[LineData] {
        &self.source.lines
    }
}

/// Run a merge from parsed arguments. Returns the kdiff3-compatible exit
/// code: 0 on a written output, 1 when conflicts remain unsolved, 2 on
/// errors, 3 when a merge editor is required (no `--auto`).
pub fn run_parsed(args: &ParsedArguments) -> i32 {
    let path_a = std::path::PathBuf::from(&args.file_a);
    let path_b = std::path::PathBuf::from(&args.file_b);
    if !path_a.is_file() || !path_b.is_file() {
        return 2;
    }
    let three_way = !args.file_c.is_empty();
    let path_c = std::path::PathBuf::from(&args.file_c);
    if three_way && !path_c.is_file() {
        return 2;
    }

    let source_a = match Source::from_file(&path_a) {
        Ok(source) => source,
        Err(_) => return 2,
    };
    let source_b = match Source::from_file(&path_b) {
        Ok(source) => source,
        Err(_) => return 2,
    };
    let source_c = if three_way {
        match Source::from_file(&path_c) {
            Ok(source) => Some(source),
            Err(_) => return 2,
        }
    } else {
        None
    };

    if !args.auto {
        // Without --auto, kdiff3 opens its merge editor; the built-in merge
        // has no editor, so this requires the external KDiff3.
        return 3;
    }

    let output_path = std::path::Path::new(&args.output);
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty()
            && !parent.is_dir()
            && std::fs::create_dir_all(parent).is_err()
        {
            return 2;
        }
    }

    let sd1 = Loaded { source: source_a };
    let sd2 = Loaded { source: source_b };
    let sd3 = source_c.map(|source| Loaded { source });

    // Binary-equal shortcuts (kdiff3.cpp:completeInit).
    if let Some(sd3) = &sd3 {
        let equal_bc = sd3.source.is_binary_equal_with(&sd2.source);
        let equal_ab = sd1.source.is_binary_equal_with(&sd2.source);
        let equal_ac = sd1.source.is_binary_equal_with(&sd3.source);
        if equal_bc || equal_ab {
            return save_raw(sd3, &args.output);
        } else if equal_ac {
            return save_raw(&sd2, &args.output);
        }
    } else if sd1.source.is_binary_equal_with(&sd2.source) {
        return save_raw(&sd1, &args.output);
    }

    if !sd1.source.is_text || !sd2.source.is_text {
        return 2;
    }

    let (list, blocks, unsolved, line_end_style, encoding) = if let Some(sd3) = &sd3 {
        if !sd3.source.is_text {
            return 2;
        }
        run_three_way(&sd1, &sd2, sd3, args)
    } else {
        run_two_way(&sd1, &sd2, args)
    };

    if unsolved != 0 {
        return 1;
    }

    let line_feed: &'static [char] = if line_end_style == LineEndStyle::Dos {
        &['\r', '\n']
    } else {
        &['\n']
    };
    match write_merge_output(
        &args.output,
        &blocks,
        &list,
        &sd1,
        &sd2,
        sd3.as_ref(),
        line_feed,
        encoding,
    ) {
        Ok(()) => 0,
        Err(_) => 2,
    }
}

fn save_raw(source: &Loaded, output: &str) -> i32 {
    match std::fs::write(output, &source.source.raw) {
        Ok(()) => 0,
        Err(_) => 2,
    }
}

/// The diff3 pipeline from `pdiff.cpp` for three text sources.
fn run_three_way(
    sd1: &Loaded,
    sd2: &Loaded,
    sd3: &Loaded,
    args: &ParsedArguments,
) -> (
    Diff3LineList,
    MergeBlockList,
    i32,
    LineEndStyle,
    crate::source::Encoding,
) {
    let mut list = Diff3LineList::new();

    let diff_list_ab = diff3::run_diff(
        sd1.lines(),
        0,
        sd1.line_count(),
        sd1.data(),
        sd2.lines(),
        0,
        sd2.line_count(),
        sd2.data(),
    );
    list.calc_diff3_line_list_using_ab(&diff_list_ab);

    let diff_list_ac = diff3::run_diff(
        sd1.lines(),
        0,
        sd1.line_count(),
        sd1.data(),
        sd3.lines(),
        0,
        sd3.line_count(),
        sd3.data(),
    );
    list.calc_diff3_line_list_using_ac(&diff_list_ac);
    // correctManualDiffAlignment is a no-op without manual diff help.
    list.calc_diff3_line_list_trim(
        sd1.data(),
        sd1.lines(),
        sd2.data(),
        sd2.lines(),
        sd3.data(),
        sd3.lines(),
    );

    let diff_list_bc = diff3::run_diff(
        sd2.lines(),
        0,
        sd2.line_count(),
        sd2.data(),
        sd3.lines(),
        0,
        sd3.line_count(),
        sd3.data(),
    );
    let _ = diff_list_bc; // m_bDiff3AlignBC is false

    list.debug_line_check(sd1.line_count(), SRC_A);
    list.debug_line_check(sd2.line_count(), SRC_B);
    list.debug_line_check(sd3.line_count(), SRC_C);

    // Linediff A<->B, B<->C, A<->C, then the same three again (pdiff.cpp).
    let _text_equal_ab = list.fine_diff(SRC_A, sd1.data(), sd1.lines(), sd2.data(), sd2.lines());
    let _text_equal_bc = list.fine_diff(SRC_B, sd2.data(), sd2.lines(), sd3.data(), sd3.lines());
    let _text_equal_ac = list.fine_diff(SRC_C, sd3.data(), sd3.lines(), sd1.data(), sd1.lines());
    list.debug_line_check(sd2.line_count(), SRC_B);
    list.debug_line_check(sd3.line_count(), SRC_C);
    let _text_equal_ab = list.fine_diff(SRC_A, sd1.data(), sd1.lines(), sd2.data(), sd2.lines());
    let _text_equal_bc = list.fine_diff(SRC_B, sd2.data(), sd2.lines(), sd3.data(), sd3.lines());
    let _text_equal_ac = list.fine_diff(SRC_C, sd3.data(), sd3.lines(), sd1.data(), sd1.lines());

    list.calc_white_diff3_lines(
        sd1.data(),
        sd1.lines(),
        sd2.data(),
        sd2.lines(),
        sd3.data(),
        sd3.lines(),
    );

    let (blocks, unsolved) = auto_merge(&list, true, args);
    let line_end_style = resolved_line_end_style(
        Some(sd1.source.line_end_style),
        Some(sd2.source.line_end_style),
        Some(sd3.source.line_end_style),
        args.options.line_end_style,
    );
    // The output encoding is the first available source codec, like
    // `WindowTitleWidget::setEncodings` picking A when present.
    let encoding = sd1.source.encoding;
    (list, blocks, unsolved, line_end_style, encoding)
}

/// The diff3 pipeline for two text sources.
fn run_two_way(
    sd1: &Loaded,
    sd2: &Loaded,
    args: &ParsedArguments,
) -> (
    Diff3LineList,
    MergeBlockList,
    i32,
    LineEndStyle,
    crate::source::Encoding,
) {
    let mut list = Diff3LineList::new();

    let diff_list_ab = diff3::run_diff(
        sd1.lines(),
        0,
        sd1.line_count(),
        sd1.data(),
        sd2.lines(),
        0,
        sd2.line_count(),
        sd2.data(),
    );
    list.calc_diff3_line_list_using_ab(&diff_list_ab);

    list.debug_line_check(sd1.line_count(), SRC_A);
    list.debug_line_check(sd2.line_count(), SRC_B);

    let _text_equal_ab = list.fine_diff(SRC_A, sd1.data(), sd1.lines(), sd2.data(), sd2.lines());

    list.calc_white_diff3_lines(sd1.data(), sd1.lines(), sd2.data(), sd2.lines(), &[], &[]);

    let (blocks, unsolved) = auto_merge(&list, false, args);
    let line_end_style = resolved_line_end_style(
        Some(sd1.source.line_end_style),
        Some(sd2.source.line_end_style),
        None,
        args.options.line_end_style,
    );
    let encoding = sd1.source.encoding;
    (list, blocks, unsolved, line_end_style, encoding)
}

/// `MergeResultWindow::merge` with `bAutoSolve = true`.
fn auto_merge(
    list: &Diff3LineList,
    is_three_way: bool,
    args: &ParsedArguments,
) -> (MergeBlockList, i32) {
    let mut blocks = MergeBlockList::default();
    blocks.build_from_diff3(list, is_three_way);

    let mut b_solve_white_space_conflicts = false;
    let mut default_selector = SRC_NONE;
    if !is_three_way && args.options.white_space3_file_merge_default != 0 {
        // WhiteSpace2FileMergeDefault: not configured by the application.
        b_solve_white_space_conflicts = false;
    } else if is_three_way && args.options.white_space3_file_merge_default != 0 {
        default_selector = args.options.white_space3_file_merge_default;
        b_solve_white_space_conflicts = true;
    }

    if b_solve_white_space_conflicts {
        blocks.update_defaults(default_selector, false, true, list);
    }

    for block in &mut blocks.blocks {
        block.remove_empty_source(list);
    }

    // History and regular-expression auto merges are disabled by default.
    let unsolved = blocks.number_of_unsolved_conflicts();
    (blocks, unsolved)
}

/// `WindowTitleWidget::setLineEndStyles` for `gOptions->m_lineEndStyle`.
fn resolved_line_end_style(
    a: Option<LineEndStyle>,
    b: Option<LineEndStyle>,
    c: Option<LineEndStyle>,
    option: i64,
) -> LineEndStyle {
    if option == LINE_END_STYLE_UNIX {
        return LineEndStyle::Unix;
    }
    if option == LINE_END_STYLE_DOS {
        return LineEndStyle::Dos;
    }
    // Autodetect (the default): pick the common style, or conflict.
    let style_of = |source: Option<LineEndStyle>| -> Option<i32> {
        match source {
            Some(LineEndStyle::Unix) => Some(0),
            Some(LineEndStyle::Dos) => Some(1),
            _ => None, // Undefined
        }
    };
    let (sa, sb, sc) = (style_of(a), style_of(b), style_of(c));
    match (sa, sb, sc) {
        (Some(x), Some(y), Some(z)) => {
            if x == y {
                map_back(z)
            } else if x == z {
                map_back(y)
            } else {
                LineEndStyle::Undefined // conflict: not resolvable
            }
        }
        _ => {
            let (c1, c2) = match (sa, sb, sc) {
                (None, y, z) => (y, z),
                (x, None, z) => (x, z),
                (x, y, None) => (x, y),
                _ => (None, None),
            };
            match (c1, c2) {
                (Some(style), Some(same)) if style == same => map_back(style),
                _ => LineEndStyle::Undefined,
            }
        }
    }
}

fn map_back(value: i32) -> LineEndStyle {
    if value == 0 {
        LineEndStyle::Unix
    } else {
        LineEndStyle::Dos
    }
}

/// Write the merge result like `EncodedData` + `saveDocument`.
#[allow(clippy::too_many_arguments)]
fn write_merge_output(
    output: &str,
    blocks: &MergeBlockList,
    list: &Diff3LineList,
    sd1: &Loaded,
    sd2: &Loaded,
    sd3: Option<&Loaded>,
    line_feed: &[char],
    encoding: crate::source::Encoding,
) -> Result<(), String> {
    let empty: Vec<LineData> = Vec::new();
    let empty_chars: Vec<char> = Vec::new();
    let (data_c, lines_c) = match sd3 {
        Some(loaded) => (loaded.data(), loaded.lines()),
        None => (&empty_chars[..], &empty[..]),
    };

    let mut out: Vec<char> = Vec::new();
    let mut is_first_line = true;
    for mb in &blocks.blocks {
        for mel in &mb.list {
            if !mel.is_conflict() {
                let text = mel.get_string(
                    list,
                    sd1.data(),
                    sd1.lines(),
                    sd2.data(),
                    sd2.lines(),
                    data_c,
                    lines_c,
                );
                if !is_first_line && !mel.is_removed() {
                    out.extend_from_slice(line_feed);
                }
                if is_first_line {
                    is_first_line = mel.is_removed();
                }
                out.extend(text.chars());
            }
        }
    }

    let mut bytes: Vec<u8> = Vec::new();
    if encoding.generates_bom() {
        match encoding {
            crate::source::Encoding::Utf8Bom => bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]),
            crate::source::Encoding::Utf16Le => bytes.extend_from_slice(&[0xFF, 0xFE]),
            crate::source::Encoding::Utf16Be => bytes.extend_from_slice(&[0xFE, 0xFF]),
            _ => {}
        }
    }
    match encoding {
        crate::source::Encoding::Utf8Bom | crate::source::Encoding::Utf8 => {
            let text: String = out.iter().collect();
            bytes.extend_from_slice(text.as_bytes());
        }
        crate::source::Encoding::Utf16Le => {
            for unit in encode_utf16_units(&out) {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
        }
        crate::source::Encoding::Utf16Be => {
            for unit in encode_utf16_units(&out) {
                bytes.extend_from_slice(&unit.to_be_bytes());
            }
        }
        crate::source::Encoding::Latin1 => {
            for character in out {
                bytes.push((character as u32).min(0xFF) as u8);
            }
        }
    }

    std::fs::write(output, bytes).map_err(|error| error.to_string())
}

/// Encode the characters as UTF-16 code units.
fn encode_utf16_units(chars: &[char]) -> Vec<u16> {
    let mut units = Vec::with_capacity(chars.len());
    for character in chars {
        let mut buffer = [0u16; 2];
        units.extend_from_slice(character.encode_utf16(&mut buffer));
    }
    units
}

/// Debug helper: dump the merge blocks for a three-way case (not part of
/// the merge API; used by the differential debugging workflow).
pub fn debug_blocks(path_a: &str, path_b: &str, path_c: &str) {
    let sd1 = Loaded {
        source: Source::from_file(std::path::Path::new(path_a)).unwrap(),
    };
    let sd2 = Loaded {
        source: Source::from_file(std::path::Path::new(path_b)).unwrap(),
    };
    let sd3 = Loaded {
        source: Source::from_file(std::path::Path::new(path_c)).unwrap(),
    };
    let args = ParsedArguments {
        file_a: path_a.to_owned(),
        file_b: path_b.to_owned(),
        file_c: path_c.to_owned(),
        output: String::new(),
        auto: true,
        options: MergeOptions {
            white_space3_file_merge_default: 2,
            line_end_style: 1,
        },
    };
    let (list, blocks, unsolved, _, _) = run_three_way(&sd1, &sd2, &sd3, &args);
    println!("unsolved={unsolved}");
    let indices = list.iter_indices();
    for (block_index, mb) in blocks.blocks.iter().enumerate() {
        println!(
            "block {block_index}: idx={} range={} conflict={} ws={} delta={} src={}",
            mb.d3l_line_idx,
            mb.src_range_length(),
            mb.is_conflict(),
            mb.is_white_space_conflict(),
            mb.is_delta(),
            mb.source()
        );
        for mel in &mb.list {
            let d3l = list.node_at(mel.id3l());
            println!(
                "  mel d3l[a={},b={},c={}] src={} removed={} conflict={} text={:?}",
                d3l.line_a,
                d3l.line_b,
                d3l.line_c,
                mel.src(),
                mel.is_removed(),
                mel.is_conflict(),
                mel.get_string(
                    &list,
                    sd1.data(),
                    sd1.lines(),
                    sd2.data(),
                    sd2.lines(),
                    sd3.data(),
                    sd3.lines()
                )
            );
        }
    }
    let _ = indices;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge_texts(a: &str, b: &str, c: &str, extra: &str) -> (i32, Option<Vec<u8>>) {
        let dir = std::env::temp_dir().join(format!(
            "smr-kdiff3-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id(),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), a).unwrap();
        std::fs::write(dir.join("b.txt"), b).unwrap();
        std::fs::write(dir.join("c.txt"), c).unwrap();
        let out = dir.join("out.txt");
        let _ = std::fs::remove_file(&out);
        let arguments = format!(
            "\"{}\" \"{}\" \"{}\" -o \"{}\" {extra}",
            dir.join("a.txt").display(),
            dir.join("b.txt").display(),
            dir.join("c.txt").display(),
            out.display(),
        );
        let parsed = parse_arguments(&arguments).unwrap();
        let code = run_parsed(&parsed);
        let output = std::fs::read(&out).ok();
        (code, output)
    }

    fn merge_arguments() -> &'static str {
        "--cs \"WhiteSpace3FileMergeDefault=2\" --cs \"CreateBakFiles=0\" --cs \"LineEndStyle=1\" --auto"
    }

    /// Byte-exact against real KDiff3 1.10.7 (differential corpus case).
    #[test]
    fn clean_three_way_merge_matches_kdiff3() {
        let (code, out) = merge_texts(
            "line1\nline2\nline3\nline4\nline5\n",
            "line1\nB\nline3\nline4\nline5\n",
            "line1\nline2\nline3\nC\nline5\n",
            merge_arguments(),
        );
        assert_eq!(code, 0);
        assert_eq!(out.unwrap(), b"line1\r\nB\r\nline3\r\nC\r\nline5\r\n");
    }

    /// Same without trailing EOLs.
    #[test]
    fn clean_merge_without_trailing_eol() {
        let (code, out) = merge_texts(
            "line1\nline2\nline3\nline4\nline5",
            "line1\nB\nline3\nline4\nline5",
            "line1\nline2\nline3\nC\nline5",
            merge_arguments(),
        );
        assert_eq!(code, 0);
        assert_eq!(out.unwrap(), b"line1\r\nB\r\nline3\r\nC\r\nline5");
    }

    /// CRLF input stays CRLF; the merged result has no phantom extra lines.
    #[test]
    fn crlf_merge_has_no_extra_trailing_line() {
        let (code, out) = merge_texts("x\r\n", "beta\r\n", "x\r\ndup\r\n", merge_arguments());
        assert_eq!(code, 0);
        assert_eq!(out.unwrap(), b"beta\r\ndup\r\n");
    }

    /// Conflicting changes leave the output unwritten and return 1, like
    /// kdiff3 --auto refusing to save with unsolved conflicts.
    #[test]
    fn conflicting_changes_are_a_failed_merge() {
        let (code, out) = merge_texts("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n", merge_arguments());
        assert_eq!(code, 1);
        assert!(out.is_none());
    }

    /// Identical changes on both sides: B and C are binary equal, so the
    /// result is a raw copy of C (no line-end conversion), like kdiff3's
    /// direct-save shortcut.
    #[test]
    fn same_change_on_both_sides() {
        let (code, out) = merge_texts("a\nb\nc\n", "a\nX\nc\n", "a\nX\nc\n", merge_arguments());
        assert_eq!(code, 0);
        assert_eq!(out.unwrap(), b"a\nX\nc\n");
    }

    /// A whitespace-only conflict is auto-solved with B
    /// (WhiteSpace3FileMergeDefault=2), which is what KDiff3's resolved
    /// merge writes.
    #[test]
    fn whitespace_conflict_is_solved_with_b() {
        let (code, out) = merge_texts("a\nb\n", "a\nb  \n", "a\nb\t\n", merge_arguments());
        assert_eq!(code, 0);
        assert_eq!(out.unwrap(), b"a\r\nb  \r\n");
    }

    /// Binary-equal inputs are copied raw (kdiff3's direct-save shortcut).
    #[test]
    fn binary_equal_b_and_c_copies_c() {
        let (code, out) = merge_texts("a\nb\n", "a\nx\n", "a\nx\n", merge_arguments());
        assert_eq!(code, 0);
        assert_eq!(out.unwrap(), b"a\nx\n");
    }

    /// Without --auto the built-in merge reports that the editor is required.
    #[test]
    fn interactive_merge_requires_the_editor() {
        let (code, _) = merge_texts("a\nb\n", "a\nx\n", "a\ny\n", "-o \"x\"");
        assert_eq!(code, 3);
    }
}
