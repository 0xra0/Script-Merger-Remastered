//! Port of KDiff3's GNU diff core (`gnudiff_analyze.cpp` + `gnudiff_io.cpp`).
//!
//! KDiff3 runs this with `minimal = true` (`m_bTryHard` defaults to true and
//! the application never overrides it), `ignore_white_space = IGNORE_ALL_SPACE`,
//! `bIgnoreNumbers = false`, `ignore_case = false`, `context = 0` and
//! `no_diff_means_no_output = false`. With `minimal = true` the `too_expensive`
//! and `speed_large_files` heuristics in `diag` are unreachable and
//! `discard_confusing_lines` keeps every line (so `realindexes` is the
//! identity), hence those dead paths are omitted. Everything reachable is
//! ported statement for statement.
//!
//! Lines are compared with all white space ignored, exactly like
//! `GnuDiff::lines_differ` with `bIgnoreWhiteSpace`: two lines are equivalent
//! when their whitespace-stripped character sequences are equal.

/// One change hunk: `deleted` lines removed from file 0 at `line0`,
/// `inserted` lines inserted into file 1 at `line1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub line0: i64,
    pub line1: i64,
    pub deleted: i64,
    pub inserted: i64,
}

/// C `isspace` over Latin-1, like `isspace((unsigned char)QChar::toLatin1())`.
/// Non-Latin-1 characters map to 0 and are never space.
fn is_space(c: char) -> bool {
    let code = if (c as u32) <= 0xFF { c as u32 } else { 0 };
    matches!(code, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

fn is_end_of_line(c: char) -> bool {
    c == '\n' // internally all line endings are converted to '\n'
}

struct Partition {
    xmid: i64,
    ymid: i64,
    lo_minimal: bool,
    hi_minimal: bool,
}

/// The per-file state GNU diff keeps in `file_data`.
pub struct FileData<'a> {
    pub buffer: &'a [char],
    /// Character offset where the identical prefix ends (line boundary).
    pub prefix_end: usize,
    /// Character offset where the identical suffix begins (line boundary).
    pub suffix_begin: usize,
    /// Number of whole lines in the identical prefix.
    pub prefix_lines: usize,
    /// Lines between the prefix end and the buffer end (middle + suffix).
    pub buffered_lines: usize,
    /// Equivalence class per line.
    pub equivs: Vec<u32>,
    /// Changed flag per line.
    pub changed: Vec<bool>,
    /// Undiscarded lines (identity: nothing is discarded when minimal).
    pub undiscarded: Vec<u32>,
    pub nondiscarded_lines: usize,
}

impl<'a> FileData<'a> {
    /// The lines between the identical prefix end and the suffix beginning,
    /// each as a char slice excluding the line terminator.
    pub fn middle_lines(&self) -> Vec<&'a [char]> {
        let mut lines = Vec::new();
        let mut start = self.prefix_end;
        let end = self.suffix_begin;
        while start < end {
            let mut p = start;
            while p < end && !is_end_of_line(self.buffer[p]) {
                p += 1;
            }
            lines.push(&self.buffer[start..p]);
            start = if p < end { p + 1 } else { p };
        }
        lines
    }
}

