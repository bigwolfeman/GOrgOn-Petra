//! Find in a [`TextBuffer`]: the matches of one query as byte ranges, kept
//! in step with edits through the same [`EditRecord`]s the syntax tree
//! takes (spec 006 FR-004, FR-023).
//!
//! A query is one line or several. A one-line query (no line break, and as
//! a regex no `\n` escape) only ever matches inside one line, VS Code's
//! rule: a regex is run on each line alone, so `\s` or `[^x]` never cross a
//! line end. That keeps the update after an edit local: the matches on the
//! lines an edit touched are found again, the ones after it shift by the
//! edit's length change, and the rest stay. A paste of the whole file
//! re-searches the whole file; a keystroke re-searches one line. A query of
//! several lines can match across lines, so every edit searches it again.
//!
//! Matching:
//! - with match case, plain byte equality (`str::find`);
//! - without it, each `char` folds to the first `char` of its lowercase
//!   form, so a match keeps the byte length of the text it covers (a full
//!   lowercase can grow a `char`, `İ` to two, and would not). An ASCII
//!   query takes a byte scan that folds ASCII letters only, so the few
//!   non-ASCII letters whose fold is ASCII (`İ`, the Kelvin sign) do not
//!   match it;
//! - as a regular expression ([`FindOptions::regex`]), the `regex` crate's
//!   syntax, case-blind unless match case is on; a pattern that does not
//!   compile finds nothing and says why ([`Finder::error`]); an empty match
//!   is skipped;
//! - whole word asks for no word `char` (alphanumeric or `_`) on either
//!   side of the match.
//!
//! A scope ([`Finder::set_scope`], find in selection) keeps only the
//! matches inside it, and follows edits as the matches do.
//!
//! Matches never overlap: after one, the search goes on from its end.
//! Replace builds an [`EditCommand::ReplaceRanges`](super::EditCommand)
//! from [`Finder::replacements_with`], so a replace all is one transaction
//! and one undo group; a regex replacement expands `$1` and `${name}`.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

use super::buffer::TextBuffer;
use super::transaction::EditRecord;

/// How a query matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FindOptions {
    /// Letters match only in the same case.
    pub match_case: bool,
    /// A match has no word character on either side.
    pub whole_word: bool,
    /// The query is a regular expression.
    pub regex: bool,
}

/// One query's matches in a buffer, sorted and non-overlapping.
#[derive(Clone, Debug, Default)]
pub struct Finder {
    query: String,
    options: FindOptions,
    /// The query folded `char` by `char`, for the case-blind search.
    folded: Vec<char>,
    /// The compiled query, under [`FindOptions::regex`].
    pattern: Option<Regex>,
    /// Why the query does not compile as a regex.
    error: Option<String>,
    /// Only matches inside this range count (find in selection).
    scope: Option<Range<usize>>,
    matches: Vec<Range<usize>>,
}

impl Finder {
    /// A finder for `query` under `options`, searched over `buffer`.
    #[must_use]
    pub fn new(query: impl Into<String>, options: FindOptions, buffer: &TextBuffer) -> Self {
        let mut finder = Self {
            query: query.into(),
            options,
            ..Self::default()
        };
        finder.refold();
        finder.search(buffer);
        finder
    }

    /// The query.
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> FindOptions {
        self.options
    }

    /// Why the query finds nothing as a regular expression: the compiler's
    /// message. [`None`] for a query that compiles, or a plain one.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether the query may match across lines: it holds a line break, or
    /// as a regex the `\n` escape.
    #[must_use]
    pub fn multi_line(&self) -> bool {
        self.query.contains('\n') || (self.options.regex && self.query.contains("\\n"))
    }

    /// The range matches are kept inside, if any (find in selection).
    #[must_use]
    pub fn scope(&self) -> Option<Range<usize>> {
        self.scope.clone()
    }

    /// Search for `query` instead.
    pub fn set_query(&mut self, query: impl Into<String>, buffer: &TextBuffer) {
        let query = query.into();
        if query == self.query {
            return;
        }
        self.query = query;
        self.refold();
        self.search(buffer);
    }

