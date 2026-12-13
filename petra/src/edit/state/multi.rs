//! Multiple cursors, column selection, bracket jumps and folds (spec 006
//! US7, and the decoration wave on top of it).
//!
//! Every command here only moves selections or folds; the edits that follow
//! already apply at every selection as one transaction ([`super`]).

use std::ops::Range;

use super::{EditorState, Outcome};
use crate::edit::brackets;
use crate::edit::find::{FindOptions, Finder};
use crate::edit::motion::{self, cells_to};
use crate::edit::rows::Fold;
use crate::edit::selection::{Selection, Selections};

impl EditorState {
    /// The text Ctrl+D looks for, and whether it matches whole words only:
    /// the primary's selected text, or the word at a lone caret.
    fn match_query(&self) -> Option<(String, bool)> {
        let p = self.selections.primary();
        if p.is_empty() {
            let word = motion::word_at(&self.buffer, p.head);
            (!word.is_empty()).then(|| (self.buffer.slice(word).into_owned(), true))
        } else {
            Some((
                self.buffer.slice(p.range()).into_owned(),
                self.match_whole_word,
            ))
        }
    }

    /// Every occurrence of `query`, sorted, case-sensitive.
    fn occurrences(&self, query: &str, whole_word: bool) -> Vec<Range<usize>> {
        if query.is_empty() {
            return Vec::new();
        }
        if !query.contains('\n') {
            let options = FindOptions {
                match_case: true,
                whole_word,
                regex: false,
            };
            return Finder::new(query, options, &self.buffer).matches().to_vec();
        }
        // A query across lines: a plain scan of the whole text.
        let text = self.buffer.to_string();
        text.match_indices(query)
            .map(|(at, m)| at..at + m.len())
            .collect()
    }

    /// The first occurrence starting at or after `from`, wrapping, that no
    /// selection already covers.
    fn next_free(&self, found: &[Range<usize>], from: usize) -> Option<Range<usize>> {
        let taken = |r: &Range<usize>| self.selections.iter().any(|s| s.range() == *r);
        let at = found.partition_point(|r| r.start < from);
        found[at..]
            .iter()
            .chain(found[..at].iter())
            .find(|r| !taken(r))
            .cloned()
    }

    /// Ctrl+D: select the word at a lone caret, else add the next
    /// occurrence of the primary's text as the new primary.
    pub(super) fn add_next_match(&mut self) -> Outcome {
        let p = self.selections.primary();
        if p.is_empty() && self.selections.len() == 1 {
            let word = motion::word_at(&self.buffer, p.head);
            if word.is_empty() {
                return Outcome::default();
            }
            self.selections = Selections::single(Selection::new(word.start, word.end));
            self.match_whole_word = true;
            return self.moved();
        }
        let Some((query, whole)) = self.match_query() else {
            return Outcome::default();
        };
        let found = self.occurrences(&query, whole);
        let Some(next) = self.next_free(&found, p.range().end) else {
            return Outcome::default();
        };
        self.selections.push(Selection::new(next.start, next.end));
        self.match_whole_word = whole;
        self.moved()
    }

    /// Ctrl+K Ctrl+D: move the primary to the next occurrence instead of
    /// adding one.
    pub(super) fn skip_to_next_match(&mut self) -> Outcome {
        let p = self.selections.primary();
        let Some((query, whole)) = self.match_query() else {
            return Outcome::default();
        };
        let found = self.occurrences(&query, whole);
        let Some(next) = self.next_free(&found, p.range().end) else {
            return Outcome::default();
        };
        let mut items: Vec<Selection> = self
            .selections
            .iter()
            .copied()
            .filter(|s| *s != p)
            .collect();
        items.push(Selection::new(next.start, next.end));
        let primary = items.len() - 1;
        self.selections = Selections::from_vec(items, primary);
        self.match_whole_word = whole;
        self.moved()
    }

    /// Ctrl+Shift+L: select every occurrence; the one at the primary stays
    /// primary.
    pub(super) fn select_all_matches(&mut self) -> Outcome {
        let Some((query, whole)) = self.match_query() else {
            return Outcome::default();
        };
        let found = self.occurrences(&query, whole);
        if found.is_empty() {
            return Outcome::default();
        }
        let p = self.selections.primary();
        let primary = found
            .iter()
            .position(|r| r.start <= p.head && p.head <= r.end)
            .unwrap_or(0);
        let items = found
            .iter()
            .map(|r| Selection::new(r.start, r.end))
            .collect();
        self.selections = Selections::from_vec(items, primary);
        self.match_whole_word = whole;
        self.moved()
    }