/// Port of `find_identical_ends` followed by `find_and_hash_each_line` for
/// both files (`context = 0`, `no_diff_means_no_output = false`).
fn analyze_files<'a>(buffer0: &'a [char], buffer1: &'a [char]) -> (FileData<'a>, FileData<'a>) {
    let n0 = buffer0.len();
    let n1 = buffer1.len();

    // Find identical prefix: loop until the first mismatch, or the end.
    let mut p0 = 0usize;
    let mut p1 = 0usize;
    while p0 < n0 && p1 < n1 && buffer0[p0] == buffer1[p1] {
        p0 += 1;
        p1 += 1;
    }

    // Skip back to the last line beginning in the prefix.
    while p0 != 0 && !is_end_of_line(buffer0[p0 - 1]) {
        p0 -= 1;
        p1 -= 1;
    }

    // Find identical suffix. b0/b1 point beyond the last chars not yet
    // compared; scan backwards from the file ends.
    let mut b0 = n0 as i64;
    let mut b1 = n1 as i64;
    let beg0_limit: i64 = if n0 < n1 {
        p0 as i64
    } else {
        p0 as i64 + (n0 - n1) as i64
    };
    let mut beg0 = beg0_limit;
    while b0 != beg0_limit {
        if b0 != n0 as i64 && buffer0[b0 as usize] != buffer1[b1 as usize] {
            // Point at the first char of the matching suffix.
            beg0 = b0;
            break;
        }
        b0 -= 1;
        b1 -= 1;
    }

    // Go to the next line (skip the last line with a difference).
    if b0 != n0 as i64 {
        if buffer0[b0 as usize] != buffer1[b1 as usize] {
            b0 += 1;
        }
        while b0 < n0 as i64 && !is_end_of_line(buffer0[b0 as usize]) {
            b0 += 1;
        }
        if b0 < n0 as i64 {
            b0 += 1;
        }
    }
    b1 += b0 - beg0;

    let suffix0 = b0 as usize;
    let suffix1 = b1 as usize;

    // Count the whole lines in the prefix.
    let mut lines = 0usize;
    {
        let mut q = 0usize;
        while q != p0 {
            while q < n0 && !is_end_of_line(buffer0[q]) {
                q += 1;
            }
            if q < n0 {
                q += 1;
            }
            lines += 1;
        }
    }

    let mut files = Vec::new();
    for (buffer, prefix_end, suffix_begin) in [(buffer0, p0, suffix0), (buffer1, p1, suffix1)] {
        files.push(FileData {
            buffer,
            prefix_end,
            suffix_begin,
            prefix_lines: lines,
            buffered_lines: 0,
            equivs: Vec::new(),
            changed: Vec::new(),
            undiscarded: Vec::new(),
            nondiscarded_lines: 0,
        });
    }

    // find_and_hash_each_line: the equivalence-class counter is shared across
    // both files, like `equivs_index` in the original.
    let mut classes: std::collections::HashMap<Vec<char>, u32> = std::collections::HashMap::new();
    for file in &mut files {
        let mut equivs = Vec::new();
        for line in file.middle_lines() {
            let normalized: Vec<char> = line.iter().copied().filter(|c| !is_space(*c)).collect();
            let len = classes.len() as u32;
            let class = *classes.entry(normalized).or_insert(len);
            equivs.push(class);
        }
        file.equivs = equivs;
        file.buffered_lines = file.equivs.len();
        // minimal == true: nothing is discarded, realindexes is the identity.
        file.undiscarded = file.equivs.clone();
        file.nondiscarded_lines = file.buffered_lines;
    }

    let file0 = files.remove(0);
    let file1 = files.remove(0);
    (file0, file1)
}

struct DiagVectors {
    fd: Vec<i64>,
    bd: Vec<i64>,
    base: i64,
}

impl DiagVectors {
    fn new(nondisc0: usize, nondisc1: usize) -> Self {
        let diags = (nondisc0 + nondisc1 + 3) as i64;
        // The original lays fdiag and bdiag into one block, each offset by
        // nondisc1 + 1, so that index d is valid for d in
        // [-(nondisc1 + 1), nondisc0 + 1] on both.
        let len = (diags + (nondisc1 as i64) + 3) as usize;
        DiagVectors {
            fd: vec![0i64; len],
            bd: vec![0i64; len],
            base: nondisc1 as i64 + 1,
        }
    }

    #[inline]
    fn fd_get(&self, d: i64) -> i64 {
        self.fd[(self.base + d) as usize]
    }
    #[inline]
    fn fd_set(&mut self, d: i64, value: i64) {
        self.fd[(self.base + d) as usize] = value;
    }
    #[inline]
    fn bd_get(&self, d: i64) -> i64 {
        self.bd[(self.base + d) as usize]
    }
    #[inline]
    fn bd_set(&mut self, d: i64, value: i64) {
        self.bd[(self.base + d) as usize] = value;
    }
}

