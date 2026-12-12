//! Visual rows: how the lines of a buffer become the rows a code view draws,
//! once lines can be folded away and long lines can wrap (spec 006).
//!
//! Without folds or wrap, row `n` is line `n` and [`RowLayout`] costs
//! nothing: it holds no per-line state, and every query is the identity.
//! With either, it keeps one count per line (the rows the line draws as: `0`
//! when a fold hides it, its wrap segments otherwise) and a Fenwick tree over
//! them, so "which line is row `r`" and "which row is line `l`" are both
//! `O(log lines)`. A code view therefore keeps a fixed pitch per *visual*
//! row, and a logical line's height is its segment count times that pitch.
//!
//! An edit splices only the counts of the lines it touched (a wrapped line's
//! segments are measured from its text) and maps every fold through the
//! edit: a fold survives edits outside it and on its header line, and opens
//! when an edit reaches the lines it hides.

use std::ops::Range;

use super::buffer::TextBuffer;
use super::fenwick::Fenwick;
use super::motion::cells_to;
use super::transaction::EditRecord;

/// Soft wrap at a width in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wrap {
    /// The widest a visual row may be, in drawn cells (at least 1).
    pub cells: usize,
    /// Cells per tab stop.
    pub tab: usize,
}

/// One folded region: the header line stays, `header + 1 ..= last` hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fold {
    /// The line that stays visible and carries the "…" pill.
    pub header: usize,
    /// The last hidden line.
    pub last: usize,
}

impl Fold {
    /// The hidden lines.
    #[must_use]
    pub fn hidden(&self) -> Range<usize> {
        self.header + 1..self.last + 1
    }
}

/// Lines to visual rows. See the module docs.
#[derive(Clone, Debug, Default)]
pub struct RowLayout {
    /// Sorted by header, then by last line.
    folds: Vec<Fold>,
    /// The union of the folds' hidden lines: sorted, disjoint, never
    /// touching. Every "is this line hidden" question is a binary search
    /// here, so a file folded at every function stays cheap to draw.
    hidden: Vec<Range<usize>>,
    wrap: Option<Wrap>,
    /// Wrap segments per line (all `1` without wrap); empty when the layout
    /// is the identity.
    segments: Vec<u32>,
    /// Prefix sums over the visible counts (segments, or `0` when hidden).
    tree: Fenwick,
    /// Cells drawn inside lines that are not their text (a language
    /// server's inlay hints): the buffer byte each stands before, and its
    /// cells, sorted by byte. Wrap counts them, so a row that holds one is
    /// never wider than the wrap width.
    injected: Vec<(usize, usize)>,
}

