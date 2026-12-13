//! Keys to editor actions: a table, not code (spec 006 FR-005, FR-012).
//!
//! [`Keymap::vs_code`] is the default profile. A modal profile, or an
//! operator's rebinding, is another table built the same way; nothing that
//! applies an action reads a key.
//!
//! Printable text does not come through here: it arrives as
//! [`crate::input::InputEvent::Text`] and becomes [`EditCommand::Insert`].
//! Copy, cut, and paste usually arrive as their own events too; their chords
//! are in the table so a host that sends keys instead still works.

use super::command::{EditCommand, Motion};
use crate::input::{KeyCode, Modifiers};

/// What a key asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// A command on the editor state.
    Edit(EditCommand),
    /// Write the document (the host owns the disk).
    Save,
    /// Open find in the document.
    Find,
    /// Open find and replace.
    Replace,
    /// Scroll the view one line down (Ctrl+Down) or up (Ctrl+Up), the
    /// carets left where they are: the host owns the scroll.
    ScrollLine {
        /// Down, or up.
        down: bool,
    },
    /// Go to the next match of find (F3), opening find when it is closed.
    FindNext,
    /// Go to the previous match of find (Shift+F3).
    FindPrevious,
    /// Copy: the host also owns the clipboard, so it hears about it.
    Copy,
    /// Cut.
    Cut,
    /// Paste: the clipboard is the host's to read, so the host asks for it
    /// and answers with a paste of the text (the same paste the platform's
    /// own shortcut delivers).
    Paste,
    /// Leave the editor's raw keys (Escape with one caret and no bar open
    /// is still the editor's; the host decides).
    Escape,
    /// Fold or unfold: the host knows the fold ranges (a syntax tree, or
    /// indentation), so it turns these into [`EditCommand::Fold`] and
    /// friends.
    Fold(FoldAction),
}

/// A fold request the host resolves against its fold ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FoldAction {
    /// Fold the innermost foldable region at the primary caret
    /// (Ctrl+Shift+[).
    Fold,
    /// Unfold at the primary caret (Ctrl+Shift+]).
    Unfold,
    /// Fold every foldable region (Ctrl+K 0).
    FoldAll,
    /// Unfold everything (Ctrl+K Ctrl+J).
    UnfoldAll,
}

/// The first key of a two-key chord, held until the second arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pending {
    key: KeyCode,
    mods: Mods,
}

/// What a key means in the light of a pending first key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup<'a> {
    /// A whole chord: do this.
    Action(&'a KeyAction),
    /// The first key of a two-key chord: hold it and wait for the second.
    Prefix(Pending),
    /// Bound to nothing (a pending first key is dropped with it).
    Unbound,
}

/// The modifier combination of a binding, matched exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Mods {
    shift: bool,
    ctrl: bool,
    alt: bool,
}

impl Mods {
    fn modifiers(self) -> Modifiers {
        Modifiers {
            shift: self.shift,
            ctrl: self.ctrl,
            alt: self.alt,
            ..Modifiers::NONE
        }
    }
}

/// Letters compare without case: a host may send `L` for Ctrl+Shift+L.
fn normal(key: KeyCode) -> KeyCode {
    match key {
        KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
        other => other,
    }
}

impl From<Modifiers> for Mods {
    fn from(m: Modifiers) -> Self {
        Self {
            shift: m.shift,
            // Command on macOS plays Control's part.
            ctrl: m.ctrl || m.meta,
            alt: m.alt,
        }
    }
}

/// A table from keys to actions.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    entries: Vec<(KeyCode, Mods, KeyAction)>,
    /// Two-key chords: first key, then second key, then the action.
    sequences: Vec<(Pending, KeyCode, Mods, KeyAction)>,
}

const NONE: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: false,
};
const SHIFT: Mods = Mods {
    shift: true,
    ctrl: false,
    alt: false,
};
const CTRL: Mods = Mods {
    shift: false,
    ctrl: true,
    alt: false,
};
const CTRL_SHIFT: Mods = Mods {
    shift: true,
    ctrl: true,
    alt: false,
};
const ALT: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: true,
};
const SHIFT_ALT: Mods = Mods {
    shift: true,
    ctrl: false,
    alt: true,
};
const CTRL_ALT: Mods = Mods {
    shift: false,
    ctrl: true,
    alt: true,
};

