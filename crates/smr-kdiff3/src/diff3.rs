//! Port of KDiff3's `diff.cpp`: `Diff`, `DiffList`, `LineData`,
//! `Diff3Line` and `Diff3LineList`, including the diff3 alignment
//! algorithms (`calcDiff3LineListUsingAB/AC/BC`, `calcDiff3LineListTrim`),
//! `fineDiff` and `calcWhiteDiff3Lines`.
//!
//! The C++ `Diff3LineList` is a `std::list`; iterators stay valid across
//! inserts. This port mirrors that with an arena-backed doubly linked list
//! whose node indices are stable across insertion and removal.

use crate::gnudiff::{self, Change};

/// A source selector: 1 = A (base), 2 = B, 3 = C. 0 = none.
pub type SrcSelector = i32;
pub const SRC_NONE: SrcSelector = 0;
pub const SRC_A: SrcSelector = 1;
pub const SRC_B: SrcSelector = 2;
pub const SRC_C: SrcSelector = 3;

/// C `isspace` over Latin-1 (see gnudiff.rs).
pub fn is_space(c: char) -> bool {
    let code = if (c as u32) <= 0xFF { c as u32 } else { 0 };
    matches!(code, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

/// One line of a source: a span of the source's unicode buffer, which holds
/// all lines joined with `'\n'`.
#[derive(Debug, Clone, Copy)]
pub struct LineData {
    pub offset: usize,
    pub size: usize,
    pub first_non_white: usize,
}

/// The characters of a line, from the shared buffer.
pub fn line_chars<'a>(buffer: &'a [char], line: &LineData) -> &'a [char] {
    &buffer[line.offset..line.offset + line.size]
}