impl RowLayout {
    /// Whether row `n` is line `n` for every `n`.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.folds.is_empty() && self.wrap.is_none()
    }

    /// The wrap in force.
    #[must_use]
    pub fn wrap(&self) -> Option<Wrap> {
        self.wrap
    }

    /// The folds, by header line.
    #[must_use]
    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    /// How many rows `buffer` draws as.
    #[must_use]
    pub fn total_rows(&self, buffer: &TextBuffer) -> usize {
        if self.is_identity() {
            buffer.len_lines()
        } else {
            self.tree.prefix(self.tree.len())
        }
    }

    /// The first row of `line`; a hidden line answers the row of the fold
    /// header that hides it.
    #[must_use]
    pub fn row_of_line(&self, line: usize) -> usize {
        if self.is_identity() {
            return line;
        }
        let line = self.visible_line(line);
        self.tree.prefix(line)
    }

    /// The row a byte offset draws on: its line's first row plus the wrap
    /// segment it falls in.
    #[must_use]
    pub fn row_of(&self, buffer: &TextBuffer, at: usize) -> usize {
        let line = buffer.line_of(at);
        let row = self.row_of_line(line);
        if self.wrap.is_none() || self.is_hidden(line) {
            return row;
        }
        let start = buffer.line_start(line);
        let starts = self.segment_starts(buffer, line);
        row + segment_index(&starts, at - start)
    }

    /// The line and wrap segment row `row` draws, clamped to the last row.
    #[must_use]
    pub fn locate(&self, buffer: &TextBuffer, row: usize) -> (usize, usize) {
        if self.is_identity() {
            return (row.min(buffer.len_lines() - 1), 0);
        }
        let total = self.total_rows(buffer);
        let row = row.min(total.saturating_sub(1));
        let line = self.tree.find(row).min(buffer.len_lines() - 1);
        (line, row - self.tree.prefix(line))
    }

    /// The byte starts of line `line`'s wrap segments, from its start
    /// (always begins with `0`). Injected cells on the line count.
    #[must_use]
    pub fn segment_starts(&self, buffer: &TextBuffer, line: usize) -> Vec<usize> {
        match self.wrap {
            Some(wrap) => {
                let text = buffer.line(line);
                let mut starts = vec![0];
                wrap_breaks(
                    &text,
                    wrap,
                    self.injected_on(buffer, line),
                    buffer.line_start(line),
                    |cut| starts.push(cut),
                );
                starts
            }
            None => vec![0],
        }
    }

    /// Set the cells drawn inside lines that are not their text: (buffer
    /// byte, cells) pairs. Wrapped lines are measured again. `true` when
    /// they changed.
    pub fn set_injected(&mut self, mut injected: Vec<(usize, usize)>, buffer: &TextBuffer) -> bool {
        injected.retain(|(_, cells)| *cells > 0);
        injected.sort_unstable();
        if injected == self.injected {
            return false;
        }
        self.injected = injected;
        if self.wrap.is_some() {
            self.rebuild(buffer);
        }
        true
    }

    /// The injected cells on `line`, its end included.
    fn injected_on(&self, buffer: &TextBuffer, line: usize) -> &[(usize, usize)] {
        if self.injected.is_empty() {
            return &[];
        }
        let range = buffer.line_range(line);
        let from = self.injected.partition_point(|(at, _)| *at < range.start);
        let to = self.injected.partition_point(|(at, _)| *at <= range.end);
        &self.injected[from..to]
    }

    /// The cells every row after the first of `text` is indented by
    /// ([`wrap_indent`]); `0` with wrap off.
    #[must_use]
    pub fn segment_indent(&self, text: &str) -> usize {
        self.wrap.map_or(0, |wrap| wrap_indent(text, wrap))
    }

    /// Whether a fold hides `line`.
    #[must_use]
    pub fn is_hidden(&self, line: usize) -> bool {
        self.hidden_range(line).is_some()
    }

    /// The merged hidden range holding `line`.
    fn hidden_range(&self, line: usize) -> Option<&Range<usize>> {
        let i = self.hidden.partition_point(|r| r.end <= line);
        self.hidden.get(i).filter(|r| r.start <= line)
    }

    /// The fold whose header is `line`, outermost first.
    #[must_use]
    pub fn fold_at(&self, line: usize) -> Option<Fold> {
        // Sorted by (header, last): the group for `line` ends just before
        // the first fold headed after it, and its last member is outermost.
        let end = self.folds.partition_point(|f| f.header <= line);
        end.checked_sub(1)
            .map(|i| self.folds[i])
            .filter(|f| f.header == line)
    }

    /// `line`, or the header of the outermost fold hiding it.
    fn visible_line(&self, line: usize) -> usize {
        // A merged range starts on the line after the outermost header that
        // hides it: nested and chained folds merge into their outer one.
        self.hidden_range(line).map_or(line, |r| r.start - 1)
    }

    /// Set or clear soft wrap, measuring every line once.
    pub fn set_wrap(&mut self, wrap: Option<Wrap>, buffer: &TextBuffer) {
        let wrap = wrap.map(|w| Wrap {
            cells: w.cells.max(1),
            tab: w.tab.max(1),
        });
        if self.wrap == wrap {
            return;
        }
        self.wrap = wrap;
        self.rebuild(buffer);
    }

    /// Fold `folds` (header and last hidden line each). One that hides
    /// nothing, or reaches past the text, is skipped. `true` when anything
    /// changed.
    pub fn fold(&mut self, folds: &[Fold], buffer: &TextBuffer) -> bool {
        let last_line = buffer.len_lines() - 1;
        let before = self.folds.len();
        self.folds.extend(
            folds
                .iter()
                .filter(|f| f.last > f.header && f.last <= last_line),
        );
        self.folds.sort_unstable();
        self.folds.dedup();
        let changed = self.folds.len() != before;
        if changed {
            self.rebuild(buffer);
        }
        changed
    }

    /// Open every fold headed at `line`. `true` when one opened.
    pub fn unfold_at(&mut self, line: usize, buffer: &TextBuffer) -> bool {
        self.unfold_where(buffer, |f| f.header == line)
    }

    /// Open every fold that hides `line`. `true` when one opened.
    pub fn reveal(&mut self, line: usize, buffer: &TextBuffer) -> bool {
        if !self.is_hidden(line) {
            return false;
        }
        self.unfold_where(buffer, |f| f.hidden().contains(&line))
    }

    /// Open every fold.
    pub fn unfold_all(&mut self, buffer: &TextBuffer) -> bool {
        self.unfold_where(buffer, |_| true)
    }

    fn unfold_where(&mut self, buffer: &TextBuffer, mut drop: impl FnMut(&Fold) -> bool) -> bool {
        let before = self.folds.len();
        self.folds.retain(|f| !drop(f));
        let changed = self.folds.len() != before;
        if changed {
            self.rebuild(buffer);
        }
        changed
    }

    /// Follow applied edits (`records`, in the order they applied) on the
    /// buffer as it now stands.
    pub fn edited(&mut self, records: &[EditRecord], buffer: &TextBuffer) {
        // Injected cells move with their text: one before an edit stays,
        // one after it moves by the edit's length, one the edit cut
        // through goes.
        for r in records {
            let delta = r.new_end_byte as isize - r.old_end_byte as isize;
            self.injected.retain_mut(|(at, _)| {
                if *at < r.start_byte {
                    true
                } else if *at >= r.old_end_byte {
                    *at = at.wrapping_add_signed(delta);
                    true
                } else {
                    false
                }
            });
        }
        if self.is_identity() || records.is_empty() {
            return;
        }
        for r in records {
            let (a, b, nb) = (r.start_point.0, r.old_end_point.0, r.new_end_point.0);
            let delta = nb as isize - b as isize;
            self.folds.retain_mut(|f| {
                if b < f.header {
                    f.header = f.header.wrapping_add_signed(delta);
                    f.last = f.last.wrapping_add_signed(delta);
                    true
                } else if a > f.last {
                    true
                } else {
                    // On the header line alone and no line added or removed:
                    // the fold keeps. Anything reaching the hidden lines
                    // opens it.
                    a == f.header && b == f.header && delta == 0
                }
            });
            if self.wrap.is_some() {
                // Splice the touched lines' segment counts.
                let old = a..(b + 1).min(self.segments.len());
                let fresh: Vec<u32> = (a..=nb.min(buffer.len_lines() - 1))
                    .map(|l| self.count(buffer, l))
                    .collect();
                if old.start <= self.segments.len() {
                    self.segments.splice(old, fresh);
                }
            }
        }
        let last = buffer.len_lines() - 1;
        self.folds.retain(|f| f.last <= last && f.last > f.header);
        if self.wrap.is_some() && self.segments.len() != buffer.len_lines() {
            // A record stream that does not add up (never expected): measure
            // again rather than draw rows from wrong counts.
            self.segments.clear();
        }
        self.rebuild_tree(buffer);
    }

    /// Segment count of line `line`.
    fn count(&self, buffer: &TextBuffer, line: usize) -> u32 {
        match self.wrap {
            Some(wrap) => {
                let mut rows = 1;
                wrap_breaks(
                    &buffer.line(line),
                    wrap,
                    self.injected_on(buffer, line),
                    buffer.line_start(line),
                    |_| rows += 1,
                );
                rows
            }
            None => 1,
        }
    }

    /// Measure every line and rebuild the tree.
    fn rebuild(&mut self, buffer: &TextBuffer) {
        self.segments.clear();
        self.rebuild_tree(buffer);
    }

    fn rebuild_tree(&mut self, buffer: &TextBuffer) {
        if self.is_identity() {
            self.segments = Vec::new();
            self.hidden = Vec::new();
            self.tree = Fenwick::default();
            return;
        }
        let lines = buffer.len_lines();
        if self.segments.len() != lines {
            self.segments = match self.wrap {
                Some(_) => (0..lines).map(|l| self.count(buffer, l)).collect(),
                None => vec![1; lines],
            };
        }
        // The union of the hidden ranges, walked once beside the lines.
        let mut hidden: Vec<Range<usize>> = self.folds.iter().map(Fold::hidden).collect();
        hidden.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(hidden.len());
        for r in hidden {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        let mut next = merged.iter().peekable();
        let segments = &self.segments;
        self.tree = Fenwick::build((0..lines).map(|l| {
            while next.peek().is_some_and(|r| r.end <= l) {
                next.next();
            }
            if next.peek().is_some_and(|r| r.contains(&l)) {
                0
            } else {
                segments[l] as usize
            }
        }));
        // Ranges that touch merged above (`start <= end`), so a chained
        // fold answers its outermost header.
        self.hidden = merged;
    }

    /// The caret `delta` visual rows up (`< 0`) or down from `head`, aiming
    /// at drawn column `goal` within its row (computed from `head` when
    /// `None`). Returns the new head and the goal to keep. Hidden lines are
    /// stepped over; a wrapped line is several rows.
    #[must_use]
    pub fn vertical(
        &self,
        buffer: &TextBuffer,
        head: usize,
        goal: Option<usize>,
        delta: isize,
        tab: usize,
    ) -> (usize, usize) {
        if self.is_identity() {
            return super::motion::vertical(buffer, head, goal, delta, tab);
        }
        let line = buffer.line_of(head);
        let start = buffer.line_start(line);
        let text = buffer.line(line);
        let starts = self.segment_starts(buffer, line);
        let seg = segment_index(&starts, head - start);
        // The goal is a drawn column on the row: a continuation row's
        // indent counts.
        let lead = |text: &str, seg: usize| {
            if seg > 0 {
                self.segment_indent(text)
            } else {
                0
            }
        };
        let goal = goal.unwrap_or_else(|| {
            cells_to(&text, head - start, tab) - cells_to(&text, starts[seg], tab)
                + lead(&text, seg)
        });
        let row = self.row_of_line(line) + if self.is_hidden(line) { 0 } else { seg };
        let target = row as isize + delta;
        if target < 0 {
            return (0, goal);
        }
        let total = self.total_rows(buffer);
        if target as usize >= total {
            return (buffer.len_bytes(), goal);
        }
        let (tline, tseg) = self.locate(buffer, target as usize);
        let tstart = buffer.line_start(tline);
        let ttext = buffer.line(tline);
        let tstarts = self.segment_starts(buffer, tline);
        let from = tstarts[tseg.min(tstarts.len() - 1)];
        let to = tstarts.get(tseg + 1).copied();
        let piece = &ttext[from..to.unwrap_or(ttext.len())];
        let base = cells_to(&ttext, from, tab);
        let in_row = goal.saturating_sub(lead(&ttext, tseg));
        let mut at = from + byte_at_cells_from(piece, in_row, base, tab);
        if let Some(to) = to
            && at >= to
        {
            // The end of a wrapped row is the next row's start; stay on
            // this row, before its last char.
            at = ttext[..to]
                .char_indices()
                .next_back()
                .map_or(from, |(i, _)| i.max(from));
        }
        (tstart + at, goal)
    }
}