    /// Match under `options` instead.
    pub fn set_options(&mut self, options: FindOptions, buffer: &TextBuffer) {
        if options == self.options {
            return;
        }
        self.options = options;
        self.refold();
        self.search(buffer);
    }

    /// Keep only the matches inside `scope` ([`None`]: the whole text).
    pub fn set_scope(&mut self, scope: Option<Range<usize>>, buffer: &TextBuffer) {
        if scope == self.scope {
            return;
        }
        self.scope = scope;
        self.search(buffer);
    }

    /// Every match, in order.
    #[must_use]
    pub fn matches(&self) -> &[Range<usize>] {
        &self.matches
    }

    /// The matches that touch `range`, a line's bytes for drawing: those
    /// that start inside it, and a multi-line match that runs into it.
    /// Matches never overlap, so their ends are in order too.
    #[must_use]
    pub fn within(&self, range: Range<usize>) -> &[Range<usize>] {
        let from = self.matches.partition_point(|m| m.end <= range.start);
        let to = self.matches.partition_point(|m| m.start < range.end);
        &self.matches[from..to.max(from)]
    }

    /// The index of the match that is exactly `range`, as "n of m" counts.
    #[must_use]
    pub fn index_of(&self, range: &Range<usize>) -> Option<usize> {
        let at = self.matches.partition_point(|m| m.start < range.start);
        (self.matches.get(at) == Some(range)).then_some(at)
    }

    /// The first match that starts at or after `at`, wrapping to the first
    /// match. [`None`] with no matches.
    #[must_use]
    pub fn next_from(&self, at: usize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let i = self.matches.partition_point(|m| m.start < at);
        Some(if i == self.matches.len() { 0 } else { i })
    }

    /// The last match that starts before `at`, wrapping to the last match.
    /// [`None`] with no matches.
    #[must_use]
    pub fn prev_before(&self, at: usize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let i = self.matches.partition_point(|m| m.start < at);
        Some(if i == 0 {
            self.matches.len() - 1
        } else {
            i - 1
        })
    }

    /// Every match paired with `with` taken literally, for one
    /// [`EditCommand::ReplaceRanges`](super::EditCommand).
    #[must_use]
    pub fn replacements(&self, with: &str) -> Vec<(Range<usize>, String)> {
        self.matches
            .iter()
            .map(|m| (m.clone(), with.to_owned()))
            .collect()
    }

    /// Every match paired with what it becomes: `with`, its `$1` and
    /// `${name}` expanded to the match's captures under a regex, then
    /// passed through `transform` with the matched text (a host's preserve
    /// case). For one [`EditCommand::ReplaceRanges`](super::EditCommand).
    #[must_use]
    pub fn replacements_with(
        &self,
        buffer: &TextBuffer,
        with: &str,
        transform: &dyn Fn(&str, String) -> String,
    ) -> Vec<(Range<usize>, String)> {
        let whole = (self.pattern.is_some() && self.multi_line()).then(|| buffer.to_string());
        self.matches
            .iter()
            .map(|m| {
                let expanded = self.expand(buffer, whole.as_deref(), m, with);
                let matched = buffer.slice(m.clone());
                (m.clone(), transform(&matched, expanded))
            })
            .collect()
    }

    /// What the match `range` becomes for `with`, as
    /// [`Self::replacements_with`] computes it for each match.
    #[must_use]
    pub fn replacement(
        &self,
        buffer: &TextBuffer,
        range: &Range<usize>,
        with: &str,
        transform: &dyn Fn(&str, String) -> String,
    ) -> String {
        let whole = (self.pattern.is_some() && self.multi_line()).then(|| buffer.to_string());
        let expanded = self.expand(buffer, whole.as_deref(), range, with);
        transform(&buffer.slice(range.clone()), expanded)
    }

