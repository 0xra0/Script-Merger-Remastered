//! Port of KDiff3's merge-block machinery: `MergeEditLine`, `MergeBlock`,
//! `MergeBlockList` (`buildFromDiff3`, `updateDefaults`,
//! `dectectWhiteSpaceConflict`, `removeEmptySource`) from
//! `MergeEditLine.cpp`, plus the auto-merge counting from
//! `MergeResultWindow`. The GUI editing state (`mStr`, modified flags) is
//! kept where the algorithm needs it; user editing is not part of the
//! built-in merge.

pub use crate::diff3::SRC_NONE;
use crate::diff3::{Diff3Line, Diff3LineList, SrcSelector, SRC_A, SRC_B, SRC_C};

/// The merge detail of a `MergeBlock` (`e_MergeDetails`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeDetails {
    Default,
    NoChange,
    BChanged,
    CChanged,
    BcChanged,
    BcChangedAndEqual,
    BDeleted,
    CDeleted,
    BcDeleted,
    BChangedCDeleted,
    CChangedBDeleted,
    BAdded,
    CAdded,
    BcAdded,
    BcAddedAndEqual,
}

/// One editable line of a merge block.
#[derive(Debug, Clone)]
pub struct MergeEditLine {
    /// Index into the `Diff3LineList` node vector.
    id3l: usize,
    src: SrcSelector,
    line_removed: bool,
    changed: bool,
    str_override: Option<String>,
}

impl MergeEditLine {
    pub fn new(id3l: usize) -> Self {
        MergeEditLine {
            id3l,
            src: SRC_NONE,
            line_removed: false,
            changed: false,
            str_override: None,
        }
    }

    pub fn set_conflict(&mut self) {
        self.src = SRC_NONE;
        self.line_removed = false;
        self.changed = false;
        self.str_override = None;
    }

    pub fn set_removed(&mut self, src: SrcSelector) {
        self.src = src;
        self.line_removed = true;
        self.str_override = None;
        self.changed = src == SRC_NONE;
    }

    pub fn is_removed(&self) -> bool {
        self.line_removed
    }

    pub fn set_source(&mut self, src: SrcSelector, line_removed: bool) {
        self.src = src;
        self.line_removed = line_removed;
        if line_removed && src == SRC_NONE {
            self.changed = true;
        } else if src != SRC_NONE {
            self.changed = false;
            self.str_override = None;
        }
    }

    pub fn src(&self) -> SrcSelector {
        self.src
    }

    pub fn id3l(&self) -> usize {
        self.id3l
    }

    pub fn is_conflict(&self) -> bool {
        self.src == SRC_NONE && !self.line_removed && !self.changed
    }

    pub fn is_modified(&self) -> bool {
        self.changed
    }

    /// `MergeEditLine::getString`: the line from the selected source, or an
    /// empty string when removed/conflict/no line exists.
    pub fn get_string(
        &self,
        list: &Diff3LineList,
        data_a: &[char],
        lines_a: &[crate::diff3::LineData],
        data_b: &[char],
        lines_b: &[crate::diff3::LineData],
        data_c: &[char],
        lines_c: &[crate::diff3::LineData],
    ) -> String {
        let d3l = list.node_at(self.id3l);
        if self.is_removed() || (!self.is_modified() && self.src == SRC_NONE) {
            return String::new();
        }
        debug_assert!(self.src == SRC_A || self.src == SRC_B || self.src == SRC_C);
        let (chars, index) = match self.src {
            SRC_A => (data_a, d3l.line_a),
            SRC_B => (data_b, d3l.line_b),
            SRC_C => (data_c, d3l.line_c),
            _ => return String::new(),
        };
        if index < 0 {
            return String::new();
        }
        let line = &lines_a_placeholder(lines_a, lines_b, lines_c, self.src)[index as usize];
        chars[line.offset..line.offset + line.size].iter().collect()
    }
}

