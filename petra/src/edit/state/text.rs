//! Text commands an editor offers beyond typing and the line moves: select
//! the line, a new line above or below, case transforms, sort and join,
//! the block comment, and cursor undo.
//!
//! Each edit is one transaction and one undo group. They follow VS Code's
//! commands of the same names (`expandLineSelection`, `insertLineAfter`,
//! `transformToUppercase`, `sortLinesAscending`, `joinLines`,
//! `blockComment`, `cursorUndo`).

use crate::edit::command::CaseTransform;
use crate::edit::history::EditKind;
use crate::edit::selection::{Selection, Selections};
use crate::edit::transaction::{Assoc, Change, Transaction};

use super::{EditorState, Outcome};

/// How many caret states cursor undo keeps.
pub(super) const CURSOR_HISTORY: usize = 64;

impl EditorState {
    /// Ctrl+L: each selection grows to its whole lines with their breaks; a
    /// selection that already is whole lines takes the next line too.
    pub(super) fn expand_line_selection(&mut self) -> Outcome {
        let len = self.buffer.len_bytes();
        let primary = self.selections.primary_index();
        let items = self
            .selections
            .iter()
            .map(|s| {
                let r = s.range();
                let first = self.buffer.line_of(r.start);
                let whole = !r.is_empty()
                    && self.buffer.line_start(first) == r.start
                    && (r.end == len
                        || self.buffer.line_start(self.buffer.line_of(r.end)) == r.end);
                let end_line = if whole {
                    self.buffer.line_of(r.end)
                } else {
                    let last = self.buffer.line_of(r.end);
                    if !r.is_empty() && self.buffer.line_start(last) == r.end && last > first {
                        last - 1
                    } else {
                        last
                    }
                };
                let start = if whole {
                    r.start
                } else {
                    self.buffer.line_start(first)
                };
                Selection::new(start, self.buffer.line_start(end_line + 1))
            })
            .collect();
        self.selections = Selections::from_vec(items, primary);
        self.history.break_group();
        self.moved()
    }

    /// Ctrl+Enter and Ctrl+Shift+Enter: a new line below (or above) each
    /// caret's line, indented as that line is, the caret on it.
    pub(super) fn insert_line(&mut self, above: bool, now_ms: u64) -> Outcome {
        let mut lines: Vec<usize> = self
            .selections
            .iter()
            .map(|s| self.buffer.line_of(s.head))
            .collect();
        lines.dedup();
        let indent_of = |line: usize| -> String {
            let text = self.buffer.line(line);
            text[..text.len() - text.trim_start().len()].to_owned()
        };
        let mut changes: Vec<Change> = lines
            .iter()
            .map(|&line| {
                let indent = indent_of(line);
                if above {
                    let at = self.buffer.line_start(line);
                    Change {
                        range: at..at,
                        text: format!("{indent}\n"),
                    }
                } else {
                    let at = self.buffer.line_end(line);
                    Change {
                        range: at..at,
                        text: format!("\n{indent}"),
                    }
                }
            })
            .collect();
        changes.sort_by_key(|c| c.range.start);
        changes.dedup_by_key(|c| c.range.start);
        let transaction = Transaction::new(changes.clone());
        let primary = self.selections.primary_index();
        let items = self
            .selections
            .iter()
            .map(|s| {
                let line = self.buffer.line_of(s.head);
                let at = if above {
                    transaction.map(self.buffer.line_start(line), Assoc::Before)
                        + indent_of(line).len()
                } else {
                    transaction.map(self.buffer.line_end(line), Assoc::After)
                };
                Selection::caret(at)
            })
            .collect();
        self.commit_with(changes, Selections::from_vec(items, primary), now_ms)
    }