    /// `with` with the captures of the match at `range` expanded, run in
    /// the text the search ran it in (its line, or `whole`), so anchors and
    /// look-arounds see the same context. Literal without a regex.
    fn expand(
        &self,
        buffer: &TextBuffer,
        whole: Option<&str>,
        range: &Range<usize>,
        with: &str,
    ) -> String {
        let Some(pattern) = &self.pattern else {
            return with.to_owned();
        };
        let line;
        let (hay, base) = match whole {
            Some(text) => (text, 0),
            None => {
                let at = buffer.line_of(range.start);
                let start = buffer.line_start(at);
                line = buffer.slice(start..buffer.line_end(at));
                (line.as_ref(), start)
            }
        };
        let rel = range.start - base..range.end - base;
        match pattern.captures_at(hay, rel.start) {
            Some(caps) if caps.get(0).is_some_and(|m| m.range() == rel) => {
                let mut out = String::new();
                caps.expand(with, &mut out);
                out
            }
            _ => with.to_owned(),
        }
    }

    /// Follow `records`, applied in order, to `buffer` as it now stands.
    /// Only the lines they touched are searched again, unless the query
    /// spans lines.
    pub fn apply(&mut self, records: &[EditRecord], buffer: &TextBuffer) {
        if records.is_empty() {
            return;
        }
        if let Some(scope) = self.scope.as_mut() {
            for record in records {
                // A start inside the replaced bytes stays at their start; an
                // insertion right at the start joins the scope.
                let start = if scope.start <= record.start_byte {
                    scope.start
                } else if scope.start < record.old_end_byte {
                    record.start_byte
                } else {
                    map_point(scope.start, record)
                };
                scope.end = map_point(scope.end, record).max(start);
                scope.start = start;
            }
        }
        if self.query.is_empty() || self.error.is_some() {
            return;
        }
        if self.multi_line() {
            self.search(buffer);
            return;
        }
        // The bytes each record left changed, in the final text: a span
        // maps through every later record as the matches do.
        let mut dirty: Vec<Range<usize>> = Vec::with_capacity(records.len());
        for record in records {
            let old = record.start_byte..record.old_end_byte;
            let grow = record.new_end_byte as isize - record.old_end_byte as isize;
            let shift = |at: usize| at.saturating_add_signed(grow);
            self.matches.retain_mut(|m| {
                if m.end < old.start || (m.end == old.start && old.start != old.end) {
                    true
                } else if m.start > old.end || (m.start == old.end && old.start != old.end) {
                    *m = shift(m.start)..shift(m.end);
                    true
                } else {
                    // Touched, or an insertion right at its edge: the line
                    // is searched again.
                    false
                }
            });
            for span in &mut dirty {
                span.start = map_point(span.start, record);
                span.end = map_point(span.end, record);
            }
            dirty.push(record.start_byte..record.new_end_byte);
        }
        // The lines the spans cover, merged.
        let mut lines: Vec<Range<usize>> = dirty
            .iter()
            .map(|span| buffer.line_of(span.start)..buffer.line_of(span.end) + 1)
            .collect();
        lines.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(lines.len());
        for r in lines {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        for lines in merged {
            let bytes = buffer.line_start(lines.start)..buffer.line_end(lines.end - 1);
            let from = self.matches.partition_point(|m| m.start < bytes.start);
            let to = self.matches.partition_point(|m| m.start <= bytes.end);
            let mut found = Vec::new();
            self.find_lines(&buffer.slice(bytes.clone()), bytes.start, &mut found);
            self.matches.splice(from..to.max(from), found);
        }
        self.keep_scoped();
    }

    /// Search the whole buffer again.
    fn search(&mut self, buffer: &TextBuffer) {
        self.matches.clear();
        if self.query.is_empty() || self.error.is_some() {
            return;
        }
        let mut found = Vec::new();
        self.find_lines(&buffer.slice(0..buffer.len_bytes()), 0, &mut found);
        self.matches = found;
        self.keep_scoped();
    }

    /// Drop the matches outside the scope.
    fn keep_scoped(&mut self) {
        if let Some(scope) = &self.scope {
            self.matches
                .retain(|m| m.start >= scope.start && m.end <= scope.end);
        }
    }

    fn refold(&mut self) {
        self.folded = self.query.chars().map(fold).collect();
        self.pattern = None;
        self.error = None;
        if self.options.regex && !self.query.is_empty() {
            match RegexBuilder::new(&self.query)
                .case_insensitive(!self.options.match_case)
                .multi_line(true)
                .build()
            {
                Ok(pattern) => self.pattern = Some(pattern),
                Err(error) => self.error = Some(short_error(&error)),
            }
        }
    }

    /// Push the matches in `text`, which starts at byte `base`, onto `out`:
    /// line by line for a one-line regex, so it never crosses a line end.
    fn find_lines(&self, text: &str, base: usize, out: &mut Vec<Range<usize>>) {
        if self.pattern.is_none() || self.multi_line() {
            self.find_in(text, base, out);
            return;
        }
        let mut at = 0;
        for line in text.split('\n') {
            self.find_in(line, base + at, out);
            at += line.len() + 1;
        }
    }

    /// Push the matches in `text`, which starts at byte `base`, onto `out`.
    fn find_in(&self, text: &str, base: usize, out: &mut Vec<Range<usize>>) {
        let whole = self.options.whole_word;
        let mut keep = |start: usize, end: usize| {
            if !whole || bounded(text, start, end) {
                out.push(base + start..base + end);
                true
            } else {
                false
            }
        };
        let next_char = |at: usize| at + text[at..].chars().next().map_or(1, char::len_utf8);
        if let Some(pattern) = &self.pattern {
            let mut from = 0;
            while from <= text.len() {
                let Some(m) = pattern.find_at(text, from) else {
                    break;
                };
                if m.is_empty() {
                    if m.start() >= text.len() {
                        break;
                    }
                    from = next_char(m.start());
                } else if keep(m.start(), m.end()) {
                    from = m.end();
                } else {
                    from = next_char(m.start());
                }
            }
            return;
        }
        if self.options.match_case {
            let len = self.query.len();
            let mut from = 0;
            while let Some(i) = text[from..].find(self.query.as_str()) {
                let start = from + i;
                if keep(start, start + len) {
                    from = start + len;
                } else {
                    from = next_char(start);
                }
            }
            return;
        }
        if self.query.is_ascii() {
            // ASCII bytes never sit inside a multi-byte `char`, so a byte
            // scan never splits one.
            let q = self.query.as_bytes();
            let hay = text.as_bytes();
            let (lo, hi) = (q[0].to_ascii_lowercase(), q[0].to_ascii_uppercase());
            let mut i = 0;
            while i + q.len() <= hay.len() {
                let Some(step) = hay[i..=hay.len() - q.len()]
                    .iter()
                    .position(|b| *b == lo || *b == hi)
                else {
                    break;
                };
                let start = i + step;
                if hay[start..start + q.len()].eq_ignore_ascii_case(q)
                    && keep(start, start + q.len())
                {
                    i = start + q.len();
                } else {
                    i = start + 1;
                }
            }
            return;
        }
        let first = self.folded[0];
        let mut starts = text.char_indices();
        while let Some((start, c)) = starts.next() {
            if fold(c) != first {
                continue;
            }
            let mut end = start;
            let mut rest = text[start..].chars();
            let hit = self.folded.iter().all(|want| match rest.next() {
                Some(c) if fold(c) == *want => {
                    end += c.len_utf8();
                    true
                }
                _ => false,
            });
            if hit && keep(start, end) {
                // Resume after the match: skip the `char`s it covered.
                while starts.offset() < end {
                    starts.next();
                }
            }
        }
    }
}

/// The last line of a regex compile error: the caret line and the cause,
/// without the pattern echo above them.
fn short_error(error: &regex::Error) -> String {
    let text = error.to_string();
    text.lines()
        .rev()
        .find(|line| line.trim_start().starts_with("error:"))
        .map_or_else(
            || text.lines().last().unwrap_or_default().to_owned(),
            |line| {
                line.trim_start()
                    .trim_start_matches("error:")
                    .trim()
                    .to_owned()
            },
        )
}

/// `at` in the text before `record` mapped to the text after it. A point
/// inside the replaced bytes goes to the end of the new ones.
fn map_point(at: usize, record: &EditRecord) -> usize {
    if at < record.start_byte {
        at
    } else if at >= record.old_end_byte {
        at - record.old_end_byte + record.new_end_byte
    } else {
        record.new_end_byte
    }
}

/// A `char` folded for the case-blind search.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// No word `char` touches `text[start..end]` from outside.
fn bounded(text: &str, start: usize, end: usize) -> bool {
    !text[..start].chars().next_back().is_some_and(is_word)
        && !text[end..].chars().next().is_some_and(is_word)
}

#[cfg(test)]
// A list of one match is a list of ranges that happens to hold one.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::edit::{EditCommand, EditorConfig, EditorState};