/// The drawn width of `text`'s leading whitespace, or `None` for a blank
/// line.
fn indent_of(text: &str, tab: usize) -> Option<usize> {
    let body = text.trim_start_matches([' ', '\t']);
    if body.is_empty() {
        return None;
    }
    Some(cells_to(text, text.len() - body.len(), tab))
}

/// Whether `line` heads an indentation fold: the next non-blank line is
/// indented deeper. Cheap: it reads only up to that line.
#[must_use]
pub fn indent_foldable(buffer: &TextBuffer, line: usize, tab: usize) -> bool {
    let Some(own) = indent_of(&buffer.line(line), tab) else {
        return false;
    };
    (line + 1..buffer.len_lines())
        .find_map(|l| indent_of(&buffer.line(l), tab))
        .is_some_and(|next| next > own)
}

/// The indentation fold headed at `line`, for text with no syntax tree:
/// every following line indented deeper than it (blank lines inside
/// included, trailing blank lines left out).
#[must_use]
pub fn indent_fold(buffer: &TextBuffer, line: usize, tab: usize) -> Option<Fold> {
    let own = indent_of(&buffer.line(line), tab)?;
    let mut last = None;
    for l in line + 1..buffer.len_lines() {
        match indent_of(&buffer.line(l), tab) {
            None => {}
            Some(i) if i > own => last = Some(l),
            Some(_) => break,
        }
    }
    last.map(|last| Fold { header: line, last })
}