    /// Upper, lower or title case: each selection's text, or the word at a
    /// bare caret. The selections keep covering the changed text.
    pub(super) fn transform_case(&mut self, to: CaseTransform, now_ms: u64) -> Outcome {
        let mut changes = Vec::new();
        let mut ranges = Vec::new();
        for s in self.selections.iter() {
            let range = if s.is_empty() {
                crate::edit::motion::word_at(&self.buffer, s.head)
            } else {
                s.range()
            };
            if range.is_empty() {
                ranges.push(None);
                continue;
            }
            let text = self.buffer.slice(range.clone()).into_owned();
            let changed = match to {
                CaseTransform::Upper => text.to_uppercase(),
                CaseTransform::Lower => text.to_lowercase(),
                CaseTransform::Title => title_case(&text),
            };
            ranges.push(Some((range.clone(), changed.len())));
            if changed != text {
                changes.push(Change {
                    range,
                    text: changed,
                });
            }
        }
        if changes.is_empty() {
            return Outcome::default();
        }
        changes.sort_by_key(|c| c.range.start);
        let transaction = Transaction::new(changes.clone());
        let primary = self.selections.primary_index();
        let items = self
            .selections
            .iter()
            .zip(ranges)
            .map(|(s, range)| match range {
                Some((range, _)) if !s.is_empty() => {
                    let start = transaction.map(range.start, Assoc::Before);
                    let end = transaction.map(range.end, Assoc::After);
                    if s.head >= s.anchor {
                        Selection::new(start, end)
                    } else {
                        Selection::new(end, start)
                    }
                }
                _ => Selection::caret(transaction.map(s.head, Assoc::Before)),
            })
            .collect();
        self.commit_with(changes, Selections::from_vec(items, primary), now_ms)
    }

    /// Sort the lines of each block of two or more lines, by their text.
    /// The bytes of a block keep their length, so every selection stays.
    pub(super) fn sort_lines(&mut self, descending: bool, now_ms: u64) -> Outcome {
        let mut changes = Vec::new();
        for block in self.blocks() {
            if block.len() < 2 {
                continue;
            }
            let mut lines: Vec<String> = block
                .clone()
                .map(|line| self.buffer.line(line).into_owned())
                .collect();
            let before = lines.join("\n");
            lines.sort();
            if descending {
                lines.reverse();
            }
            let after = lines.join("\n");
            if after != before {
                let start = self.buffer.line_start(block.start);
                changes.push(Change {
                    range: start..start + before.len(),
                    text: after,
                });
            }
        }
        if changes.is_empty() {
            return Outcome::default();
        }
        let selections = self.selections.clone();
        self.commit_with(changes, selections, now_ms)
    }

    /// Join the lines of each block into one, a single space at each
    /// joint and the next line's indentation gone; a block of one line
    /// joins the line after it. The caret goes to the last joint.
    pub(super) fn join_lines(&mut self, now_ms: u64) -> Outcome {
        let total = self.buffer.len_lines();
        let mut changes = Vec::new();
        for block in self.blocks() {
            let last = if block.len() < 2 {
                block.start + 1
            } else {
                block.end - 1
            };
            for line in block.start..last.min(total.saturating_sub(1)) {
                let text = self.buffer.line(line);
                let next = self.buffer.line(line + 1);
                let lead = next.len() - next.trim_start().len();
                let space = if text.trim_end().len() < text.len()
                    || text.is_empty()
                    || next.trim_start().is_empty()
                    || next.trim_start().starts_with([')', ']', '}'])
                {
                    ""
                } else {
                    " "
                };
                let end = self.buffer.line_end(line);
                changes.push(Change {
                    range: end..self.buffer.line_start(line + 1) + lead,
                    text: space.to_owned(),
                });
            }
        }
        if changes.is_empty() {
            return Outcome::default();
        }
        self.commit_changes(changes, EditKind::Other, false, now_ms)
    }