    fn ranges(finder: &Finder) -> Vec<Range<usize>> {
        finder.matches().to_vec()
    }

    fn opts(match_case: bool, whole_word: bool) -> FindOptions {
        FindOptions {
            match_case,
            whole_word,
            regex: false,
        }
    }

    fn re(match_case: bool) -> FindOptions {
        FindOptions {
            match_case,
            whole_word: false,
            regex: true,
        }
    }

    #[test]
    fn case_blind_by_default_and_exact_with_match_case() {
        let buffer = TextBuffer::from_str("Foo foo FOO\nfood");
        let blind = Finder::new("foo", opts(false, false), &buffer);
        assert_eq!(ranges(&blind), vec![0..3, 4..7, 8..11, 12..15]);
        let exact = Finder::new("foo", opts(true, false), &buffer);
        assert_eq!(ranges(&exact), vec![4..7, 12..15]);
    }

    #[test]
    fn whole_word_needs_a_boundary_on_both_sides() {
        let buffer = TextBuffer::from_str("foo food _foo foo_ (foo)\nfoo");
        let words = Finder::new("foo", opts(false, true), &buffer);
        assert_eq!(ranges(&words), vec![0..3, 20..23, 25..28]);
        let exact = Finder::new("foo", opts(true, true), &buffer);
        assert_eq!(ranges(&exact), ranges(&words));
    }