/// The index of the segment holding byte `at` of a line split at `starts`.
fn segment_index(starts: &[usize], at: usize) -> usize {
    starts.partition_point(|&s| s <= at).saturating_sub(1)
}

/// The byte in `piece` (which starts at drawn column `base` of its line)
/// of the last char edge at or before `cells` columns into the piece.
fn byte_at_cells_from(piece: &str, cells: usize, base: usize, tab: usize) -> usize {
    let tab = tab.max(1);
    let mut col = base;
    for (i, c) in piece.char_indices() {
        let next = if c == '\t' {
            (col / tab + 1) * tab
        } else {
            col + 1
        };
        if next - base > cells {
            return i;
        }
        col = next;
    }
    piece.len()
}

/// The cells a wrapped line's later rows are indented by: the line's own
/// indentation, as VS Code's default `wrappingIndent: same` draws it. `0`
/// when that would leave a row less than half the width.
#[must_use]
pub fn wrap_indent(text: &str, wrap: Wrap) -> usize {
    let tab = wrap.tab.max(1);
    let mut col = 0;
    for c in text.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col = (col / tab + 1) * tab,
            _ => break,
        }
    }
    if col * 2 > wrap.cells.max(1) { 0 } else { col }
}

/// Where `text` wraps at `wrap.cells`: the byte start of every visual row.
/// A row breaks after the last space that fits; a row with no space breaks
/// at the cell that does not fit. Rows after the first are
/// [`wrap_indent`] cells narrower. Always starts with `0`; a line that
/// fits is one row.
#[must_use]
pub fn wrap_starts(text: &str, wrap: Wrap) -> Vec<usize> {
    let mut starts = vec![0];
    wrap_breaks(text, wrap, &[], 0, |cut| starts.push(cut));
    starts
}