    /// Wrap each selection in the language's block comment, or unwrap one
    /// that already is; a bare caret gets an empty comment with the caret
    /// inside. Nothing without a block comment pair.
    pub(super) fn toggle_block_comment(&mut self, now_ms: u64) -> Outcome {
        let Some((open, close)) = self.config.block_comment else {
            return Outcome::default();
        };
        let mut changes = Vec::new();
        // Per selection: where its caret or range lands, as offsets into
        // the text before the edit plus a shift the edit adds.
        for s in self.selections.iter() {
            let r = s.range();
            let text = self.buffer.slice(r.clone());
            let trimmed = text.trim();
            if !r.is_empty()
                && trimmed.starts_with(open)
                && trimmed.ends_with(close)
                && trimmed.len() >= open.len() + close.len()
            {
                let lead = text.len() - text.trim_start().len();
                let start = r.start + lead;
                let end = start + trimmed.len();
                let inner = &trimmed[open.len()..trimmed.len() - close.len()];
                let open_len = open.len() + usize::from(inner.starts_with(' '));
                let close_len = close.len() + usize::from(inner.ends_with(' ') && inner.len() > 1);
                changes.push(Change {
                    range: start..start + open_len,
                    text: String::new(),
                });
                changes.push(Change {
                    range: end - close_len..end,
                    text: String::new(),
                });
            } else {
                changes.push(Change {
                    range: r.start..r.start,
                    text: format!("{open} "),
                });
                changes.push(Change {
                    range: r.end..r.end,
                    text: format!(" {close}"),
                });
            }
        }
        changes.sort_by_key(|c| (c.range.start, c.range.end));
        // A bare caret's two inserts sit at one place; keep them one change.
        let mut merged: Vec<Change> = Vec::with_capacity(changes.len());
        for change in changes {
            match merged.last_mut() {
                Some(last) if last.range == change.range && change.range.is_empty() => {
                    last.text.push_str(&change.text);
                }
                _ => merged.push(change),
            }
        }
        let transaction = Transaction::new(merged.clone());
        let primary = self.selections.primary_index();
        let open_len = open.len() + 1;
        let items = self
            .selections
            .iter()
            .map(|s| {
                let r = s.range();
                if r.is_empty() {
                    return Selection::caret(transaction.map(r.start, Assoc::Before) + open_len);
                }
                // The text between the markers stays selected.
                let start = transaction.map(r.start, Assoc::After);
                let end = transaction.map(r.end, Assoc::Before);
                let (start, end) = (start.min(end), end.max(start));
                if s.head >= s.anchor {
                    Selection::new(start, end)
                } else {
                    Selection::new(end, start)
                }
            })
            .collect();
        self.commit_with(merged, Selections::from_vec(items, primary), now_ms)
    }

    /// Ctrl+U: the carets as they were before the last caret move.
    pub(super) fn cursor_undo(&mut self) -> Outcome {
        let Some(before) = self.cursor_history.pop() else {
            return Outcome::default();
        };
        let len = self.buffer.len_bytes();
        let primary = before.primary_index();
        let items = before
            .iter()
            .map(|s| Selection::new(s.anchor.min(len), s.head.min(len)))
            .collect();
        self.selections = Selections::from_vec(items, primary);
        self.history.break_group();
        self.moved()
    }

    /// Remember `before` for cursor undo when a command moved the carets
    /// without editing the text.
    pub(super) fn remember_carets(&mut self, before: Selections, outcome: &Outcome) {
        if outcome.edited || before == self.selections {
            return;
        }
        if self.cursor_history.len() == CURSOR_HISTORY {
            self.cursor_history.remove(0);
        }
        self.cursor_history.push(before);
    }
}

/// `text` with the first letter of each word upper case and the rest lower
/// case: VS Code's title case, where a word starts after anything that is
/// not a letter, a digit or an apostrophe.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if c.is_alphanumeric() || c == '\'' {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