impl Keymap {
    /// The VS Code profile.
    #[must_use]
    pub fn vs_code() -> Self {
        let mut map = Self::default();
        let moves = [
            (KeyCode::Left, NONE, Motion::Left),
            (KeyCode::Right, NONE, Motion::Right),
            (KeyCode::Up, NONE, Motion::Up),
            (KeyCode::Down, NONE, Motion::Down),
            (KeyCode::Left, CTRL, Motion::WordLeft),
            (KeyCode::Right, CTRL, Motion::WordRight),
            (KeyCode::Home, NONE, Motion::LineStart),
            (KeyCode::End, NONE, Motion::LineEnd),
            (KeyCode::Home, CTRL, Motion::DocStart),
            (KeyCode::End, CTRL, Motion::DocEnd),
            (KeyCode::PageUp, NONE, Motion::PageUp),
            (KeyCode::PageDown, NONE, Motion::PageDown),
        ];
        for (key, mods, motion) in moves {
            map.bind(
                key,
                mods,
                KeyAction::Edit(EditCommand::Move {
                    motion,
                    extend: false,
                }),
            );
            let extended = Mods {
                shift: true,
                ..mods
            };
            map.bind(
                key,
                extended,
                KeyAction::Edit(EditCommand::Move {
                    motion,
                    extend: true,
                }),
            );
        }
        let edits = [
            (KeyCode::Backspace, NONE, EditCommand::Backspace),
            (KeyCode::Backspace, SHIFT, EditCommand::Backspace),
            (KeyCode::Delete, NONE, EditCommand::Delete),
            (KeyCode::Backspace, CTRL, EditCommand::DeleteWordLeft),
            (KeyCode::Delete, CTRL, EditCommand::DeleteWordRight),
            (KeyCode::Enter, NONE, EditCommand::Newline),
            (KeyCode::Enter, SHIFT, EditCommand::Newline),
            (KeyCode::Tab, NONE, EditCommand::Indent),
            (KeyCode::Tab, SHIFT, EditCommand::Outdent),
            (KeyCode::Char('a'), CTRL, EditCommand::SelectAll),
            (KeyCode::Char('z'), CTRL, EditCommand::Undo),
            (KeyCode::Char('z'), CTRL_SHIFT, EditCommand::Redo),
            (KeyCode::Char('y'), CTRL, EditCommand::Redo),
            (KeyCode::Up, ALT, EditCommand::MoveLines { down: false }),
            (KeyCode::Down, ALT, EditCommand::MoveLines { down: true }),
            (
                KeyCode::Up,
                SHIFT_ALT,
                EditCommand::CopyLines { down: false },
            ),
            (
                KeyCode::Down,
                SHIFT_ALT,
                EditCommand::CopyLines { down: true },
            ),
            (KeyCode::Char('k'), CTRL_SHIFT, EditCommand::DeleteLines),
            (KeyCode::Char('/'), CTRL, EditCommand::ToggleLineComment),
            (KeyCode::Char('l'), CTRL, EditCommand::ExpandLineSelection),
            (
                KeyCode::Enter,
                CTRL,
                EditCommand::InsertLine { above: false },
            ),
            (
                KeyCode::Enter,
                CTRL_SHIFT,
                EditCommand::InsertLine { above: true },
            ),
            (
                KeyCode::Char('a'),
                CTRL_SHIFT,
                EditCommand::ToggleBlockComment,
            ),
            (KeyCode::Char('u'), CTRL, EditCommand::CursorUndo),
            (KeyCode::Char(']'), CTRL, EditCommand::IndentLines),
            (KeyCode::Char('['), CTRL, EditCommand::Outdent),
        ];
        for (key, mods, command) in edits {
            map.bind(key, mods, KeyAction::Edit(command));
        }
        map.bind(KeyCode::Char('s'), CTRL, KeyAction::Save);
        map.bind(KeyCode::Char('f'), CTRL, KeyAction::Find);
        map.bind(KeyCode::Char('h'), CTRL, KeyAction::Replace);
        map.bind(KeyCode::Function(3), NONE, KeyAction::FindNext);
        map.bind(KeyCode::Up, CTRL, KeyAction::ScrollLine { down: false });
        map.bind(KeyCode::Down, CTRL, KeyAction::ScrollLine { down: true });
        map.bind(KeyCode::Function(3), SHIFT, KeyAction::FindPrevious);
        map.bind(KeyCode::Char('c'), CTRL, KeyAction::Copy);
        map.bind(KeyCode::Char('x'), CTRL, KeyAction::Cut);
        map.bind(KeyCode::Char('v'), CTRL, KeyAction::Paste);
        map.bind(KeyCode::Escape, NONE, KeyAction::Escape);
        // Multiple cursors (US7).
        map.bind(
            KeyCode::Char('d'),
            CTRL,
            KeyAction::Edit(EditCommand::AddNextMatch),
        );
        map.bind(
            KeyCode::Char('l'),
            CTRL_SHIFT,
            KeyAction::Edit(EditCommand::SelectAllMatches),
        );
        map.bind(
            KeyCode::Up,
            CTRL_ALT,
            KeyAction::Edit(EditCommand::AddCaretVertical { down: false }),
        );
        map.bind(
            KeyCode::Down,
            CTRL_ALT,
            KeyAction::Edit(EditCommand::AddCaretVertical { down: true }),
        );
        map.bind(
            KeyCode::Char('i'),
            SHIFT_ALT,
            KeyAction::Edit(EditCommand::AddCaretsToLineEnds),
        );
        // VS Code's "Change All Occurrences": the same selection as
        // Ctrl+Shift+L.
        map.bind(
            KeyCode::Function(2),
            CTRL,
            KeyAction::Edit(EditCommand::SelectAllMatches),
        );
        // A host delivers Shift+\ as `|` and Shift+[ as `{` (logical keys);
        // both spellings are bound so either kind of host reaches them.
        for c in ['\\', '|'] {
            map.bind(
                KeyCode::Char(c),
                CTRL_SHIFT,
                KeyAction::Edit(EditCommand::JumpToBracket),
            );
        }
        for c in ['[', '{'] {
            map.bind(
                KeyCode::Char(c),
                CTRL_SHIFT,
                KeyAction::Fold(FoldAction::Fold),
            );
        }
        for c in [']', '}'] {
            map.bind(
                KeyCode::Char(c),
                CTRL_SHIFT,
                KeyAction::Fold(FoldAction::Unfold),
            );
        }
        let k = Pending {
            key: KeyCode::Char('k'),
            mods: CTRL,
        };
        map.bind_after(
            k,
            KeyCode::Char('d'),
            CTRL,
            KeyAction::Edit(EditCommand::SkipToNextMatch),
        );
        // VS Code's fold-all is Ctrl+K Ctrl+0. Ctrl+K then a bare 0 is bound
        // too, for a host whose Ctrl+0 (a text-size reset) never reaches the
        // editor.
        map.bind_after(
            k,
            KeyCode::Char('0'),
            NONE,
            KeyAction::Fold(FoldAction::FoldAll),
        );
        map.bind_after(
            k,
            KeyCode::Char('0'),
            CTRL,
            KeyAction::Fold(FoldAction::FoldAll),
        );
        map.bind_after(
            k,
            KeyCode::Char('j'),
            CTRL,
            KeyAction::Fold(FoldAction::UnfoldAll),
        );
        map
    }