/// Call `on_break` with the byte start of every row after the first, in
/// order: [`wrap_starts`] without its `Vec`, so measuring a whole file for
/// wrap allocates nothing per line.
fn wrap_breaks(
    text: &str,
    wrap: Wrap,
    injected: &[(usize, usize)],
    base: usize,
    mut on_break: impl FnMut(usize),
) {
    let first_width = wrap.cells.max(1);
    let extra: usize = injected.iter().map(|(_, cells)| cells).sum();
    // Every char but a tab is one cell, so a line no longer in bytes than
    // the width, with no tab, is one row.
    if text.len() + extra <= first_width && !text.contains('\t') {
        return;
    }
    let indent = wrap_indent(text, wrap);
    let tab_w = wrap.tab.max(1);
    // The cells of the leading whitespace, whatever wrap_indent keeps.
    let indent_end = text
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .fold(0, |col, c| {
            if c == '\t' {
                (col / tab_w + 1) * tab_w
            } else {
                col + 1
            }
        });
    let mut width = first_width;
    let tab = wrap.tab.max(1);
    let mut last_start = 0usize;
    let mut row_start_col = 0usize;
    let mut col = 0usize;
    let mut last_space: Option<(usize, usize)> = None; // (byte after it, col after it)
    // The last char's start and the column before it: the cut that keeps a
    // trailing injection off a full row.
    let mut last_char: Option<(usize, usize)> = None;
    let mut pending = injected
        .iter()
        .map(|&(at, cells)| (at - base, cells))
        .peekable();
    for (i, c) in text.char_indices() {
        // Injected cells stand before the char at their byte; a row that
        // cannot hold them breaks before them.
        while let Some(&(at, cells)) = pending.peek() {
            if at > i {
                break;
            }
            pending.next();
            if col + cells - row_start_col > width && i > last_start {
                let (cut, cut_col) = match last_space {
                    Some((b, cc)) if b > last_start => (b, cc),
                    _ => (i, col),
                };
                on_break(cut);
                last_start = cut;
                row_start_col = cut_col;
                last_space = None;
                width = first_width - indent;
            }
            col += cells;
        }
        let next = if c == '\t' {
            (col / tab + 1) * tab
        } else {
            col + 1
        };
        if next - row_start_col > width && i > last_start {
            let (cut, cut_col) = match last_space {
                Some((b, cc)) if b > last_start => (b, cc),
                _ => (i, col),
            };
            on_break(cut);
            last_start = cut;
            row_start_col = cut_col;
            last_space = None;
            width = first_width - indent;
        }
        last_char = Some((i, col));
        col = next;
        // A break inside the leading indentation would leave a row of
        // blanks; the first break point is after the first word.
        if (c == ' ' || c == '\t') && col > indent_end {
            last_space = Some((i + c.len_utf8(), col));
        }
    }
    // Injected cells after the last char: a full row moves its last word,
    // or its last char, down with them.
    for (_, cells) in pending {
        if col + cells - row_start_col > width {
            let cut = match (last_space, last_char) {
                (Some((b, cc)), _) if b > last_start && b < text.len() => Some((b, cc)),
                (_, Some((i, cc))) if i > last_start => Some((i, cc)),
                _ => None,
            };
            if let Some((cut, cut_col)) = cut {
                on_break(cut);
                last_start = cut;
                row_start_col = cut_col;
                last_space = None;
                width = first_width - indent;
            }
        }
        col += cells;
    }
}