fn lines_a_placeholder<'a>(
    lines_a: &'a [crate::diff3::LineData],
    lines_b: &'a [crate::diff3::LineData],
    lines_c: &'a [crate::diff3::LineData],
    src: SrcSelector,
) -> &'a [crate::diff3::LineData] {
    match src {
        SRC_A => lines_a,
        SRC_B => lines_b,
        SRC_C => lines_c,
        _ => lines_a,
    }
}

/// Port of `MergeBlock`.
#[derive(Debug, Clone)]
pub struct MergeBlock {
    pub id3l: usize,
    #[allow(dead_code)]
    pub d3l_line_idx: i64,
    src_range_length: i64,
    merge_details: MergeDetails,
    pub b_conflict: bool,
    pub b_white_space_conflict: bool,
    pub b_delta: bool,
    src_select: SrcSelector,
    pub list: Vec<MergeEditLine>,
}

impl MergeBlock {
    /// `MergeBlock::isSameKind`.
    fn is_same_kind(&self, other: &MergeBlock, list: &Diff3LineList) -> bool {
        if self.b_conflict && other.b_conflict {
            let mine = list.node_at(self.id3l);
            let theirs = list.node_at(other.id3l);
            mine.is_equal_ac() == theirs.is_equal_ac() && mine.is_equal_ab() == theirs.is_equal_ab()
        } else {
            (!self.b_conflict
                && !other.b_conflict
                && self.b_delta
                && other.b_delta
                && self.src_select == other.src_select
                && (self.merge_details == other.merge_details
                    || (self.merge_details != MergeDetails::BcAddedAndEqual
                        && other.merge_details != MergeDetails::BcAddedAndEqual)))
                || (!self.b_delta && !other.b_delta)
        }
    }

    /// `MergeBlock::mergeOneLine`.
    fn merge_one_line(&mut self, diff_rec: &Diff3Line, two_inputs: bool) -> bool {
        self.merge_details = MergeDetails::Default;
        self.b_conflict = false;
        let mut b_line_removed = false;
        self.src_select = SRC_NONE;

        if two_inputs {
            if diff_rec.is_valid_a() && diff_rec.is_valid_b() {
                if !diff_rec.fine.ab {
                    self.merge_details = MergeDetails::NoChange;
                    self.src_select = SRC_A;
                } else {
                    self.merge_details = MergeDetails::BChanged;
                    self.b_conflict = true;
                }
            } else {
                self.merge_details = MergeDetails::BDeleted;
                self.b_conflict = true;
            }
            return b_line_removed;
        }

        // A is base.
        let (a, b, c) = (
            diff_rec.is_valid_a(),
            diff_rec.is_valid_b(),
            diff_rec.is_valid_c(),
        );
        let (fab, fbc, fca) = (diff_rec.fine.ab, diff_rec.fine.bc, diff_rec.fine.ca);
        if a && b && c {
            if !fab && !fbc && !fca {
                self.merge_details = MergeDetails::NoChange;
                self.src_select = SRC_A;
            } else if !fab && fbc && fca {
                self.merge_details = MergeDetails::CChanged;
                self.src_select = SRC_C;
            } else if fab && fbc && !fca {
                self.merge_details = MergeDetails::BChanged;
                self.src_select = SRC_B;
            } else if fab && !fbc && fca {
                self.merge_details = MergeDetails::BcChangedAndEqual;
                self.src_select = SRC_C;
            } else if fab && fbc && fca {
                self.merge_details = MergeDetails::BcChanged;
                self.b_conflict = true;
            }
        } else if a && b && !c {
            if fab {
                self.merge_details = MergeDetails::BChangedCDeleted;
                self.b_conflict = true;
            } else {
                self.merge_details = MergeDetails::CDeleted;
                b_line_removed = true;
                self.src_select = SRC_C;
            }
        } else if a && !b && c {
            if fca {
                self.merge_details = MergeDetails::CChangedBDeleted;
                self.b_conflict = true;
            } else {
                self.merge_details = MergeDetails::BDeleted;
                b_line_removed = true;
                self.src_select = SRC_B;
            }
        } else if !a && b && c {
            if fbc {
                self.merge_details = MergeDetails::BcAdded;
                self.b_conflict = true;
            } else {
                // B == C
                self.merge_details = MergeDetails::BcAddedAndEqual;
                self.src_select = SRC_C;
            }
        } else if !a && !b && c {
            self.merge_details = MergeDetails::CAdded;
            self.src_select = SRC_C;
        } else if !a && b && !c {
            self.merge_details = MergeDetails::BAdded;
            self.src_select = SRC_B;
        } else if a && !b && !c {
            self.merge_details = MergeDetails::BcDeleted;
            b_line_removed = true;
            self.src_select = SRC_C;
        }
        b_line_removed
    }