/// Port of `GnuDiff::diag`: midpoint of the shortest edit script between the
/// given portions. `find_minimal` is always true here, so the heuristics are
/// unreachable and omitted.
fn diag(
    xv: &[u32],
    yv: &[u32],
    xoff: i64,
    xlim: i64,
    yoff: i64,
    ylim: i64,
    vectors: &mut DiagVectors,
    part: &mut Partition,
) -> i64 {
    let dmin = xoff - ylim;
    let dmax = xlim - yoff;
    let fmid = xoff - yoff;
    let bmid = xlim - ylim;
    let mut fmin = fmid;
    let mut fmax = fmid;
    let mut bmin = bmid;
    let mut bmax = bmid;
    let odd = (fmid - bmid) & 1 != 0;

    vectors.fd_set(fmid, xoff);
    vectors.bd_set(bmid, xlim);

    let mut c: i64 = 1;
    loop {
        // Extend the top-down search by an edit step in each diagonal.
        if fmin > dmin {
            fmin -= 1;
            vectors.fd_set(fmin - 1, -1);
        } else {
            fmin += 1;
        }
        if fmax < dmax {
            fmax += 1;
            vectors.fd_set(fmax + 1, -1);
        } else {
            fmax -= 1;
        }
        let mut d = fmax;
        while d >= fmin {
            let tlo = vectors.fd_get(d - 1);
            let thi = vectors.fd_get(d + 1);
            let x = if tlo >= thi { tlo + 1 } else { thi };
            let mut y = x - d;
            let mut xx = x;
            while xx < xlim && y < ylim && xv[xx as usize] == yv[y as usize] {
                xx += 1;
                y += 1;
            }
            vectors.fd_set(d, xx);
            if odd && bmin <= d && d <= bmax && vectors.bd_get(d) <= xx {
                part.xmid = xx;
                part.ymid = y;
                part.lo_minimal = true;
                part.hi_minimal = true;
                return 2 * c - 1;
            }
            d -= 2;
        }

        // Similarly extend the bottom-up search.
        if bmin > dmin {
            bmin -= 1;
            vectors.bd_set(bmin - 1, i64::MAX);
        } else {
            bmin += 1;
        }
        if bmax < dmax {
            bmax += 1;
            vectors.bd_set(bmax + 1, i64::MAX);
        } else {
            bmax -= 1;
        }
        let mut d = bmax;
        while d >= bmin {
            let tlo = vectors.bd_get(d - 1);
            let thi = vectors.bd_get(d + 1);
            let x = if tlo < thi { tlo } else { thi - 1 };
            let mut y = x - d;
            let mut xx = x;
            while xx > xoff && y > yoff && xv[(xx - 1) as usize] == yv[(y - 1) as usize] {
                xx -= 1;
                y -= 1;
            }
            vectors.bd_set(d, xx);
            if !odd && fmin <= d && d <= fmax && xx <= vectors.fd_get(d) {
                part.xmid = xx;
                part.ymid = y;
                part.lo_minimal = true;
                part.hi_minimal = true;
                return 2 * c;
            }
            d -= 2;
        }

        c += 1;
    }
}

/// Port of `GnuDiff::compareseq` (`find_minimal = true`, nothing discarded so
/// the changed flags are indexed directly).
fn compareseq(
    xv: &[u32],
    yv: &[u32],
    changed0: &mut [bool],
    changed1: &mut [bool],
    xoff: i64,
    xlim: i64,
    yoff: i64,
    ylim: i64,
    vectors: &mut DiagVectors,
) {
    let mut xoff = xoff;
    let mut xlim = xlim;
    let mut yoff = yoff;
    let mut ylim = ylim;

    // Slide down the bottom initial diagonal.
    while xoff < xlim && yoff < ylim && xv[xoff as usize] == yv[yoff as usize] {
        xoff += 1;
        yoff += 1;
    }
    // Slide up the top initial diagonal.
    while xlim > xoff && ylim > yoff && xv[(xlim - 1) as usize] == yv[(ylim - 1) as usize] {
        xlim -= 1;
        ylim -= 1;
    }

    if xoff == xlim {
        while yoff < ylim {
            changed1[yoff as usize] = true;
            yoff += 1;
        }
    } else if yoff == ylim {
        while xoff < xlim {
            changed0[xoff as usize] = true;
            xoff += 1;
        }
    } else {
        let mut part = Partition {
            xmid: 0,
            ymid: 0,
            lo_minimal: false,
            hi_minimal: false,
        };
        let _cost = diag(xv, yv, xoff, xlim, yoff, ylim, vectors, &mut part);
        compareseq(
            xv, yv, changed0, changed1, xoff, part.xmid, yoff, part.ymid, vectors,
        );
        compareseq(
            xv, yv, changed0, changed1, part.xmid, xlim, part.ymid, ylim, vectors,
        );
    }
}