#[cfg(test)]
mod tests {
    use super::{Fold, RowLayout, Wrap, wrap_starts};
    use crate::edit::{EditCommand, EditorConfig, EditorState, TextBuffer};

    fn buffer(lines: usize) -> crate::edit::TextBuffer {
        let text: Vec<String> = (0..lines).map(|i| format!("line {i}")).collect();
        crate::edit::TextBuffer::from_str(&text.join("\n"))
    }

    #[test]
    fn many_folds_answer_by_binary_search_and_nest() {
        let b = buffer(100);
        let mut rows = RowLayout::default();
        // Siblings, a nested pair, and a fold headed on another's last
        // hidden line (a chain).
        let folds = [
            Fold {
                header: 10,
                last: 20,
            },
            Fold {
                header: 12,
                last: 15,
            },
            Fold {
                header: 30,
                last: 35,
            },
            Fold {
                header: 35,
                last: 40,
            },
            Fold {
                header: 50,
                last: 55,
            },
        ];
        assert!(rows.fold(&folds, &b));
        assert!(
            !rows.fold(&folds, &b),
            "folding the same regions again changes nothing"
        );
        assert_eq!(rows.folds().len(), 5);
        assert_eq!(
            rows.fold_at(10),
            Some(Fold {
                header: 10,
                last: 20
            })
        );
        assert_eq!(rows.fold_at(11), None);
        assert!(rows.is_hidden(13) && rows.is_hidden(20) && !rows.is_hidden(21));
        assert!(!rows.is_hidden(10) && !rows.is_hidden(50) && rows.is_hidden(51));
        // A hidden line answers its outermost header.
        assert_eq!(rows.row_of_line(14), rows.row_of_line(10));
        assert_eq!(rows.row_of_line(38), rows.row_of_line(30));
        // 10 + 5 + 10 hidden lines.
        assert_eq!(rows.total_rows(&b), 100 - 10 - 10 - 5);
        assert!(rows.reveal(38, &b));
        assert!(!rows.is_hidden(38));
        assert!(!rows.reveal(38, &b), "a shown line reveals nothing");
    }