/// `LineData::equal` with `g_bIgnoreWhiteSpace = true`: two lines are equal
/// when their whitespace-stripped character sequences are equal.
pub fn lines_equal(buffer1: &[char], l1: &LineData, buffer2: &[char], l2: &LineData) -> bool {
    let mut a = line_chars(buffer1, l1)
        .iter()
        .copied()
        .filter(|c| !is_space(*c));
    let mut b = line_chars(buffer2, l2)
        .iter()
        .copied()
        .filter(|c| !is_space(*c));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (x, y) if x == y => continue,
            _ => return false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Diff {
    pub nof_equals: i64,
    pub diff1: i64,
    pub diff2: i64,
}

impl Diff {
    fn new(nof_equals: i64, diff1: i64, diff2: i64) -> Self {
        Diff {
            nof_equals,
            diff1,
            diff2,
        }
    }
    #[allow(dead_code)]
    fn is_empty(&self) -> bool {
        self.nof_equals == 0 && self.diff1 == 0 && self.diff2 == 0
    }
    fn refine(&mut self) {
        if self.nof_equals < 4 && (self.diff1 > 0 || self.diff2 > 0) {
            self.diff1 += self.nof_equals;
            self.diff2 += self.nof_equals;
            self.nof_equals = 0;
        }
    }
}

pub type DiffList = Vec<Diff>;

/// Port of `DiffList::runDiff`: the line diff between two ranges of
/// `LineData` vectors, using the GNU diff core.
pub fn run_diff(
    lines1: &[LineData],
    index1: usize,
    size1: i64,
    buffer1: &[char],
    lines2: &[LineData],
    index2: usize,
    size2: i64,
    buffer2: &[char],
) -> DiffList {
    let mut list: DiffList = Vec::new();

    if size1 == 0 || size2 == 0 {
        // The C++ guard also checks for null buffers, which cannot happen
        // here; an equal pair of empty buffers becomes one equal entry.
        if size1 == size2 {
            list.push(Diff::new(size1, 0, 0));
        } else {
            list.push(Diff::new(0, size1, size2));
        }
        return list;
    }

    // The buffer span from the first line's start to the last line's end,
    // like `comparisonInput.file[N].buffer/buffered`.
    let last1 = &lines1[index1 + size1 as usize - 1];
    let last2 = &lines2[index2 + size2 as usize - 1];
    let buf1 = &buffer1[lines1[index1].offset..last1.offset + last1.size];
    let buf2 = &buffer2[lines2[index2].offset..last2.offset + last2.size];

    let (script, file0, file1) = gnudiff::diff_2_files(buf1, buf2);

    let equal_lines_at_start = file0.prefix_lines as i64;
    let mut current_line1: i64 = 0;
    let mut current_line2: i64 = 0;
    for e in &script {
        let Change {
            line0,
            line1,
            deleted,
            inserted,
        } = *e;
        let number_of_equals = line0 - current_line1;
        debug_assert_eq!(number_of_equals, line1 - current_line2);
        list.push(Diff::new(number_of_equals, deleted, inserted));
        current_line1 += number_of_equals + deleted;
        current_line2 += number_of_equals + inserted;
    }
    let _ = file1;

    if list.is_empty() {
        let number_of_equals = size1.min(size2);
        list.push(Diff::new(
            number_of_equals,
            size1 - number_of_equals,
            size2 - number_of_equals,
        ));
    } else {
        let front = &mut list[0];
        front.nof_equals += equal_lines_at_start;
        current_line1 += equal_lines_at_start;
        current_line2 += equal_lines_at_start;

        let nof_equals = (size1 - current_line1).min(size2 - current_line2);
        if nof_equals == 0 {
            let back = list.last_mut().unwrap();
            back.diff1 += size1 - current_line1;
            back.diff2 += size2 - current_line2;
        } else {
            list.push(Diff::new(
                nof_equals,
                size1 - current_line1 - nof_equals,
                size2 - current_line2 - nof_equals,
            ));
        }
    }

    list
}

/// Port of `DiffList::calcDiff`: the character-level fine diff between two
/// lines. `max_search_range` is 500 in all kdiff3 call sites.
#[allow(clippy::collapsible_if, clippy::collapsible_else_if)]
pub fn calc_diff(line1: &[char], line2: &[char], max_search_range: i64) -> DiffList {
    let mut list: DiffList = Vec::new();

    let rem1 = line1.len() as i64; // p1end - p1 is always the remaining count
    let rem2 = line2.len() as i64;
    let mut pos1: i64 = 0; // p1 - line1.begin()
    let mut pos2: i64 = 0;

    // The C++ loop is capped at roughly 50 MB of Diff entries.
    while (list.len() * std::mem::size_of::<Diff>() + std::mem::size_of::<DiffList>())
        < (50usize << 20)
    {
        let mut nof_equals: i64 = 0;
        while pos1 < rem1 && pos2 < rem2 && line1[pos1 as usize] == line2[pos2 as usize] {
            pos1 += 1;
            pos2 += 1;
            nof_equals += 1;
        }

        let mut best_valid = false;
        let mut best_i1: i64 = 0;
        let mut best_i2: i64 = 0;
        let mut i1: i64 = 0;

        loop {
            // `&p1[i1] == p1end` means i1 == rem1 - pos1.
            if pos1 + i1 == rem1 || (best_valid && i1 >= best_i1 + best_i2) {
                break;
            }
            let mut i2: i64 = 0;
            while i2 < max_search_range {
                if pos2 + i2 == rem2 || (best_valid && i1 + i2 >= best_i1 + best_i2) {
                    break;
                } else if line2[(pos2 + i2) as usize] == line1[(pos1 + i1) as usize]
                    && ((i1 - i2).abs() < 3
                        || (pos2 + i2 + 1 == rem2 && pos1 + i1 + 1 == rem1)
                        || (pos2 + i2 + 1 != rem2
                            && pos1 + i1 + 1 != rem1
                            && line2[(pos2 + i2 + 1) as usize] == line1[(pos1 + i1 + 1) as usize]))
                {
                    if i1 + i2 < best_i1 + best_i2 || !best_valid {
                        best_i1 = i1;
                        best_i2 = i2;
                        best_valid = true;
                        break;
                    }
                }
                i2 += 1;
            }
            i1 += 1;
        }

        let mut b_end_reached = false;
        if best_valid {
            // The match was found using the strict search. Go back if there
            // are non-strict matches.
            while best_i1 >= 1
                && best_i2 >= 1
                && line1[(pos1 + best_i1 - 1) as usize] == line2[(pos2 + best_i2 - 1) as usize]
            {
                best_i1 -= 1;
                best_i2 -= 1;
            }
            list.push(Diff::new(nof_equals, best_i1, best_i2));
            pos1 += best_i1;
            pos2 += best_i2;
        } else {
            list.push(Diff::new(nof_equals, rem1 - pos1, rem2 - pos2));
            b_end_reached = true;
        }

        // A match can unfortunately swallow later equal parts. Redo the
        // matching from the end when that would be a better match.
        let mut nof_unmatched: i64 = 0;
        let mut pu1 = pos1 - 1;
        let mut pu2 = pos2 - 1;
        while pu1 >= 0 && pu2 >= 0 && line1[pu1 as usize] == line2[pu2 as usize] {
            nof_unmatched += 1;
            pu1 -= 1;
            pu2 -= 1;
        }

        if nof_unmatched > 0 {
            let mut d = *list.last().unwrap();
            let orig_back = d;
            list.pop();

            while nof_unmatched > 0 {
                if d.diff1 > 0 && d.diff2 > 0 {
                    d.diff1 -= 1;
                    d.diff2 -= 1;
                    nof_unmatched -= 1;
                } else if d.nof_equals > 0 {
                    d.nof_equals -= 1;
                    nof_unmatched -= 1;
                }

                if d.nof_equals == 0 && (d.diff1 == 0 || d.diff2 == 0) && nof_unmatched > 0 {
                    if list.is_empty() {
                        break;
                    }
                    let back = *list.last().unwrap();
                    d.nof_equals += back.nof_equals;
                    d.diff1 += back.diff1;
                    d.diff2 += back.diff2;
                    list.pop();
                    b_end_reached = false;
                }
            }

            if b_end_reached {
                list.push(orig_back);
            } else {
                // p1 = pu1 + 1 + nofUnmatched (which is the original position).
                pos1 = pu1 + 1 + nof_unmatched;
                pos2 = pu2 + 1 + nof_unmatched;
                list.push(d);
            }
        }
        if b_end_reached {
            break;
        }
    }

    list
}

/// Port of `DiffList::optimize`.
pub fn optimize(list: &mut DiffList) {
    let mut useful_fine_diff = false;
    for diff in list.iter() {
        if diff.nof_equals >= 4 {
            useful_fine_diff = true;
            break;
        }
    }
    for (index, diff) in (0_i64..).zip(list.iter_mut()) {
        if !useful_fine_diff || index <= 0 {
            diff.refine();
        }
    }
}

/// Fine diff presence flags of a `Diff3Line` (`pFineAB/BC/CA` non-null).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FineDiffFlags {
    pub ab: bool,
    pub bc: bool,
    pub ca: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diff3Line {
    pub line_a: i32,
    pub line_b: i32,
    pub line_c: i32,

    /// True when equal or only white-space changes exist.
    pub b_a_eq_c: bool,
    pub b_b_eq_c: bool,
    pub b_a_eq_b: bool,

    pub b_white_line_a: bool,
    pub b_white_line_b: bool,
    pub b_white_line_c: bool,

    pub fine: FineDiffFlags,
}

impl Default for Diff3Line {
    fn default() -> Self {
        Diff3Line {
            line_a: -1,
            line_b: -1,
            line_c: -1,
            b_a_eq_c: false,
            b_b_eq_c: false,
            b_a_eq_b: false,
            b_white_line_a: false,
            b_white_line_b: false,
            b_white_line_c: false,
            fine: FineDiffFlags::default(),
        }
    }
}

impl Diff3Line {
    pub fn is_valid_a(&self) -> bool {
        self.line_a >= 0
    }
    pub fn is_valid_b(&self) -> bool {
        self.line_b >= 0
    }
    pub fn is_valid_c(&self) -> bool {
        self.line_c >= 0
    }
    pub fn is_equal_ab(&self) -> bool {
        self.b_a_eq_b
    }
    pub fn is_equal_ac(&self) -> bool {
        self.b_a_eq_c
    }
    pub fn is_equal_bc(&self) -> bool {
        self.b_b_eq_c
    }
    pub fn is_white_line(&self, src: SrcSelector) -> bool {
        match src {
            SRC_A => self.b_white_line_a,
            SRC_B => self.b_white_line_b,
            SRC_C => self.b_white_line_c,
            _ => false,
        }
    }
    fn set_line(&mut self, src: SrcSelector, line: i32) {
        match src {
            SRC_A => self.line_a = line,
            SRC_B => self.line_b = line,
            SRC_C => self.line_c = line,
            _ => {}
        }
    }
    fn get_line(&self, src: SrcSelector) -> i32 {
        match src {
            SRC_A => self.line_a,
            SRC_B => self.line_b,
            SRC_C => self.line_c,
            _ => -1,
        }
    }
    fn invalidate_line(&mut self, src: SrcSelector) {
        self.set_line(src, -1);
    }
    /// A default-constructed `Diff3Line`: all lines invalid, no flags.
    pub fn is_empty_entry(&self) -> bool {
        self.line_a < 0
            && self.line_b < 0
            && self.line_c < 0
            && !self.b_a_eq_c
            && !self.b_b_eq_c
            && !self.b_a_eq_b
    }
}

/// Arena-backed doubly linked list with stable node indices, standing in for
/// `std::list<Diff3Line>`. `END` is the past-the-end iterator.
pub struct Diff3LineList {
    nodes: Vec<Node>,
    head: i32,
    tail: i32,
    len: usize,
}

pub const END: i32 = i32::MAX;

struct Node {
    d3l: Diff3Line,
    prev: i32,
    next: i32,
    alive: bool,
}

impl Default for Diff3LineList {
    fn default() -> Self {
        Self::new()
    }
}

impl Diff3LineList {
    pub fn new() -> Self {
        Diff3LineList {
            nodes: Vec::new(),
            head: END,
            tail: END,
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn node(&self, index: i32) -> &Diff3Line {
        &self.nodes[index as usize].d3l
    }

    fn node_mut(&mut self, index: i32) -> &mut Diff3Line {
        &mut self.nodes[index as usize].d3l
    }

    fn next_of(&self, index: i32) -> i32 {
        if index == END {
            END
        } else {
            self.nodes[index as usize].next
        }
    }

    /// `++iterator`, with C++'s unchecked past-the-end increment guarded.
    fn advance(&self, index: i32) -> i32 {
        debug_assert!(index != END, "advancing past end");
        self.next_of(index)
    }

    fn push_back(&mut self, d3l: Diff3Line) -> i32 {
        let index = self.nodes.len() as i32;
        self.nodes.push(Node {
            d3l,
            prev: self.tail,
            next: END,
            alive: true,
        });
        if self.tail != END {
            self.nodes[self.tail as usize].next = index;
        } else {
            self.head = index;
        }
        self.tail = index;
        self.len += 1;
        index
    }

    /// `insert(iterator, value)`: insert before `before` (END appends).
    fn insert_before(&mut self, before: i32, d3l: Diff3Line) -> i32 {
        if before == END {
            return self.push_back(d3l);
        }
        let index = self.nodes.len() as i32;
        let prev = self.nodes[before as usize].prev;
        self.nodes.push(Node {
            d3l,
            prev,
            next: before,
            alive: true,
        });
        self.nodes[before as usize].prev = index;
        if prev != END {
            self.nodes[prev as usize].next = index;
        } else {
            self.head = index;
        }
        self.len += 1;
        index
    }

    /// `erase(iterator)`: unlink the node (its index stays reserved).
    fn erase(&mut self, index: i32) {
        debug_assert!(index != END);
        let node = &mut self.nodes[index as usize];
        let prev = node.prev;
        let next = node.next;
        node.alive = false;
        if prev != END {
            self.nodes[prev as usize].next = next;
        } else {
            self.head = next;
        }
        if next != END {
            self.nodes[next as usize].prev = prev;
        } else {
            self.tail = prev;
        }
        self.len -= 1;
    }

    /// `remove(value)`: erase every node equal to `value`.
    fn remove_matching(&mut self, value: &Diff3Line) {
        let mut it = self.head;
        while it != END {
            let next = self.next_of(it);
            if self.node(it) == value {
                self.erase(it);
            }
            it = next;
        }
    }

    pub fn iter_indices(&self) -> Vec<i32> {
        let mut result = Vec::with_capacity(self.len);
        let mut it = self.head;
        while it != END {
            result.push(it);
            it = self.next_of(it);
        }
        result
    }

    /// First step: build the list for A and B from the A<->B diff.
    /// Port of `calcDiff3LineListUsingAB`.
    pub fn calc_diff3_line_list_using_ab(&mut self, diff_list_ab: &DiffList) {
        let mut line_a: i32 = 0;
        let mut line_b: i32 = 0;

        for d in diff_list_ab {
            let mut d = *d;
            while d.nof_equals > 0 {
                let d3l = Diff3Line {
                    b_a_eq_b: true,
                    line_a,
                    line_b,
                    ..Diff3Line::default()
                };
                d.nof_equals -= 1;
                line_a += 1;
                line_b += 1;
                self.push_back(d3l);
            }

            while d.diff1 > 0 && d.diff2 > 0 {
                let mut d3l = Diff3Line::default();
                d3l.set_line(SRC_A, line_a);
                d3l.set_line(SRC_B, line_b);
                d.diff1 -= 1;
                d.diff2 -= 1;
                line_a += 1;
                line_b += 1;
                self.push_back(d3l);
            }

            while d.diff1 > 0 {
                let mut d3l = Diff3Line::default();
                d3l.set_line(SRC_A, line_a);
                d.diff1 -= 1;
                line_a += 1;
                self.push_back(d3l);
            }

            while d.diff2 > 0 {
                let mut d3l = Diff3Line::default();
                d3l.set_line(SRC_B, line_b);
                d.diff2 -= 1;
                line_b += 1;
                self.push_back(d3l);
            }
        }
    }

    /// Second step: insert the lines of C using the A<->C diff.
    /// Port of `calcDiff3LineListUsingAC`.
    pub fn calc_diff3_line_list_using_ac(&mut self, diff_list_ac: &DiffList) {
        let mut i3 = self.head;
        let mut line_a: i32 = 0;
        let mut line_c: i32 = 0;

        for d in diff_list_ac {
            let mut d = *d;

            while d.nof_equals > 0 {
                // Find the corresponding lineA.
                while i3 != END && self.node(i3).line_a != line_a {
                    i3 = self.advance(i3);
                }
                assert!(i3 != END, "calcDiff3LineListUsingAC: lineA not found");

                self.node_mut(i3).set_line(SRC_C, line_c);
                let is_equal_ab = self.node(i3).is_equal_ab();
                let node = self.node_mut(i3);
                node.b_a_eq_c = true;
                node.b_b_eq_c = is_equal_ab;

                d.nof_equals -= 1;
                line_a += 1;
                line_c += 1;
                i3 = self.advance(i3);
            }

            while d.diff1 > 0 && d.diff2 > 0 {
                let mut d3l = Diff3Line::default();
                d3l.set_line(SRC_C, line_c);
                self.insert_before(i3, d3l);
                d.diff1 -= 1;
                d.diff2 -= 1;
                line_a += 1;
                line_c += 1;
            }

            line_a += d.diff1 as i32;

            while d.diff2 > 0 {
                let mut d3l = Diff3Line::default();
                d3l.set_line(SRC_C, line_c);
                self.insert_before(i3, d3l);
                d.diff2 -= 1;
                line_c += 1;
            }
        }
    }

    /// Third step: improve the position of the C lines using the B<->C diff.
    /// Port of `calcDiff3LineListUsingBC`.
    pub fn calc_diff3_line_list_using_bc(&mut self, diff_list_bc: &DiffList) {
        let mut i3b = self.head;
        let mut i3c = self.head;
        let mut line_b: i32 = 0;
        let mut line_c: i32 = 0;

        for d in diff_list_bc {
            let mut d = *d;

            while d.nof_equals > 0 {
                // Find the corresponding lineB and lineC.
                while i3b != END && self.node(i3b).line_b != line_b {
                    i3b = self.advance(i3b);
                }
                while i3c != END && self.node(i3c).line_c != line_c {
                    i3c = self.advance(i3c);
                }

                assert!(i3b != END, "calcDiff3LineListUsingBC: lineB not found");
                assert!(i3c != END, "calcDiff3LineListUsingBC: lineC not found");

                if i3b == i3c {
                    self.node_mut(i3b).b_b_eq_c = true;
                } else {
                    // Is it possible to move this line up?
                    // First test which is before: i3c or i3b?
                    let mut i3c1 = i3c;
                    let mut i3b1 = i3b;
                    while i3c1 != i3b && i3b1 != i3c {
                        if i3c1 != END {
                            i3c1 = self.advance(i3c1);
                        }
                        if i3b1 != END {
                            i3b1 = self.advance(i3b1);
                        }
                    }

                    if i3c1 == i3b && !self.node(i3b).is_equal_ab() {
                        // i3c before i3b
                        let mut nof_disturbing_lines: u32 = 0;
                        let mut i3 = i3c;
                        while i3 != i3b && i3 != END {
                            if self.node(i3).is_valid_b() {
                                nof_disturbing_lines += 1;
                            }
                            i3 = self.advance(i3);
                        }

                        if nof_disturbing_lines > 0 {
                            let mut i3_last_equal_a = END;
                            let mut i3 = i3c;
                            while i3 != i3b {
                                if self.node(i3).is_equal_ab() {
                                    i3_last_equal_a = i3;
                                }
                                i3 = self.advance(i3);
                            }

                            let mut before_or_on_equal_line_in_a = i3_last_equal_a != END;

                            // Move the disturbing lines up, out of sight.
                            let mut i3 = i3c;
                            while i3 != i3b {
                                let moved = {
                                    let node = self.node(i3);
                                    node.is_valid_b()
                                        || (before_or_on_equal_line_in_a && node.is_valid_a())
                                };
                                if moved {
                                    let mut d3l = Diff3Line::default();
                                    let (line_b_value, line_a_value, was_equal_ab) = {
                                        let node = self.node(i3);
                                        (node.line_b, node.line_a, node.is_equal_ab())
                                    };
                                    d3l.line_b = line_b_value;
                                    self.node_mut(i3).invalidate_line(SRC_B);

                                    // Move A along if it matched B.
                                    if before_or_on_equal_line_in_a {
                                        d3l.line_a = line_a_value;
                                        d3l.b_a_eq_b = was_equal_ab;
                                        self.node_mut(i3).invalidate_line(SRC_A);
                                        self.node_mut(i3).b_a_eq_c = false;
                                    }

                                    self.node_mut(i3).b_a_eq_b = false;
                                    self.node_mut(i3).b_b_eq_c = false;
                                    self.insert_before(i3c, d3l);
                                }

                                if i3 == i3_last_equal_a {
                                    before_or_on_equal_line_in_a = false;
                                }

                                i3 = self.advance(i3);
                            }
                        }

                        // The line from B can be moved.
                        self.node_mut(i3b).invalidate_line(SRC_B);
                        self.node_mut(i3b).b_a_eq_b = false;
                        self.node_mut(i3b).b_b_eq_c = false;
                        self.node_mut(i3c).set_line(SRC_B, line_b);
                        self.node_mut(i3c).b_b_eq_c = true;
                        let is_equal_ac = self.node(i3c).is_equal_ac();
                        self.node_mut(i3c).b_a_eq_b = is_equal_ac;
                    } else if i3b1 == i3c && !self.node(i3c).is_equal_ac() {
                        let mut nof_disturbing_lines: u32 = 0;
                        let mut i3 = i3b;
                        while i3 != i3c && i3 != END {
                            if self.node(i3).is_valid_c() {
                                nof_disturbing_lines += 1;
                            }
                            i3 = self.advance(i3);
                        }

                        if nof_disturbing_lines > 0 {
                            let mut i3_last_equal_a = END;
                            let mut i3 = i3b;
                            while i3 != i3c {
                                if self.node(i3).is_equal_ac() {
                                    i3_last_equal_a = i3;
                                }
                                i3 = self.advance(i3);
                            }

                            let mut before_or_on_equal_line_in_a = i3_last_equal_a != END;

                            // Move the disturbing lines up.
                            let mut i3 = i3b;
                            while i3 != i3c {
                                let moved = {
                                    let node = self.node(i3);
                                    node.is_valid_c()
                                        || (before_or_on_equal_line_in_a && node.is_valid_a())
                                };
                                if moved {
                                    let mut d3l = Diff3Line::default();
                                    let (line_c_value, line_a_value, was_equal_ac) = {
                                        let node = self.node(i3);
                                        (node.line_c, node.line_a, node.is_equal_ac())
                                    };
                                    d3l.line_c = line_c_value;
                                    self.node_mut(i3).invalidate_line(SRC_C);

                                    // Move A along if it matched C.
                                    if before_or_on_equal_line_in_a {
                                        d3l.line_a = line_a_value;
                                        d3l.b_a_eq_c = was_equal_ac;
                                        self.node_mut(i3).invalidate_line(SRC_A);
                                        self.node_mut(i3).b_a_eq_b = false;
                                    }

                                    self.node_mut(i3).b_a_eq_c = false;
                                    self.node_mut(i3).b_b_eq_c = false;
                                    self.insert_before(i3b, d3l);
                                }

                                if i3 == i3_last_equal_a {
                                    before_or_on_equal_line_in_a = false;
                                }

                                i3 = self.advance(i3);
                            }
                        }

                        // The line from C can be moved.
                        self.node_mut(i3c).invalidate_line(SRC_C);
                        self.node_mut(i3c).b_a_eq_c = false;
                        self.node_mut(i3c).b_b_eq_c = false;
                        self.node_mut(i3b).set_line(SRC_C, line_c);
                        self.node_mut(i3b).b_b_eq_c = true;
                        let is_equal_ab = self.node(i3b).is_equal_ab();
                        self.node_mut(i3b).b_a_eq_c = is_equal_ab;
                    }
                }

                d.nof_equals -= 1;
                line_b += 1;
                line_c += 1;
                i3b = self.advance(i3b);
                i3c = self.advance(i3c);
            }

            while d.diff1 > 0 {
                // Take B from this line and move it up as far as possible.
                let mut i3 = i3b;
                while self.node(i3).line_b != line_b {
                    i3 = self.advance(i3);
                }
                if i3 != i3b && !self.node(i3).is_equal_ab() {
                    let mut d3l = Diff3Line::default();
                    d3l.set_line(SRC_B, line_b);
                    self.insert_before(i3b, d3l);
                    self.node_mut(i3).invalidate_line(SRC_B);
                } else {
                    i3b = i3;
                }
                d.diff1 -= 1;
                line_b += 1;
                i3b = self.advance(i3b);

                if d.diff2 > 0 {
                    d.diff2 -= 1;
                    line_c += 1;
                }
            }

            line_c += d.diff2 as i32;
        }
    }

    /// Fourth step. Port of `calcDiff3LineListTrim` with an empty manual diff
    /// help list (the built-in merge never has manual alignments, so every
    /// `isValidMove` returns true and `correctManualDiffAlignment` is a
    /// no-op).
    pub fn calc_diff3_line_list_trim(
        &mut self,
        data_a: &[char],
        lines_a: &[LineData],
        data_b: &[char],
        lines_b: &[LineData],
        data_c: &[char],
        lines_c: &[LineData],
    ) {
        let d3l_empty = Diff3Line::default();
        self.remove_matching(&d3l_empty);

        let mut look_ahead = self.head;
        let mut i3a = self.head;
        let mut i3b = self.head;
        let mut i3c = self.head;

        let mut line: i64 = 0;
        let mut line_a: i64 = 0;
        let mut line_b: i64 = 0;
        let mut line_c: i64 = 0;

        let equal = |data1: &[char],
                     lines1: &[LineData],
                     index1: i32,
                     data2: &[char],
                     lines2: &[LineData],
                     index2: i32| {
            lines_equal(
                data1,
                &lines1[index1 as usize],
                data2,
                &lines2[index2 as usize],
            )
        };

        while look_ahead != END {
            let la = self.node(look_ahead).clone();

            if line > line_a
                && la.is_valid_a()
                && self.node(i3a).is_valid_b()
                && self.node(i3a).is_equal_bc()
                && equal(
                    data_a,
                    lines_a,
                    la.line_a,
                    data_b,
                    lines_b,
                    self.node(i3a).line_b,
                )
            {
                // Empty space for A. A matches B and C in the empty line.
                self.node_mut(i3a).line_a = la.line_a;
                self.node_mut(i3a).b_a_eq_b = true;
                self.node_mut(i3a).b_a_eq_c = true;

                self.node_mut(look_ahead).invalidate_line(SRC_A);
                self.node_mut(look_ahead).b_a_eq_b = false;
                self.node_mut(look_ahead).b_a_eq_c = false;
                i3a = self.advance(i3a);
                line_a += 1;
            }

            let la = self.node(look_ahead).clone();
            if line > line_b
                && la.is_valid_b()
                && self.node(i3b).is_valid_a()
                && self.node(i3b).is_equal_ac()
                && equal(
                    data_b,
                    lines_b,
                    la.line_b,
                    data_a,
                    lines_a,
                    self.node(i3b).line_a,
                )
            {
                // Empty space for B. B matches A and C in the empty line.
                self.node_mut(i3b).line_b = la.line_b;
                self.node_mut(i3b).b_a_eq_b = true;
                self.node_mut(i3b).b_b_eq_c = true;
                self.node_mut(look_ahead).invalidate_line(SRC_B);
                self.node_mut(look_ahead).b_a_eq_b = false;
                self.node_mut(look_ahead).b_b_eq_c = false;
                i3b = self.advance(i3b);
                line_b += 1;
            }

            let la = self.node(look_ahead).clone();
            if line > line_c
                && la.is_valid_c()
                && self.node(i3c).is_valid_a()
                && self.node(i3c).is_equal_ab()
                && equal(
                    data_c,
                    lines_c,
                    la.line_c,
                    data_a,
                    lines_a,
                    self.node(i3c).line_a,
                )
            {
                // Empty space for C. C matches A and B in the empty line.
                self.node_mut(i3c).line_c = la.line_c;
                self.node_mut(i3c).b_a_eq_c = true;
                self.node_mut(i3c).b_b_eq_c = true;
                self.node_mut(look_ahead).invalidate_line(SRC_C);
                self.node_mut(look_ahead).b_a_eq_c = false;
                self.node_mut(look_ahead).b_b_eq_c = false;
                i3c = self.advance(i3c);
                line_c += 1;
            }

            let la = self.node(look_ahead).clone();
            if line > line_a && la.is_valid_a() && !la.is_equal_ab() && !la.is_equal_ac() {
                // Empty space for A. A doesn't match B or C. Move it up.
                self.node_mut(i3a).line_a = la.line_a;
                self.node_mut(look_ahead).invalidate_line(SRC_A);

                if self.node(i3a).is_valid_b()
                    && equal(
                        data_a,
                        lines_a,
                        self.node(i3a).line_a,
                        data_b,
                        lines_b,
                        self.node(i3a).line_b,
                    )
                {
                    self.node_mut(i3a).b_a_eq_b = true;
                }
                if (self.node(i3a).is_equal_ab() && self.node(i3a).is_equal_bc())
                    || (self.node(i3a).is_valid_c()
                        && equal(
                            data_a,
                            lines_a,
                            self.node(i3a).line_a,
                            data_c,
                            lines_c,
                            self.node(i3a).line_c,
                        ))
                {
                    self.node_mut(i3a).b_a_eq_c = true;
                }

                i3a = self.advance(i3a);
                line_a += 1;
            }

            let la = self.node(look_ahead).clone();
            if line > line_b && la.is_valid_b() && !la.is_equal_ab() && !la.is_equal_bc() {
                // Empty space for B. B matches neither A nor C. Move B up.
                self.node_mut(i3b).line_b = la.line_b;
                self.node_mut(look_ahead).invalidate_line(SRC_B);

                if self.node(i3b).is_valid_a()
                    && equal(
                        data_a,
                        lines_a,
                        self.node(i3b).line_a,
                        data_b,
                        lines_b,
                        self.node(i3b).line_b,
                    )
                {
                    self.node_mut(i3b).b_a_eq_b = true;
                }
                if (self.node(i3b).is_equal_ab() && self.node(i3b).is_equal_ac())
                    || (self.node(i3b).is_valid_c()
                        && equal(
                            data_b,
                            lines_b,
                            self.node(i3b).line_b,
                            data_c,
                            lines_c,
                            self.node(i3b).line_c,
                        ))
                {
                    self.node_mut(i3b).b_b_eq_c = true;
                }

                i3b = self.advance(i3b);
                line_b += 1;
            }

            let la = self.node(look_ahead).clone();
            if line > line_c && la.is_valid_c() && !la.is_equal_ac() && !la.is_equal_bc() {
                // Empty space for C. C matches neither A nor B. Move C up.
                self.node_mut(i3c).line_c = la.line_c;
                self.node_mut(look_ahead).invalidate_line(SRC_C);

                if self.node(i3c).is_valid_a()
                    && equal(
                        data_a,
                        lines_a,
                        self.node(i3c).line_a,
                        data_c,
                        lines_c,
                        self.node(i3c).line_c,
                    )
                {
                    self.node_mut(i3c).b_a_eq_c = true;
                }
                if (self.node(i3c).is_equal_ac() && self.node(i3c).is_equal_ab())
                    || (self.node(i3c).is_valid_b()
                        && equal(
                            data_b,
                            lines_b,
                            self.node(i3c).line_b,
                            data_c,
                            lines_c,
                            self.node(i3c).line_c,
                        ))
                {
                    self.node_mut(i3c).b_b_eq_c = true;
                }

                i3c = self.advance(i3c);
                line_c += 1;
            }

            let la = self.node(look_ahead).clone();
            if line > line_a
                && line > line_b
                && la.is_valid_a()
                && la.is_equal_ab()
                && !la.is_equal_ac()
            {
                // Empty space for A and B. A matches B, but not C. Move A & B up.
                let i = if line_a > line_b { i3a } else { i3b };
                let l = line_a.max(line_b);

                {
                    let node = self.node(i);
                    let la_node = self.node(look_ahead);
                    let _ = (node, la_node);
                }
                self.node_mut(i).line_a = la.line_a;
                self.node_mut(i).line_b = la.line_b;
                self.node_mut(i).b_a_eq_b = true;

                if self.node(i).is_valid_c()
                    && equal(
                        data_a,
                        lines_a,
                        self.node(i).line_a,
                        data_c,
                        lines_c,
                        self.node(i).line_c,
                    )
                {
                    self.node_mut(i).b_a_eq_c = true;
                    self.node_mut(i).b_b_eq_c = true;
                }

                self.node_mut(look_ahead).invalidate_line(SRC_A);
                self.node_mut(look_ahead).invalidate_line(SRC_B);
                self.node_mut(look_ahead).b_a_eq_b = false;
                i3a = i;
                i3b = i;
                i3a = self.advance(i3a);
                i3b = self.advance(i3b);
                line_a = l + 1;
                line_b = l + 1;
            } else if line > line_a
                && line > line_c
                && la.is_valid_a()
                && la.is_equal_ac()
                && !la.is_equal_ab()
            {
                // Empty space for A and C. A matches C, but not B. Move A & C up.
                let i = if line_a > line_c { i3a } else { i3c };
                let l = line_a.max(line_c);

                self.node_mut(i).line_a = la.line_a;
                self.node_mut(i).line_c = la.line_c;
                self.node_mut(i).b_a_eq_c = true;

                if self.node(i).is_valid_b()
                    && equal(
                        data_a,
                        lines_a,
                        self.node(i).line_a,
                        data_b,
                        lines_b,
                        self.node(i).line_b,
                    )
                {
                    self.node_mut(i).b_a_eq_b = true;
                    self.node_mut(i).b_b_eq_c = true;
                }

                self.node_mut(look_ahead).invalidate_line(SRC_A);
                self.node_mut(look_ahead).invalidate_line(SRC_C);
                self.node_mut(look_ahead).b_a_eq_c = false;
                i3a = i;
                i3c = i;
                i3a = self.advance(i3a);
                i3c = self.advance(i3c);
                line_a = l + 1;
                line_c = l + 1;
            } else if line > line_b
                && line > line_c
                && la.is_valid_b()
                && la.is_equal_bc()
                && !la.is_equal_ac()
            {
                // Empty space for B and C. B matches C, but not A. Move B & C up.
                let i = if line_b > line_c { i3b } else { i3c };
                let l = line_b.max(line_c);

                self.node_mut(i).line_b = la.line_b;
                self.node_mut(i).line_c = la.line_c;
                self.node_mut(i).b_b_eq_c = true;

                if self.node(i).is_valid_a()
                    && equal(
                        data_a,
                        lines_a,
                        self.node(i).line_a,
                        data_b,
                        lines_b,
                        self.node(i).line_b,
                    )
                {
                    self.node_mut(i).b_a_eq_b = true;
                    self.node_mut(i).b_a_eq_c = true;
                }

                self.node_mut(look_ahead).invalidate_line(SRC_B);
                self.node_mut(look_ahead).invalidate_line(SRC_C);
                self.node_mut(look_ahead).b_b_eq_c = false;
                i3b = i;
                i3c = i;
                i3b = self.advance(i3b);
                i3c = self.advance(i3c);
                line_b = l + 1;
                line_c = l + 1;
            }

            let la = self.node(look_ahead).clone();
            if la.is_valid_a() {
                line_a = line + 1;
                i3a = self.next_of(look_ahead);
            }
            if la.is_valid_b() {
                line_b = line + 1;
                i3b = self.next_of(look_ahead);
            }
            if la.is_valid_c() {
                line_c = line + 1;
                i3c = self.next_of(look_ahead);
            }

            line += 1;
            look_ahead = self.advance(look_ahead);
        }

        let d3l_empty = Diff3Line::default();
        self.remove_matching(&d3l_empty);
    }

    /// Port of `calcWhiteDiff3Lines` (`bIgnoreComments` is false here).
    pub fn calc_white_diff3_lines(
        &mut self,
        _data_a: &[char],
        lines_a: &[LineData],
        _data_b: &[char],
        lines_b: &[LineData],
        _data_c: &[char],
        lines_c: &[LineData],
    ) {
        for index in self.iter_indices() {
            let (a, b, c) = {
                let node = self.node(index);
                (node.line_a, node.line_b, node.line_c)
            };
            let white_a = a < 0 || lines_a[a as usize].first_non_white == 0;
            let white_b = b < 0 || lines_b[b as usize].first_non_white == 0;
            let white_c = c < 0 || lines_c[c as usize].first_non_white == 0;
            let node = self.node_mut(index);
            node.b_white_line_a = white_a;
            node.b_white_line_b = white_b;
            node.b_white_line_c = white_c;
        }
    }

    /// Port of `Diff3LineList::fineDiff` for one selector. Returns whether
    /// the texts are totally equal (threaded through the per-line calls).
    pub fn fine_diff(
        &mut self,
        selector: SrcSelector,
        data1: &[char],
        lines1: &[LineData],
        data2: &[char],
        lines2: &[LineData],
    ) -> bool {
        // Finetuning: diff each line with deltas.
        let mut texts_total_equal = true;
        for index in self.iter_indices() {
            texts_total_equal = fine_diff_line(
                self.node_mut(index),
                texts_total_equal,
                selector,
                data1,
                lines1,
                data2,
                lines2,
            );
        }
        texts_total_equal
    }

    /// Port of `debugLineCheck`: every input line must appear exactly once.
    pub fn debug_line_check(&self, size: i64, src: SrcSelector) {
        let mut i: i64 = 0;
        for index in self.iter_indices() {
            let line = self.node(index).get_line(src);
            if line >= 0 {
                assert!(
                    line as i64 == i,
                    "Severe Internal Error: line != i for srcSelector={src}"
                );
                i += 1;
            }
        }
        assert!(size == i, "Severe Internal Error: {size} != {i}");
    }
}

/// Port of `Diff3Line::fineDiff` with `eIgnoreFlags = none`.
#[allow(clippy::too_many_arguments)]
fn fine_diff_line(
    d3l: &mut Diff3Line,
    in_texts_total_equal: bool,
    selector: SrcSelector,
    data1: &[char],
    lines1: &[LineData],
    data2: &[char],
    lines2: &[LineData],
) -> bool {
    let mut texts_total_equal = in_texts_total_equal;
    let max_search_length: i64 = 500;

    let (k1, k2) = match selector {
        SRC_A => (d3l.line_a, d3l.line_b),
        SRC_B => (d3l.line_b, d3l.line_c),
        SRC_C => (d3l.line_c, d3l.line_a),
        _ => (-1, -1),
    };

    if (k1 < 0 && k2 >= 0) || (k1 >= 0 && k2 < 0) {
        texts_total_equal = false;
    }
    if k1 >= 0 && k2 >= 0 {
        let line1 = line_chars(data1, &lines1[k1 as usize]);
        let line2 = line_chars(data2, &lines2[k2 as usize]);
        if line1.len() != line2.len() || line1 != line2 {
            texts_total_equal = false;
            let mut diff_list = calc_diff(line1, line2, max_search_length);
            optimize(&mut diff_list);
            match selector {
                SRC_A => d3l.fine.ab = true,
                SRC_B => d3l.fine.bc = true,
                SRC_C => d3l.fine.ca = true,
                _ => {}
            }
        }
        // The white-line/comment override requires ignore flags; none set.
    }

    texts_total_equal
}

impl Diff3LineList {
    /// Public access for the merge layer.
    pub fn node_at(&self, index: usize) -> &Diff3Line {
        &self.nodes[index].d3l
    }

    /// The successor node index, or [`END`].
    pub fn next_index(&self, index: i32) -> i32 {
        self.next_of(index)
    }
}