/// Port of `GnuDiff::shift_boundaries`.
fn shift_boundaries(equivs: &mut [Vec<u32>; 2], changed: &mut [Vec<bool>; 2]) {
    for f in 0..2 {
        // Take ownership to satisfy the borrow checker, like the two
        // `file_data` structs sharing nothing.
        let equivs_f = std::mem::take(&mut equivs[f]);
        let changed_f = std::mem::take(&mut changed[f]);
        let other_changed = changed[1 - f].clone();

        // Working copies with sentinels at -1 and len, like the originals.
        let len = equivs_f.len() as i64;
        let mut ch = vec![false; (len + 3) as usize]; // index i -> slot i + 1
        ch[1..=len as usize].copy_from_slice(&changed_f);
        let olen = other_changed.len() as i64;
        let mut och = vec![false; (olen + 3) as usize];
        och[1..=olen as usize].copy_from_slice(&other_changed);

        let get = |v: &Vec<bool>, i: i64| v[(i + 1) as usize];
        let set = |v: &mut Vec<bool>, i: i64, val: bool| v[(i + 1) as usize] = val;

        let mut i: i64 = 0;
        let mut j: i64 = 0;
        let i_end = len;

        loop {
            // Scan forwards to find the beginning of another run of changes.
            // `while(other_changed[j++]) continue;` consumes one slot per pass.
            while i < i_end && !get(&ch, i) {
                loop {
                    let v = get(&och, j);
                    j += 1;
                    if !v {
                        break;
                    }
                }
                i += 1;
            }

            if i == i_end {
                break;
            }

            let mut start = i;

            // Find the end of this run of changes.
            loop {
                i += 1;
                if !get(&ch, i) {
                    break;
                }
            }
            while get(&och, j) {
                j += 1;
            }

            let mut corresponding;
            loop {
                // Record the length of this run of changes.
                let runlength = i - start;

                // Move the changed region back, so long as the previous
                // unchanged line matches the last changed one.
                while start != 0 && equivs_f[(start - 1) as usize] == equivs_f[(i - 1) as usize] {
                    start -= 1;
                    set(&mut ch, start, true);
                    i -= 1;
                    set(&mut ch, i, false);
                    while get(&ch, start - 1) {
                        start -= 1;
                    }
                    loop {
                        j -= 1;
                        if !get(&och, j) {
                            break;
                        }
                    }
                }

                // CORRESPONDING = end of the changed run at the last point
                // where it corresponds to a changed run in the other file.
                corresponding = if get(&och, j - 1) { i } else { i_end };

                // Move the changed region forward, so long as the first
                // changed line matches the following unchanged one.
                while i != i_end && equivs_f[start as usize] == equivs_f[i as usize] {
                    set(&mut ch, start, false);
                    start += 1;
                    set(&mut ch, i, true);
                    i += 1;
                    while get(&ch, i) {
                        i += 1;
                    }
                    loop {
                        j += 1;
                        if !get(&och, j) {
                            break;
                        }
                        corresponding = i;
                    }
                }

                if runlength == i - start {
                    break;
                }
            }

            // Move the fully-merged run of changes back to a corresponding
            // run in the other file.
            while corresponding < i {
                start -= 1;
                set(&mut ch, start, true);
                i -= 1;
                set(&mut ch, i, false);
                loop {
                    j -= 1;
                    if !get(&och, j) {
                        break;
                    }
                }
            }
        }

        changed[f] = ch[1..=(len as usize)].to_vec();
        equivs[f] = equivs_f;
    }
}

