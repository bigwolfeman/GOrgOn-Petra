//! Bracket pairs: the bracket beside a caret and its partner (spec 006).
//!
//! A plain scan with nesting over `()`, `[]` and `{}`, bounded by
//! [`SCAN_LIMIT`] bytes each way so a caret beside an unclosed brace in a
//! huge file costs a bounded walk. It knows nothing of strings or comments;
//! a host with a syntax tree can pass a filter ([`pair_at_filtered`]) that
//! says which bytes are code.

use super::buffer::TextBuffer;

/// The most bytes a partner search walks from its bracket.
pub const SCAN_LIMIT: usize = 1 << 20;

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

fn partner(c: char) -> Option<(char, bool)> {
    PAIRS.iter().find_map(|&(o, cl)| {
        if c == o {
            Some((cl, true))
        } else if c == cl {
            Some((o, false))
        } else {
            None
        }
    })
}

/// The bracket pair touching the caret at `at`: the bracket just after it,
/// else the one just before it, with its partner. Byte offsets of the two
/// bracket chars, opener first.
#[must_use]
pub fn pair_at(buffer: &TextBuffer, at: usize) -> Option<(usize, usize)> {
    pair_at_filtered(buffer, at, &|_| true)
}

/// [`pair_at`], counting only brackets at bytes `code` accepts.
#[must_use]
pub fn pair_at_filtered(
    buffer: &TextBuffer,
    at: usize,
    code: &dyn Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let after = buffer.char_at(at).filter(|_| code(at));
    if let Some(c) = after
        && partner(c).is_some()
    {
        return partner_of(buffer, at, c, code).map(|p| order(at, p));
    }
    let before_at = buffer.prev_boundary(at);
    if before_at < at
        && let Some(c) = buffer.char_at(before_at).filter(|_| code(before_at))
        && partner(c).is_some()
    {
        return partner_of(buffer, before_at, c, code).map(|p| order(before_at, p));
    }
    None
}

fn order(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// The partner of bracket `c` at byte `at`.
fn partner_of(
    buffer: &TextBuffer,
    at: usize,
    c: char,
    code: &dyn Fn(usize) -> bool,
) -> Option<usize> {
    let (other, forward) = partner(c)?;
    let mut depth = 0usize;
    if forward {
        let end = buffer.len_bytes().min(at.saturating_add(SCAN_LIMIT));
        let mut i = buffer.next_boundary(at);
        while i < end {
            let ch = buffer.char_at(i)?;
            if code(i) {
                if ch == c {
                    depth += 1;
                } else if ch == other {
                    if depth == 0 {
                        return Some(i);
                    }
                    depth -= 1;
                }
            }
            i += ch.len_utf8();
        }
    } else {
        let floor = at.saturating_sub(SCAN_LIMIT);
        let mut i = at;
        while i > floor {
            i = buffer.prev_boundary(i);
            let ch = buffer.char_at(i)?;
            if code(i) {
                if ch == c {
                    depth += 1;
                } else if ch == other {
                    if depth == 0 {
                        return Some(i);
                    }
                    depth -= 1;
                }
            }
        }
    }
    None
}

/// The nearest bracket pair that encloses `at` (an opener before it whose
/// partner is at or after it), opener first.
#[must_use]
pub fn enclosing(buffer: &TextBuffer, at: usize) -> Option<(usize, usize)> {
    let floor = at.saturating_sub(SCAN_LIMIT);
    let mut depth = [0usize; 3];
    let mut i = at;
    while i > floor {
        i = buffer.prev_boundary(i);
        let ch = buffer.char_at(i)?;
        for (k, &(o, cl)) in PAIRS.iter().enumerate() {
            if ch == cl {
                depth[k] += 1;
            } else if ch == o {
                if depth[k] == 0 {
                    return partner_of(buffer, i, o, &|_| true).map(|p| (i, p));
                }
                depth[k] -= 1;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{enclosing, pair_at};
    use crate::edit::TextBuffer;

    #[test]
    fn the_bracket_beside_the_caret_finds_its_partner_through_nesting() {
        let b = TextBuffer::from_str("fn a() { if x { y(); } }");
        // Caret before `{` at 7.
        assert_eq!(pair_at(&b, 7), Some((7, 23)));
        // Caret after `}` at 23 (offset 24).
        assert_eq!(pair_at(&b, 24), Some((7, 23)));
        // Caret before `(` of `y(`.
        assert_eq!(pair_at(&b, 17), Some((17, 18)));
        assert_eq!(pair_at(&b, 2), None);
    }

    #[test]
    fn an_enclosing_pair_is_found_from_inside() {
        let b = TextBuffer::from_str("a { b ( c ) d }");
        assert_eq!(enclosing(&b, 12), Some((2, 14)));
        assert_eq!(enclosing(&b, 9), Some((6, 10)));
        assert_eq!(enclosing(&b, 0), None);
    }
}