#[cfg(test)]
// A list of one selection is a list of ranges that happens to hold one.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use crate::edit::command::{CaseTransform, EditCommand as C, Motion};
    use crate::edit::state::{EditorConfig, EditorState};

    fn state(text: &str) -> EditorState {
        EditorState::new(text, EditorConfig::default())
    }

    fn text(s: &EditorState) -> String {
        s.buffer().to_string()
    }

    fn primary(s: &EditorState) -> std::ops::Range<usize> {
        s.selections().primary().range()
    }

    #[test]
    fn select_line_takes_the_line_then_the_next() {
        let mut s = state("ab\ncd\nef");
        s.apply(
            C::PlaceCaret {
                at: 1,
                extend: false,
            },
            0,
        );
        s.apply(C::ExpandLineSelection, 0);
        assert_eq!(primary(&s), 0..3);
        s.apply(C::ExpandLineSelection, 0);
        assert_eq!(primary(&s), 0..6);
        s.apply(C::ExpandLineSelection, 0);
        assert_eq!(primary(&s), 0..8, "the last line has no break");
    }

    #[test]
    fn a_new_line_below_or_above_keeps_the_indent_and_takes_the_caret() {
        let mut s = state("  ab\ncd");
        s.apply(
            C::PlaceCaret {
                at: 3,
                extend: false,
            },
            0,
        );
        s.apply(C::InsertLine { above: false }, 0);
        assert_eq!(text(&s), "  ab\n  \ncd");
        assert_eq!(primary(&s), 7..7);
        s.apply(C::InsertLine { above: true }, 0);
        assert_eq!(text(&s), "  ab\n  \n  \ncd");
        assert_eq!(primary(&s), 7..7);
        s.apply(C::Undo, 10_000);
        s.apply(C::Undo, 20_000);
        assert_eq!(text(&s), "  ab\ncd", "one undo each");
    }

    #[test]
    fn case_transforms_change_the_selection_or_the_word_at_the_caret() {
        let mut s = state("hello wide world");
        s.apply(
            C::PlaceCaret {
                at: 7,
                extend: false,
            },
            0,
        );
        s.apply(C::TransformCase(CaseTransform::Upper), 0);
        assert_eq!(text(&s), "hello WIDE world");
        s.apply(C::SelectAll, 0);
        s.apply(C::TransformCase(CaseTransform::Title), 0);
        assert_eq!(text(&s), "Hello Wide World");
        assert_eq!(primary(&s), 0..16, "the selection stays");
        s.apply(C::TransformCase(CaseTransform::Lower), 0);
        assert_eq!(text(&s), "hello wide world");
    }

    #[test]
    fn sort_orders_the_selected_lines_both_ways() {
        let mut s = state("c\na\nb\nz");
        s.apply(C::Select { ranges: vec![0..5] }, 0);
        s.apply(C::SortLines { descending: false }, 0);
        assert_eq!(text(&s), "a\nb\nc\nz");
        s.apply(C::SortLines { descending: true }, 0);
        assert_eq!(text(&s), "c\nb\na\nz");
        assert_eq!(primary(&s), 0..5);
    }

    #[test]
    fn join_takes_the_next_line_and_its_indent_away() {
        let mut s = state("let a =\n    1;\nb");
        s.apply(
            C::PlaceCaret {
                at: 0,
                extend: false,
            },
            0,
        );
        s.apply(C::JoinLines, 0);
        assert_eq!(text(&s), "let a = 1;\nb");
        s.apply(C::SelectAll, 0);
        s.apply(C::JoinLines, 0);
        assert_eq!(text(&s), "let a = 1; b");
    }

    #[test]
    fn the_block_comment_wraps_and_unwraps() {
        let config = EditorConfig {
            block_comment: Some(("/*", "*/")),
            ..EditorConfig::default()
        };
        let mut s = EditorState::new("a b c", config);
        s.apply(C::Select { ranges: vec![2..3] }, 0);
        s.apply(C::ToggleBlockComment, 0);
        assert_eq!(text(&s), "a /* b */ c");
        assert_eq!(primary(&s), 5..6, "the text inside stays selected");
        s.apply(C::Select { ranges: vec![2..9] }, 0);
        s.apply(C::ToggleBlockComment, 0);
        assert_eq!(text(&s), "a b c");
        s.apply(
            C::PlaceCaret {
                at: 0,
                extend: false,
            },
            0,
        );
        s.apply(C::ToggleBlockComment, 0);
        assert_eq!(text(&s), "/*  */a b c");
        assert_eq!(primary(&s), 3..3);
        let mut plain = state("x");
        assert!(!plain.apply(C::ToggleBlockComment, 0).edited);
    }

    #[test]
    fn cursor_undo_walks_back_the_caret_moves() {
        let mut s = state("abc def ghi");
        s.apply(
            C::PlaceCaret {
                at: 2,
                extend: false,
            },
            0,
        );
        s.apply(
            C::Move {
                motion: Motion::WordRight,
                extend: false,
            },
            0,
        );
        s.apply(
            C::Move {
                motion: Motion::WordRight,
                extend: false,
            },
            0,
        );
        let at = primary(&s);
        s.apply(C::CursorUndo, 0);
        assert_ne!(primary(&s), at);
        s.apply(C::CursorUndo, 0);
        assert_eq!(primary(&s), 2..2);
    }
}