/// Port of `GnuDiff::build_script`: scan the changed tables producing an edit
/// script in forward order.
fn build_script(changed0: &[bool], len0: usize, changed1: &[bool], len1: usize) -> Vec<Change> {
    let mut script: Vec<Change> = Vec::new();
    // Pad with sentinels at -1 and len, like the original allocation.
    let mut padded0 = vec![false; len0 + 2];
    padded0[1..=len0].copy_from_slice(changed0);
    let mut padded1 = vec![false; len1 + 2];
    padded1[1..=len1].copy_from_slice(changed1);
    let changed0: &[bool] = &padded0;
    let changed1: &[bool] = &padded1;
    let get = |v: &[bool], i: i64| v[(i + 1) as usize];
    let mut i0 = len0 as i64;
    let mut i1 = len1 as i64;
    // `changed0[i0 - 1]` for i0 = 0 reads the -1 sentinel (false); i64 guards.
    while i0 >= 0 || i1 >= 0 {
        let c0 = i0 > 0 && get(changed0, i0 - 1);
        let c1 = i1 > 0 && get(changed1, i1 - 1);
        if c0 || c1 {
            let line0 = i0;
            let line1 = i1;
            while i0 > 0 && get(changed0, i0 - 1) {
                i0 -= 1;
            }
            while i1 > 0 && get(changed1, i1 - 1) {
                i1 -= 1;
            }
            script.push(Change {
                line0: i0,
                line1: i1,
                deleted: line0 - i0,
                inserted: line1 - i1,
            });
        }
        i0 -= 1;
        i1 -= 1;
    }
    // The C++ prepends each found change to the linked list, which yields
    // forward order; the Vec collects them in discovery (reverse) order.
    script.reverse();
    script
}

/// Port of `GnuDiff::diff_2_files` for kdiff3's configuration: returns the
/// edit script plus the file analyses kdiff3's `runDiff` needs.
pub fn diff_2_files<'a>(
    buffer0: &'a [char],
    buffer1: &'a [char],
) -> (Vec<Change>, FileData<'a>, FileData<'a>) {
    let mut file0;
    let mut file1;
    {
        let (f0, f1) = analyze_files(buffer0, buffer1);
        file0 = f0;
        file1 = f1;
    }

    let nondisc0 = file0.nondiscarded_lines;
    let nondisc1 = file1.nondiscarded_lines;

    let mut vectors = DiagVectors::new(nondisc0, nondisc1);
    let xv = file0.undiscarded.clone();
    let yv = file1.undiscarded.clone();
    {
        let mut changed0 = std::mem::take(&mut file0.changed);
        let mut changed1 = std::mem::take(&mut file1.changed);
        changed0.resize(file0.buffered_lines, false);
        changed1.resize(file1.buffered_lines, false);
        compareseq(
            &xv,
            &yv,
            &mut changed0,
            &mut changed1,
            0,
            nondisc0 as i64,
            0,
            nondisc1 as i64,
            &mut vectors,
        );
        file0.changed = changed0;
        file1.changed = changed1;
    }

    // shift_boundaries reads the other file's already-shifted flags, so it
    // runs file 0 first, then file 1, on live arrays.
    {
        let mut equivs = [
            std::mem::take(&mut file0.equivs),
            std::mem::take(&mut file1.equivs),
        ];
        let mut changed = [
            std::mem::take(&mut file0.changed),
            std::mem::take(&mut file1.changed),
        ];
        shift_boundaries(&mut equivs, &mut changed);
        file0.equivs = equivs[0].clone();
        file1.equivs = equivs[1].clone();
        file0.changed = changed[0].clone();
        file1.changed = changed[1].clone();
    }

    let script = build_script(
        &file0.changed,
        file0.buffered_lines,
        &file1.changed,
        file1.buffered_lines,
    );

    (script, file0, file1)
}