    /// Ctrl+Alt+Up and Down: a new caret one visual row past the topmost
    /// (or bottommost) caret, at its column. It becomes the primary.
    pub(super) fn add_caret_vertical(&mut self, down: bool) -> Outcome {
        let edge = if down {
            *self.selections.iter().last().expect("a selection")
        } else {
            *self.selections.iter().next().expect("a selection")
        };
        let (head, goal) = self.rows.vertical(
            &self.buffer,
            edge.head,
            edge.goal,
            if down { 1 } else { -1 },
            self.config.tab_size,
        );
        // At the first or last row there is nowhere to add one.
        if self.buffer.line_of(head) == self.buffer.line_of(edge.head) {
            return Outcome::default();
        }
        let mut caret = Selection::caret(head);
        caret.goal = Some(goal);
        self.selections.push(caret);
        self.moved()
    }

    /// Shift+Alt+I: a caret at the end of every line a selection spans but
    /// its last, and one at the selection's end on its last line (none when
    /// that end is the start of a line). Empty selections add nothing; with
    /// none to add, nothing changes. The last caret is the primary.
    pub(super) fn add_carets_to_line_ends(&mut self) -> Outcome {
        let mut items = Vec::new();
        for s in self.selections.iter().filter(|s| !s.is_empty()) {
            let r = s.range();
            let (first, last) = (self.buffer.line_of(r.start), self.buffer.line_of(r.end));
            for line in first..last {
                items.push(Selection::caret(self.buffer.line_end(line)));
            }
            if r.end > self.buffer.line_start(last) {
                items.push(Selection::caret(r.end));
            }
        }
        if items.is_empty() {
            return Outcome::default();
        }
        let primary = items.len() - 1;
        self.selections = Selections::from_vec(items, primary);
        self.history.break_group();
        self.moved()
    }

    /// Alt+click: add a caret at `at`, or remove the selection that holds
    /// it when more than one remains.
    pub(super) fn toggle_caret(&mut self, at: usize) -> Outcome {
        let at = self.buffer.floor_boundary(at);
        let hit = self.selections.iter().copied().find(|s| {
            let r = s.range();
            r.start <= at && at <= r.end
        });
        match hit {
            Some(s) if self.selections.len() > 1 => {
                let items: Vec<Selection> = self
                    .selections
                    .iter()
                    .copied()
                    .filter(|x| *x != s)
                    .collect();
                let primary = items.len() - 1;
                self.selections = Selections::from_vec(items, primary);
            }
            Some(_) => return Outcome::default(),
            None => self.selections.push(Selection::caret(at)),
        }
        self.moved()
    }

    /// A column select from `(line, cells)` to `(line, cells)`: one
    /// selection per line between them, over the same drawn columns. A line
    /// too short to reach the left column takes none, unless every line is
    /// (then each takes a caret at its end).
    pub(super) fn column_select(&mut self, from: (usize, usize), to: (usize, usize)) -> Outcome {
        let tab = self.config.tab_size;
        let last = self.buffer.len_lines() - 1;
        let (l0, l1) = (from.0.min(last), to.0.min(last));
        let (top, bottom) = (l0.min(l1), l0.max(l1));
        let (left, right) = (from.1.min(to.1), from.1.max(to.1));
        let leftward = to.1 < from.1;
        let mut items = Vec::with_capacity(bottom - top + 1);
        let mut short = Vec::new();
        for line in top..=bottom {
            if self.rows.is_hidden(line) {
                continue;
            }
            let start = self.buffer.line_start(line);
            let text = self.buffer.line(line);
            let width = cells_to(&text, text.len(), tab);
            let a = start + motion::byte_at_cells(&text, left, tab);
            let b = start + motion::byte_at_cells(&text, right, tab);
            if width < left {
                short.push(Selection::caret(start + text.len()));
                continue;
            }
            items.push(if leftward {
                Selection::new(b, a)
            } else {
                Selection::new(a, b)
            });
        }
        if items.is_empty() {
            items = short;
        }
        if items.is_empty() {
            return Outcome::default();
        }
        // The primary is the row the drag is on.
        let primary = if l1 >= l0 { items.len() - 1 } else { 0 };
        self.selections = Selections::from_vec(items, primary);
        self.history.break_group();
        self.moved()
    }