    /// `MergeBlock::dectectWhiteSpaceConflict`.
    fn detect_white_space_conflict(&mut self, d: &Diff3Line, is_three_way: bool) {
        if self.b_conflict
            && ((!is_three_way
                && (d.is_equal_ab() || (d.is_white_line(SRC_A) && d.is_white_line(SRC_B))))
                || (is_three_way
                    && ((d.is_equal_ab() && d.is_equal_ac())
                        || (d.is_white_line(SRC_A)
                            && d.is_white_line(SRC_B)
                            && d.is_white_line(SRC_C)))))
        {
            self.b_white_space_conflict = true;
        }
    }

    /// `MergeBlock::removeEmptySource`.
    pub fn remove_empty_source(&mut self, list: &Diff3LineList) {
        let mut old_src_line: i32 = -1;
        let mut old_src: SrcSelector = -1;
        let mut kept: Vec<MergeEditLine> = Vec::with_capacity(self.list.len());
        for mel in &self.list {
            let melsrc = mel.src();
            let src_line = if mel.is_removed() {
                -1
            } else {
                let d3l = list.node_at(mel.id3l());
                match melsrc {
                    SRC_A => d3l.line_a,
                    SRC_B => d3l.line_b,
                    SRC_C => d3l.line_c,
                    _ => -1,
                }
            };
            // At least one line remains because old_src != melsrc for the
            // first line in the list; other empty lines are removed.
            if !(src_line < 0 && old_src_line < 0 && old_src == melsrc) {
                kept.push(mel.clone());
            }
            old_src_line = src_line;
            old_src = melsrc;
        }
        self.list = kept;
    }

    pub fn is_conflict(&self) -> bool {
        self.b_conflict
    }
    pub fn is_white_space_conflict(&self) -> bool {
        self.b_white_space_conflict
    }
    pub fn is_delta(&self) -> bool {
        self.b_delta
    }
    pub fn source(&self) -> SrcSelector {
        self.src_select
    }
    pub fn has_modified_text(&self) -> bool {
        self.list.iter().any(|mel| mel.is_modified())
    }
    pub fn src_range_length(&self) -> i64 {
        self.src_range_length
    }
}

/// Port of `MergeBlockList` (`std::list<MergeBlock>`).
#[derive(Debug, Clone, Default)]
pub struct MergeBlockList {
    pub blocks: Vec<MergeBlock>,
}

