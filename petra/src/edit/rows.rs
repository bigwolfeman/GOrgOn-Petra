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
    folds: Vec<Fold>,
    wrap: Option<Wrap>,
    /// Wrap segments per line (all `1` without wrap); empty when the layout
    /// is the identity.
    segments: Vec<u32>,
    /// Prefix sums over the visible counts (segments, or `0` when hidden).
    tree: Fenwick,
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
        let starts = self.segment_starts(&buffer.line(line));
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

    /// The byte starts of `text`'s wrap segments (always begins with `0`).
    #[must_use]
    pub fn segment_starts(&self, text: &str) -> Vec<usize> {
        match self.wrap {
            Some(wrap) => wrap_starts(text, wrap),
            None => vec![0],
        }
    }

    /// Whether a fold hides `line`.
    #[must_use]
    pub fn is_hidden(&self, line: usize) -> bool {
        self.folds.iter().any(|f| f.hidden().contains(&line))
    }

    /// The fold whose header is `line`, outermost first.
    #[must_use]
    pub fn fold_at(&self, line: usize) -> Option<Fold> {
        self.folds
            .iter()
            .filter(|f| f.header == line)
            .max_by_key(|f| f.last)
            .copied()
    }

    /// `line`, or the header of the outermost fold hiding it.
    fn visible_line(&self, line: usize) -> usize {
        let mut line = line;
        // Nested folds: climb to the outermost hidden-line header.
        loop {
            match self
                .folds
                .iter()
                .filter(|f| f.hidden().contains(&line))
                .min_by_key(|f| f.header)
            {
                Some(f) => line = f.header,
                None => return line,
            }
        }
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
        let mut changed = false;
        for f in folds {
            if f.last <= f.header || f.last > last_line || self.folds.contains(f) {
                continue;
            }
            self.folds.push(*f);
            changed = true;
        }
        if changed {
            self.folds.sort();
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
                    .map(|l| self.count(&buffer.line(l)))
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

    /// Segment count of one line.
    fn count(&self, text: &str) -> u32 {
        match self.wrap {
            Some(wrap) => wrap_starts(text, wrap).len() as u32,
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
            self.tree = Fenwick::default();
            return;
        }
        let lines = buffer.len_lines();
        if self.segments.len() != lines {
            self.segments = match self.wrap {
                Some(_) => (0..lines).map(|l| self.count(&buffer.line(l))).collect(),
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
        let starts = self.segment_starts(&text);
        let seg = segment_index(&starts, head - start);
        let goal = goal.unwrap_or_else(|| {
            cells_to(&text, head - start, tab) - cells_to(&text, starts[seg], tab)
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
        let tstarts = self.segment_starts(&ttext);
        let from = tstarts[tseg.min(tstarts.len() - 1)];
        let to = tstarts.get(tseg + 1).copied();
        let piece = &ttext[from..to.unwrap_or(ttext.len())];
        let base = cells_to(&ttext, from, tab);
        let mut at = from + byte_at_cells_from(piece, goal, base, tab);
        if let Some(to) = to
            && at >= to
        {
            // The end of a wrapped row is the next row's start; stay on
            // this row, before its last char.
            at = ttext[..to].char_indices().next_back().map_or(from, |(i, _)| i.max(from));
        }
        (tstart + at, goal)
    }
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

/// Where `text` wraps at `wrap.cells`: the byte start of every visual row.
/// A row breaks after the last space that fits; a row with no space breaks
/// at the cell that does not fit. Always starts with `0`; a line that fits
/// is one row.
#[must_use]
pub fn wrap_starts(text: &str, wrap: Wrap) -> Vec<usize> {
    let width = wrap.cells.max(1);
    let tab = wrap.tab.max(1);
    let mut starts = vec![0];
    let mut row_start_col = 0usize;
    let mut col = 0usize;
    let mut last_space: Option<(usize, usize)> = None; // (byte after it, col after it)
    for (i, c) in text.char_indices() {
        let next = if c == '\t' {
            (col / tab + 1) * tab
        } else {
            col + 1
        };
        if next - row_start_col > width && i > *starts.last().unwrap_or(&0) {
            let (cut, cut_col) = match last_space {
                Some((b, cc)) if b > *starts.last().unwrap_or(&0) => (b, cc),
                _ => (i, col),
            };
            starts.push(cut);
            row_start_col = cut_col;
            last_space = None;
        }
        col = next;
        if c == ' ' || c == '\t' {
            last_space = Some((i + c.len_utf8(), col));
        }
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::{Fold, RowLayout, Wrap, wrap_starts};
    use crate::edit::{EditCommand, EditorConfig, EditorState};

    fn buffer(lines: usize) -> crate::edit::TextBuffer {
        let text: Vec<String> = (0..lines).map(|i| format!("line {i}")).collect();
        crate::edit::TextBuffer::from_str(&text.join("\n"))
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
        rows.fold(&[Fold { header: 3, last: 4 }, Fold { header: 1, last: 8 }], &b);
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
        s.apply(EditCommand::PlaceCaret { at: 3, extend: false }, 0);
        s.apply(
            EditCommand::Move {
                motion: crate::edit::Motion::Down,
                extend: false,
            },
            0,
        );
        assert_eq!(s.selections().primary().head, 13, "the next segment, same column");
        s.apply(
            EditCommand::Move {
                motion: crate::edit::Motion::Down,
                extend: false,
            },
            0,
        );
        assert_eq!(s.selections().primary().head, 21, "the last segment is short");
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
        s.apply(EditCommand::PlaceCaret { at: 0, extend: false }, 0);
        s.apply(EditCommand::Newline, 0);
        assert_eq!(s.rows().folds(), &[Fold { header: 5, last: 7 }]);
        // Typing on the header line keeps it.
        let header = s.buffer().line_end(5);
        s.apply(EditCommand::PlaceCaret { at: header, extend: false }, 0);
        s.apply(EditCommand::Insert("x".into()), 0);
        assert_eq!(s.rows().folds().len(), 1);
        // An edit below keeps it too.
        let below = s.buffer().line_start(9);
        s.apply(EditCommand::PlaceCaret { at: below, extend: false }, 0);
        s.apply(EditCommand::Insert("y".into()), 0);
        assert_eq!(s.rows().folds().len(), 1);
        // A caret moved into the hidden lines opens it.
        let inside = s.buffer().line_start(6);
        s.apply(EditCommand::PlaceCaret { at: inside, extend: false }, 0);
        assert!(s.rows().folds().is_empty());
    }
}