    /// Ctrl+Shift+\: every caret beside a bracket jumps to its partner;
    /// one inside a pair jumps to the pair's closer.
    pub(super) fn jump_to_bracket(&mut self) -> Outcome {
        let buffer = &self.buffer;
        let before = self.selections.clone();
        self.selections.map(|s| {
            let to = match brackets::pair_at(buffer, s.head) {
                Some((open, close)) => {
                    if s.head == open || s.head == open + 1 {
                        close
                    } else {
                        open
                    }
                }
                None => match brackets::enclosing(buffer, s.head) {
                    Some((_, close)) => close,
                    None => return s,
                },
            };
            Selection::caret(to)
        });
        if self.selections == before {
            return Outcome::default();
        }
        self.history.break_group();
        self.moved()
    }

    /// Fold `folds`.
    pub(super) fn fold(&mut self, folds: &[Fold]) -> Outcome {
        if !self.rows.fold(folds, &self.buffer) {
            return Outcome::default();
        }
        // A caret the fold hid goes to the header, as VS Code moves it.
        let buffer = &self.buffer;
        let rows = &self.rows;
        self.selections.map(|s| {
            let line = buffer.line_of(s.head);
            if rows.is_hidden(line) {
                let header = folds
                    .iter()
                    .filter(|f| f.hidden().contains(&line))
                    .map(|f| f.header)
                    .min()
                    .unwrap_or(line);
                Selection::caret(buffer.line_end(header))
            } else {
                s
            }
        });
        self.moved()
    }

    /// Open the folds headed at `line`, or that hide it.
    pub(super) fn unfold(&mut self, line: usize) -> Outcome {
        let opened = self.rows.unfold_at(line, &self.buffer) | self.rows.reveal(line, &self.buffer);
        if opened {
            self.moved()
        } else {
            Outcome::default()
        }
    }

    /// Open every fold.
    pub(super) fn unfold_all(&mut self) -> Outcome {
        if self.rows.unfold_all(&self.buffer) {
            self.moved()
        } else {
            Outcome::default()
        }
    }

    /// Open any fold that hides a caret (after a move or an edit landed it
    /// there).
    pub(super) fn reveal_carets(&mut self) -> bool {
        if self.rows.folds().is_empty() {
            return false;
        }
        let lines: Vec<usize> = self
            .selections
            .iter()
            .map(|s| self.buffer.line_of(s.head))
            .collect();
        let mut opened = false;
        for line in lines {
            if self.rows.is_hidden(line) {
                opened |= self.rows.reveal(line, &self.buffer);
            }
        }
        opened
    }
}

#[cfg(test)]
mod tests {
    use crate::edit::{EditCommand as C, EditorConfig, EditorState};

    fn state(text: &str) -> EditorState {
        EditorState::new(text, EditorConfig::default())
    }

    fn ranges(s: &EditorState) -> Vec<std::ops::Range<usize>> {
        s.selections().iter().map(|x| x.range()).collect()
    }

    #[test]
    fn ctrl_d_selects_the_word_then_adds_whole_word_matches_with_wrap() {
        let mut s = state("foo bar foo foobar foo");
        s.apply(
            C::PlaceCaret {
                at: 9,
                extend: false,
            },
            0,
        );
        s.apply(C::AddNextMatch, 0);
        assert_eq!(ranges(&s), vec![8..11]);
        s.apply(C::AddNextMatch, 0);
        assert_eq!(
            ranges(&s),
            vec![8..11, 19..22],
            "foobar is not a whole word"
        );
        s.apply(C::AddNextMatch, 0);
        assert_eq!(ranges(&s), vec![0..3, 8..11, 19..22], "wraps to the start");
        assert_eq!(s.selections().primary().range(), 0..3);
        // Every occurrence is selected: nothing more to add.
        assert!(!s.apply(C::AddNextMatch, 0).moved);
        // Typing replaces all three as one undo step.
        s.apply(C::Insert("x".into()), 0);
        assert_eq!(s.buffer().to_string(), "x bar x foobar x");
        s.apply(C::Undo, 0);
        assert_eq!(s.buffer().to_string(), "foo bar foo foobar foo");
    }