    fn bind_after(&mut self, first: Pending, key: KeyCode, mods: Mods, action: KeyAction) {
        self.sequences
            .retain(|(p, k, m, _)| !(*p == first && *k == key && *m == mods));
        self.sequences.push((first, key, mods, action));
    }

    /// What `key` with exactly `modifiers` means after `pending` (the first
    /// key of a two-key chord, or `None`).
    #[must_use]
    pub fn resolve(
        &self,
        pending: Option<Pending>,
        key: KeyCode,
        modifiers: Modifiers,
    ) -> Lookup<'_> {
        let mods = Mods::from(modifiers);
        let key = normal(key);
        if let Some(first) = pending {
            return self
                .sequences
                .iter()
                .find(|(p, k, m, _)| *p == first && *k == key && *m == mods)
                .map_or(Lookup::Unbound, |(_, _, _, a)| Lookup::Action(a));
        }
        if self
            .sequences
            .iter()
            .any(|(p, ..)| p.key == key && p.mods == mods)
        {
            return Lookup::Prefix(Pending { key, mods });
        }
        self.lookup(key, modifiers)
            .map_or(Lookup::Unbound, Lookup::Action)
    }

    /// Every binding, single keys and then two-key chords, as
    /// `(first key, key, modifiers, action)`: for a menu or a palette that
    /// shows chords, and for a host that keeps its own rebindable chord
    /// table and seeds it from here, so this table stays the one source of
    /// the defaults.
    pub fn bindings(
        &self,
    ) -> impl Iterator<Item = (Option<(KeyCode, Modifiers)>, KeyCode, Modifiers, &KeyAction)> {
        let single = self
            .entries
            .iter()
            .map(|(k, m, a)| (None, *k, m.modifiers(), a));
        let double = self
            .sequences
            .iter()
            .map(|(p, k, m, a)| (Some((p.key, p.mods.modifiers())), *k, m.modifiers(), a));
        single.chain(double)
    }

    fn bind(&mut self, key: KeyCode, mods: Mods, action: KeyAction) {
        self.entries.retain(|(k, m, _)| !(*k == key && *m == mods));
        self.entries.push((key, mods, action));
    }

    /// The action bound to `key` with exactly `modifiers`.
    #[must_use]
    pub fn lookup(&self, key: KeyCode, modifiers: Modifiers) -> Option<&KeyAction> {
        let mods = Mods::from(modifiers);
        let key = normal(key);
        self.entries
            .iter()
            .find(|(k, m, _)| *k == key && *m == mods)
            .map(|(_, _, a)| a)
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyAction, Keymap};
    use crate::edit::command::{EditCommand, Motion};
    use crate::input::{KeyCode, Modifiers};

    /// Every binding read back through [`Keymap::bindings`] looks up to
    /// itself: the iterator is the table, not a copy of it.
    #[test]
    fn bindings_are_the_table() {
        let map = Keymap::vs_code();
        let mut count = 0;
        for (first, key, modifiers, action) in map.bindings() {
            let pending = first.map(|(k, m)| match map.resolve(None, k, m) {
                super::Lookup::Prefix(pending) => pending,
                other => panic!("{k:?} {m:?} starts no chord: {other:?}"),
            });
            assert_eq!(
                map.resolve(pending, key, modifiers),
                super::Lookup::Action(action),
                "{first:?} {key:?} {modifiers:?}"
            );
            count += 1;
        }
        assert!(count > 40, "the VS Code table has its rows: {count}");
    }

    #[test]
    fn the_vs_code_table_maps_the_spec_chords() {
        let map = Keymap::vs_code();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let ctrl_shift = Modifiers {
            shift: true,
            ..ctrl
        };
        assert_eq!(
            map.lookup(KeyCode::Right, ctrl_shift),
            Some(&KeyAction::Edit(EditCommand::Move {
                motion: Motion::WordRight,
                extend: true
            }))
        );
        assert_eq!(map.lookup(KeyCode::Char('S'), ctrl), Some(&KeyAction::Save));
        assert_eq!(
            map.lookup(KeyCode::Char('z'), ctrl_shift),
            Some(&KeyAction::Edit(EditCommand::Redo))
        );
        assert_eq!(map.lookup(KeyCode::Char('q'), ctrl), None);
        assert_eq!(
            map.lookup(KeyCode::Tab, Modifiers::NONE),
            Some(&KeyAction::Edit(EditCommand::Indent))
        );
        // The multi-cursor chords (US7).
        let shift_alt = Modifiers {
            shift: true,
            alt: true,
            ..Modifiers::NONE
        };
        let ctrl_alt = Modifiers { alt: true, ..ctrl };
        for (key, modifiers, command) in [
            (
                KeyCode::Up,
                ctrl_alt,
                EditCommand::AddCaretVertical { down: false },
            ),
            (
                KeyCode::Down,
                ctrl_alt,
                EditCommand::AddCaretVertical { down: true },
            ),
            (KeyCode::Char('d'), ctrl, EditCommand::AddNextMatch),
            (
                KeyCode::Char('l'),
                ctrl_shift,
                EditCommand::SelectAllMatches,
            ),
            (KeyCode::Function(2), ctrl, EditCommand::SelectAllMatches),
            (
                KeyCode::Char('i'),
                shift_alt,
                EditCommand::AddCaretsToLineEnds,
            ),
            (
                KeyCode::Char('I'),
                shift_alt,
                EditCommand::AddCaretsToLineEnds,
            ),
        ] {
            assert_eq!(
                map.lookup(key, modifiers),
                Some(&KeyAction::Edit(command.clone())),
                "{key:?} {modifiers:?}"
            );
        }
        assert_eq!(
            map.lookup(KeyCode::Escape, Modifiers::NONE),
            Some(&KeyAction::Escape)
        );
    }

    #[test]
    fn two_key_chords_wait_for_their_second_key() {
        use super::{FoldAction, Lookup};
        let map = Keymap::vs_code();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let Lookup::Prefix(k) = map.resolve(None, KeyCode::Char('k'), ctrl) else {
            panic!("Ctrl+K starts a chord");
        };
        assert_eq!(
            map.resolve(Some(k), KeyCode::Char('d'), ctrl),
            Lookup::Action(&KeyAction::Edit(EditCommand::SkipToNextMatch))
        );
        assert_eq!(
            map.resolve(Some(k), KeyCode::Char('0'), Modifiers::NONE),
            Lookup::Action(&KeyAction::Fold(FoldAction::FoldAll))
        );
        assert_eq!(
            map.resolve(Some(k), KeyCode::Char('q'), ctrl),
            Lookup::Unbound
        );
        assert_eq!(
            map.resolve(None, KeyCode::Char('d'), ctrl),
            Lookup::Action(&KeyAction::Edit(EditCommand::AddNextMatch))
        );
        let ctrl_shift = Modifiers {
            shift: true,
            ..ctrl
        };
        assert_eq!(
            map.resolve(None, KeyCode::Char('|'), ctrl_shift),
            Lookup::Action(&KeyAction::Edit(EditCommand::JumpToBracket))
        );
        assert_eq!(
            map.resolve(None, KeyCode::Char('{'), ctrl_shift),
            Lookup::Action(&KeyAction::Fold(FoldAction::Fold))
        );
    }
}