    #[test]
    fn a_rejected_word_does_not_hide_the_next_one() {
        let buffer = TextBuffer::from_str("aa a");
        let words = Finder::new("a", opts(true, true), &buffer);
        assert_eq!(ranges(&words), [3..4]);
        let blind = Finder::new("a", opts(false, true), &buffer);
        assert_eq!(ranges(&blind), [3..4]);
    }

    #[test]
    fn matches_never_overlap() {
        let buffer = TextBuffer::from_str("aaaa");
        assert_eq!(
            ranges(&Finder::new("aa", opts(false, false), &buffer)),
            vec![0..2, 2..4]
        );
    }

    #[test]
    fn a_non_ascii_query_folds_per_char_and_keeps_byte_lengths() {
        // `İ` lowercases to two chars; folding keeps the first, so the
        // match covers the original two bytes.
        let buffer = TextBuffer::from_str("Ärger ärger İx");
        let finder = Finder::new("ä", opts(false, false), &buffer);
        assert_eq!(ranges(&finder), vec![0..2, 7..9]);
        let dotted = Finder::new("i̇x", opts(false, false), &buffer);
        assert!(
            dotted.matches().is_empty(),
            "a two-char fold is not a match"
        );
        // An ASCII query folds ASCII only: `İ` is not an `i` to it.
        let i = Finder::new("ix", opts(false, false), &buffer);
        assert!(i.matches().is_empty());
        let x = Finder::new("İX", opts(false, false), &buffer);
        assert_eq!(ranges(&x), [14..17]);
    }

    #[test]
    fn an_ascii_query_skips_over_multibyte_text() {
        let buffer = TextBuffer::from_str("日本 Ab 日AB");
        let finder = Finder::new("ab", opts(false, false), &buffer);
        assert_eq!(ranges(&finder), vec![7..9, 13..15]);
    }