    #[test]
    fn skip_moves_the_primary_and_select_all_takes_every_match() {
        let mut s = state("ab ab ab ab");
        s.apply(
            C::Select {
                ranges: std::iter::once(0..2).collect(),
            },
            0,
        );
        s.apply(C::AddNextMatch, 0);
        s.apply(C::SkipToNextMatch, 0);
        assert_eq!(ranges(&s), vec![0..2, 6..8]);
        s.apply(C::SelectAllMatches, 0);
        assert_eq!(ranges(&s), vec![0..2, 3..5, 6..8, 9..11]);
    }

    #[test]
    fn carets_add_above_and_below_and_alt_click_toggles() {
        let mut s = state("abcdef\nab\nabcdef\nabcdef");
        s.apply(
            C::PlaceCaret {
                at: 7 + 3 + 4,
                extend: false,
            },
            0,
        );
        s.apply(C::AddCaretVertical { down: true }, 0);
        s.apply(C::AddCaretVertical { down: false }, 0);
        let heads: Vec<usize> = s.selections().iter().map(|x| x.head).collect();
        assert_eq!(heads, vec![9, 14, 21]);
        s.apply(C::Insert("_".into()), 0);
        assert_eq!(s.buffer().to_string(), "abcdef\nab_\nabcd_ef\nabcd_ef");
        s.apply(C::ToggleCaret { at: 1 }, 0);
        assert_eq!(s.selections().len(), 4);
        s.apply(C::ToggleCaret { at: 1 }, 0);
        assert_eq!(s.selections().len(), 3);
    }

    #[test]
    fn a_column_select_takes_the_same_columns_on_every_line() {
        let mut s = state("abcdef\nab\nabcdef");
        s.apply(
            C::ColumnSelect {
                from: (0, 1),
                to: (2, 4),
            },
            0,
        );
        assert_eq!(ranges(&s), vec![1..4, 8..9, 11..14]);
    }

    /// VS Code's rule: every spanned line's end, and the selection's own end
    /// on its last line unless that end starts the line.
    #[test]
    // One selection is the case under test: a `Select` of one range.
    #[allow(clippy::single_range_in_vec_init)]
    fn carets_go_to_the_ends_of_the_selected_lines() {
        let mut s = state("one\ntwo\nthree\nfour");
        // `ne` .. `th`: three lines.
        s.apply(
            C::Select {
                ranges: vec![1..10],
            },
            0,
        );
        s.apply(C::AddCaretsToLineEnds, 0);
        assert_eq!(ranges(&s), vec![3..3, 7..7, 10..10]);
        assert_eq!(s.selections().primary().head, 10);
        s.apply(C::Insert("!".into()), 0);
        assert_eq!(s.buffer().to_string(), "one!\ntwo!\nth!ree\nfour");
        // A whole-line selection ends at the next line's start: that line
        // takes no caret.
        let mut s = state("a\nb\nc");
        s.apply(C::Select { ranges: vec![0..4] }, 0);
        s.apply(C::AddCaretsToLineEnds, 0);
        assert_eq!(ranges(&s), vec![1..1, 3..3]);
        // A bare caret has nothing to spread.
        let mut s = state("a\nb");
        s.apply(C::Select { ranges: vec![1..1] }, 0);
        s.apply(C::AddCaretsToLineEnds, 0);
        assert_eq!(ranges(&s), vec![1..1]);
    }

    #[test]
    fn paste_of_as_many_lines_as_carets_puts_one_at_each() {
        let mut s = state("a\nb\nc");
        s.apply(
            C::Select {
                ranges: vec![0..1, 2..3, 4..5],
            },
            0,
        );
        let copied = s.apply(C::Copy, 0).clipboard.expect("copy");
        assert_eq!(copied, "a\nb\nc");
        s.apply(C::Paste("x\ny\nz".into()), 0);
        assert_eq!(s.buffer().to_string(), "x\ny\nz");
    }

    #[test]
    fn the_bracket_jump_goes_to_the_partner_and_back() {
        let mut s = state("f(a, [b]) {}");
        s.apply(
            C::PlaceCaret {
                at: 1,
                extend: false,
            },
            0,
        );
        s.apply(C::JumpToBracket, 0);
        assert_eq!(s.selections().primary().head, 8);
        s.apply(C::JumpToBracket, 0);
        assert_eq!(s.selections().primary().head, 1);
        s.apply(
            C::PlaceCaret {
                at: 3,
                extend: false,
            },
            0,
        );
        s.apply(C::JumpToBracket, 0);
        assert_eq!(s.selections().primary().head, 8, "inside: to the closer");
    }
}