    #[test]
    fn continuation_rows_take_the_line_indent() {
        let wrap = Wrap { cells: 20, tab: 4 };
        let text = "    aaaa bbbb cccc dddd eeee";
        assert_eq!(super::wrap_indent(text, wrap), 4);
        let starts = wrap_starts(text, wrap);
        // Row 1 holds 20 cells; later rows 16, after the 4-cell indent.
        assert_eq!(starts, vec![0, 19]);
        let solid = format!("    {}", "x".repeat(40));
        assert_eq!(wrap_starts(&solid, wrap), vec![0, 20, 36]);
        // An indent past half the width is dropped.
        assert_eq!(super::wrap_indent(&format!("{}x", " ".repeat(12)), wrap), 0);
    }

    #[test]
    fn indentation_folds_take_the_deeper_lines() {
        let b = crate::edit::TextBuffer::from_str("a:\n  b\n\n  c\nd\n  e");
        assert!(super::indent_foldable(&b, 0, 4));
        assert!(!super::indent_foldable(&b, 1, 4));
        assert_eq!(
            super::indent_fold(&b, 0, 4),
            Some(Fold { header: 0, last: 3 })
        );
        assert_eq!(
            super::indent_fold(&b, 4, 4),
            Some(Fold { header: 4, last: 5 })
        );
    }

    #[test]
    fn the_identity_costs_nothing_and_maps_one_to_one() {
        let b = buffer(10);
        let rows = RowLayout::default();
        assert!(rows.is_identity());
        assert_eq!(rows.total_rows(&b), 10);
        assert_eq!(rows.locate(&b, 4), (4, 0));
        assert_eq!(rows.row_of_line(7), 7);
    }

    #[test]
    fn a_fold_hides_its_body_and_rows_skip_it() {
        let b = buffer(10);
        let mut rows = RowLayout::default();
        assert!(rows.fold(&[Fold { header: 2, last: 5 }], &b));
        assert_eq!(rows.total_rows(&b), 7);
        assert_eq!(rows.locate(&b, 2), (2, 0));
        assert_eq!(rows.locate(&b, 3), (6, 0));
        assert_eq!(rows.row_of_line(4), 2, "a hidden line answers its header");
        assert_eq!(rows.row_of_line(6), 3);
        assert!(rows.is_hidden(5) && !rows.is_hidden(2) && !rows.is_hidden(6));
        assert!(rows.unfold_at(2, &b));
        assert!(rows.is_identity());
    }

    #[test]
    fn nested_folds_hide_the_union() {
        let b = buffer(12);
        let mut rows = RowLayout::default();
        rows.fold(
            &[Fold { header: 3, last: 4 }, Fold { header: 1, last: 8 }],
            &b,
        );
        assert_eq!(rows.total_rows(&b), 12 - 7);
        assert_eq!(rows.row_of_line(4), 1);
    }

    #[test]
    fn wrap_breaks_after_spaces_and_hard_breaks_long_words() {
        let w = Wrap { cells: 10, tab: 4 };
        assert_eq!(wrap_starts("short", w), vec![0]);
        assert_eq!(wrap_starts("aaaa bbbb cccc", w), vec![0, 10]);
        assert_eq!(wrap_starts("abcdefghijklmnopqrstu", w), vec![0, 10, 20]);
        assert_eq!(wrap_starts("", w), vec![0]);
    }

    #[test]
    fn a_wrapped_line_is_several_rows() {
        let b = crate::edit::TextBuffer::from_str("a\nabcdefghijklmnopqrstu\nb");
        let mut rows = RowLayout::default();
        rows.set_wrap(Some(Wrap { cells: 10, tab: 4 }), &b);
        assert_eq!(rows.total_rows(&b), 5);
        assert_eq!(rows.locate(&b, 3), (1, 2));
        assert_eq!(rows.row_of_line(2), 4);
        // Byte 2 + 15 is in the second segment of line 1.
        assert_eq!(rows.row_of(&b, 2 + 15), 2);
    }