    #[test]
    fn stepping_wraps_both_ways() {
        let buffer = TextBuffer::from_str("x x x");
        let finder = Finder::new("x", FindOptions::default(), &buffer);
        assert_eq!(finder.next_from(1), Some(1));
        assert_eq!(finder.next_from(5), Some(0));
        assert_eq!(finder.prev_before(0), Some(2));
        assert_eq!(finder.prev_before(2), Some(0));
        assert_eq!(finder.index_of(&(2..3)), Some(1));
        assert_eq!(finder.index_of(&(2..4)), None);
        let none = Finder::new("y", FindOptions::default(), &buffer);
        assert_eq!(none.next_from(0), None);
        assert_eq!(none.prev_before(0), None);
    }

    #[test]
    fn an_empty_query_finds_nothing_and_a_multiline_one_spans_lines() {
        let buffer = TextBuffer::from_str("a\nb a\nB");
        assert!(
            Finder::new("", FindOptions::default(), &buffer)
                .matches()
                .is_empty()
        );
        let two = Finder::new("a\nb", FindOptions::default(), &buffer);
        assert!(two.multi_line());
        assert_eq!(ranges(&two), [0..3, 4..7]);
        let exact = Finder::new("a\nb", opts(true, false), &buffer);
        assert_eq!(ranges(&exact), [0..3]);
    }

    #[test]
    fn a_regex_matches_per_line_unless_it_names_a_line_break() {
        let buffer = TextBuffer::from_str("let a1 = 2;\nlet b22 = 3;\n");
        let digits = Finder::new(r"[a-z]\d+", re(true), &buffer);
        assert_eq!(ranges(&digits), [4..6, 16..19]);
        assert!(!digits.multi_line());
        // `\s+` would cross the line end on the whole text; per line it
        // does not.
        let tail = Finder::new(r";\s*", re(true), &buffer);
        assert_eq!(ranges(&tail), [10..11, 23..24]);
        let across = Finder::new(r";\nlet", re(true), &buffer);
        assert!(across.multi_line());
        assert_eq!(ranges(&across), [10..15]);
        let anchored = Finder::new(r"^let", re(true), &buffer);
        assert_eq!(
            ranges(&anchored),
            [0..3, 12..15],
            "`^` is each line's start"
        );
        let blind = Finder::new(r"LET", re(false), &buffer);
        assert_eq!(blind.matches().len(), 2, "case-blind unless match case");
    }

    #[test]
    fn a_bad_regex_finds_nothing_and_says_why_and_empty_matches_are_skipped() {
        let buffer = TextBuffer::from_str("aaa");
        let bad = Finder::new("(a", re(false), &buffer);
        assert!(bad.matches().is_empty());
        assert!(
            bad.error().is_some_and(|e| !e.is_empty()),
            "{:?}",
            bad.error()
        );
        let empty = Finder::new("b*", re(false), &buffer);
        assert!(
            empty.matches().is_empty(),
            "every match of b* here is empty"
        );
        let star = Finder::new("a*", re(false), &buffer);
        assert_eq!(ranges(&star), [0..3]);
    }

    #[test]
    fn a_regex_replacement_expands_captures_in_their_line() {
        let buffer = TextBuffer::from_str("x = foo(1);\ny = foo(22);");
        let finder = Finder::new(r"foo\((\d+)\)", re(true), &buffer);
        let keep = |_: &str, with: String| with;
        let edits = finder.replacements_with(&buffer, "bar[$1]", &keep);
        assert_eq!(
            edits,
            [(4..10, "bar[1]".to_owned()), (16..23, "bar[22]".to_owned())]
        );
        let upper = |matched: &str, with: String| format!("{matched}->{with}");
        assert_eq!(
            finder.replacement(&buffer, &(4..10), "$1", &upper),
            "foo(1)->1"
        );
        let plain = Finder::new("foo", FindOptions::default(), &buffer);
        assert_eq!(
            plain.replacements_with(&buffer, "$1", &keep)[0].1,
            "$1",
            "a plain query replaces literally"
        );
    }