impl MergeBlockList {
    /// `MergeBlockList::buildFromDiff3`.
    pub fn build_from_diff3(&mut self, diff3_list: &Diff3LineList, is_three_way: bool) {
        self.blocks.clear();
        let indices = diff3_list.iter_indices();
        for (line_idx, &node_index) in indices.iter().enumerate() {
            let d = diff3_list.node_at(node_index as usize).clone();
            let mut mb = MergeBlock {
                id3l: node_index as usize,
                d3l_line_idx: line_idx as i64,
                src_range_length: 1,
                merge_details: MergeDetails::Default,
                b_conflict: false,
                b_white_space_conflict: false,
                b_delta: false,
                src_select: SRC_NONE,
                list: Vec::new(),
            };
            let b_line_removed = mb.merge_one_line(&d, !is_three_way);
            mb.detect_white_space_conflict(&d, is_three_way);

            mb.b_delta = mb.src_select != SRC_A;
            let mb_is_conflict = mb.b_conflict;

            let b_same = match self.blocks.last() {
                Some(l_back) => mb.is_same_kind(l_back, diff3_list),
                None => false,
            };

            if b_same {
                let l_back = self.blocks.last_mut().unwrap();
                l_back.src_range_length += 1;
                if l_back.is_white_space_conflict() && !mb.is_white_space_conflict() {
                    l_back.b_white_space_conflict = false;
                }
            } else {
                self.blocks.push(mb);
            }

            // `back()` is the joined previous block when bSame, else the
            // freshly pushed block.
            let back = self.blocks.last_mut().unwrap();
            if !mb_is_conflict {
                let mut mel = MergeEditLine::new(node_index as usize);
                mel.set_source(back.src_select, b_line_removed);
                back.list.push(mel);
            } else if !back.b_conflict || !b_same {
                let mut mel = MergeEditLine::new(node_index as usize);
                mel.set_conflict();
                back.list.push(mel);
            }
        }
    }

    /// `MergeBlockList::updateDefaults`.
    pub fn update_defaults(
        &mut self,
        default_selector: SrcSelector,
        conflicts_only: bool,
        white_space_only: bool,
        diff3_list: &Diff3LineList,
    ) {
        for block_index in 0..self.blocks.len() {
            let (
                is_delta,
                has_modified,
                is_ws_conflict,
                list_empty,
                first_is_conflict,
                id3l,
                range,
            ) = {
                let mb = &self.blocks[block_index];
                (
                    mb.is_delta(),
                    mb.has_modified_text(),
                    mb.is_white_space_conflict(),
                    mb.list.is_empty(),
                    mb.list.first().is_some_and(|mel| mel.is_conflict()),
                    mb.id3l,
                    mb.src_range_length,
                )
            };
            let b_conflict = list_empty || first_is_conflict;
            let should_update = is_delta
                && !(has_modified && (conflicts_only || white_space_only))
                && (!conflicts_only || b_conflict)
                && (!white_space_only || is_ws_conflict);
            if !should_update {
                continue;
            }

            let mb = &mut self.blocks[block_index];
            mb.list.clear();
            if default_selector < SRC_A {
                let mut mel = MergeEditLine::new(id3l);
                mel.set_conflict();
                mb.b_conflict = true;
                mb.list.push(mel);
            } else {
                // `id3l` is an arena node index; walk the list from there
                // like the C++ iterator.
                let mut node_index = id3l as i32;
                for _ in 0..range {
                    let d3l = diff3_list.node_at(node_index as usize);
                    let src_line = match default_selector {
                        SRC_A => d3l.line_a,
                        SRC_B => d3l.line_b,
                        SRC_C => d3l.line_c,
                        _ => -1,
                    };
                    if src_line >= 0 {
                        let mut mel = MergeEditLine::new(node_index as usize);
                        mel.set_source(default_selector, false);
                        mb.list.push(mel);
                    }
                    node_index = diff3_list.next_index(node_index);
                }

                if mb.list.is_empty() {
                    // Make a line nevertheless.
                    let mut mel = MergeEditLine::new(id3l);
                    mel.set_removed(default_selector);
                    mb.list.push(mel);
                }
            }
        }
    }

    /// Number of unsolved conflicts (`MergeResultWindow::getNumberOfUnsolvedConflicts`).
    pub fn number_of_unsolved_conflicts(&self) -> i32 {
        let mut count = 0;
        for mb in &self.blocks {
            if mb.list.first().is_some_and(|mel| mel.is_conflict()) {
                count += 1;
            }
        }
        count
    }
}