    #[test]
    fn up_and_down_move_by_visual_row() {
        let mut s = EditorState::new("abcdefghijklmnopqrstu\nxy", EditorConfig::default());
        s.set_wrap(Some(10));
        s.apply(
            EditCommand::PlaceCaret {
                at: 3,
                extend: false,
            },
            0,
        );
        s.apply(
            EditCommand::Move {
                motion: crate::edit::Motion::Down,
                extend: false,
            },
            0,
        );
        assert_eq!(
            s.selections().primary().head,
            13,
            "the next segment, same column"
        );
        s.apply(
            EditCommand::Move {
                motion: crate::edit::Motion::Down,
                extend: false,
            },
            0,
        );
        assert_eq!(
            s.selections().primary().head,
            21,
            "the last segment is short"
        );
        s.apply(
            EditCommand::Move {
                motion: crate::edit::Motion::Down,
                extend: false,
            },
            0,
        );
        assert_eq!(s.selections().primary().head, 22 + 2, "then the next line");
    }

    #[test]
    fn a_fold_survives_edits_outside_it_and_opens_when_its_body_changes() {
        let text: Vec<String> = (0..10).map(|i| format!("line {i}")).collect();
        let mut s = EditorState::new(&text.join("\n"), EditorConfig::default());
        s.apply(
            EditCommand::Fold {
                folds: vec![Fold { header: 4, last: 6 }],
            },
            0,
        );
        // A line added above shifts the fold down.
        s.apply(
            EditCommand::PlaceCaret {
                at: 0,
                extend: false,
            },
            0,
        );
        s.apply(EditCommand::Newline, 0);
        assert_eq!(s.rows().folds(), &[Fold { header: 5, last: 7 }]);
        // Typing on the header line keeps it.
        let header = s.buffer().line_end(5);
        s.apply(
            EditCommand::PlaceCaret {
                at: header,
                extend: false,
            },
            0,
        );
        s.apply(EditCommand::Insert("x".into()), 0);
        assert_eq!(s.rows().folds().len(), 1);
        // An edit below keeps it too.
        let below = s.buffer().line_start(9);
        s.apply(
            EditCommand::PlaceCaret {
                at: below,
                extend: false,
            },
            0,
        );
        s.apply(EditCommand::Insert("y".into()), 0);
        assert_eq!(s.rows().folds().len(), 1);
        // A caret moved into the hidden lines opens it.
        let inside = s.buffer().line_start(6);
        s.apply(
            EditCommand::PlaceCaret {
                at: inside,
                extend: false,
            },
            0,
        );
        assert!(s.rows().folds().is_empty());
    }

    /// Injected cells count toward the wrap width: a row that holds them
    /// breaks earlier, one that would end on them moves its last word down
    /// with them, and they move with the edits around them.
    #[test]
    fn injected_cells_count_toward_the_wrap() {
        let wrap = Wrap { cells: 10, tab: 4 };
        let buffer = TextBuffer::from_str("aaaa bbbb\ncc dd ee\n");
        let mut rows = RowLayout::default();
        rows.set_wrap(Some(wrap), &buffer);
        assert_eq!(
            rows.segment_starts(&buffer, 0),
            vec![0],
            "9 cells fit in 10"
        );
        assert!(rows.set_injected(vec![(4, 3)], &buffer));
        assert_eq!(
            rows.segment_starts(&buffer, 0),
            vec![0, 5],
            "the hint after `aaaa` pushes `bbbb` down"
        );
        assert_eq!(
            rows.total_rows(&buffer),
            4,
            "two rows, one, and the empty last line"
        );
        // A hint at the very end of a full line takes its last word down.
        rows.set_injected(vec![(18, 4)], &buffer);
        assert_eq!(rows.segment_starts(&buffer, 0), vec![0]);
        assert_eq!(rows.segment_starts(&buffer, 1), vec![0, 6]);
        assert!(!rows.set_injected(vec![(18, 4)], &buffer));
    }
}