    #[test]
    fn a_scope_keeps_the_matches_inside_it_and_follows_edits() {
        let mut state = EditorState::new("ab ab ab ab", EditorConfig::default());
        let mut finder = Finder::new("ab", FindOptions::default(), state.buffer());
        finder.set_scope(Some(3..8), state.buffer());
        assert_eq!(ranges(&finder), [3..5, 6..8]);
        state.apply(
            EditCommand::PlaceCaret {
                at: 0,
                extend: false,
            },
            0,
        );
        state.apply(EditCommand::Insert("xx".into()), 0);
        finder.apply(&state.take_records(), state.buffer());
        assert_eq!(finder.scope(), Some(5..10), "the scope moves with the text");
        assert_eq!(ranges(&finder), [5..7, 8..10]);
        finder.set_scope(None, state.buffer());
        assert_eq!(finder.matches().len(), 4);
    }

    #[test]
    fn within_returns_the_matches_of_one_line() {
        let buffer = TextBuffer::from_str("ab ab\nab\nxx ab");
        let finder = Finder::new("ab", FindOptions::default(), &buffer);
        assert_eq!(finder.within(buffer.line_range(0)), &[0..2, 3..5]);
        assert_eq!(finder.within(buffer.line_range(1)), &[6..8]);
        assert_eq!(finder.within(buffer.line_range(2)), &[12..14]);
    }

    /// After any edit, the incremental matches equal a fresh search.
    fn follows(text: &str, query: &str, options: FindOptions, edits: &[EditCommand]) {
        let mut state = EditorState::new(text, EditorConfig::default());
        let mut finder = Finder::new(query, options, state.buffer());
        for edit in edits {
            state.apply(edit.clone(), 0);
            let records = state.take_records();
            finder.apply(&records, state.buffer());
            let fresh = Finder::new(query, options, state.buffer());
            assert_eq!(
                ranges(&finder),
                ranges(&fresh),
                "after {edit:?} on {:?}",
                state.buffer().to_string()
            );
        }
    }

    #[test]
    fn matches_follow_typing_deleting_and_pasting() {
        let text = "let foo = foo;\nfoo(foo)\n\nfo o\n";
        let blind = FindOptions::default();
        let words = opts(false, true);
        let place = |at| EditCommand::PlaceCaret { at, extend: false };
        let edits = [
            place(3),
            EditCommand::Insert("x".into()),
            EditCommand::Backspace,
            place(30),
            EditCommand::Delete,
            EditCommand::Insert("o".into()),
            place(0),
            EditCommand::Paste("foo\nfoo foo\n".into()),
            EditCommand::SelectAll,
            EditCommand::Insert("foo".into()),
            EditCommand::Undo,
            EditCommand::Redo,
            EditCommand::Undo,
        ];
        follows(text, "foo", blind, &edits);
        follows(text, "foo", words, &edits);
        follows(text, "o", opts(true, false), &edits);
    }

    #[test]
    fn a_letter_typed_against_a_word_match_drops_it() {
        let mut state = EditorState::new("foo bar", EditorConfig::default());
        let mut finder = Finder::new("foo", opts(false, true), state.buffer());
        state.apply(
            EditCommand::PlaceCaret {
                at: 3,
                extend: false,
            },
            0,
        );
        state.apply(EditCommand::Insert("d".into()), 0);
        finder.apply(&state.take_records(), state.buffer());
        assert!(finder.matches().is_empty(), "food is not the word foo");
    }

    #[test]
    fn replace_all_is_one_undo_group() {
        let mut state = EditorState::new("a b a\na", EditorConfig::default());
        let finder = Finder::new("a", FindOptions::default(), state.buffer());
        state.apply(
            EditCommand::ReplaceRanges {
                edits: finder.replacements("xy"),
            },
            0,
        );
        assert_eq!(state.buffer().to_string(), "xy b xy\nxy");
        state.apply(EditCommand::Undo, 0);
        assert_eq!(state.buffer().to_string(), "a b a\na");
    }

    #[test]
    fn options_and_query_changes_search_again() {
        let buffer = TextBuffer::from_str("Ab ab");
        let mut finder = Finder::new("ab", FindOptions::default(), &buffer);
        assert_eq!(finder.matches().len(), 2);
        finder.set_options(opts(true, false), &buffer);
        assert_eq!(ranges(&finder), [3..5]);
        finder.set_query("Ab", &buffer);
        assert_eq!(ranges(&finder), [0..2]);
    }
}
