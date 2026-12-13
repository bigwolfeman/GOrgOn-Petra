//! The editor's commands: a closed set (spec 006 FR-005).
//!
//! Keys never reach [`super::EditorState`]; a keymap
//! ([`super::keymap`]) turns a key into an [`EditCommand`], and a pointer
//! handler turns a press into one. A modal profile later is another table in
//! front of the same commands.

/// Where a caret move goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Motion {
    /// One char left.
    Left,
    /// One char right.
    Right,
    /// Start of the word to the left.
    WordLeft,
    /// End of the word to the right.
    WordRight,
    /// One line up, keeping the drawn column.
    Up,
    /// One line down, keeping the drawn column.
    Down,
    /// Smart Home: first non-blank, then column 0.
    LineStart,
    /// End of the line.
    LineEnd,
    /// Start of the text.
    DocStart,
    /// End of the text.
    DocEnd,
    /// One page up ([`super::EditorState::set_page_lines`]).
    PageUp,
    /// One page down.
    PageDown,
}

/// One editor command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditCommand {
    /// Move every caret; `extend` keeps the anchors.
    Move {
        /// Where.
        motion: Motion,
        /// Shift held.
        extend: bool,
    },
    /// Select the whole text.
    SelectAll,
    /// Back to the primary selection alone (Escape).
    SingleSelection,
    /// Type text at every selection.
    Insert(String),
    /// Enter, with auto-indent.
    Newline,
    /// Delete the selection, or the char before each caret.
    Backspace,
    /// Delete the selection, or the char after each caret.
    Delete,
    /// Delete to the start of the word on the left.
    DeleteWordLeft,
    /// Delete to the end of the word on the right.
    DeleteWordRight,
    /// Tab: indent selected lines, or insert indentation at the caret.
    Indent,
    /// Shift+Tab: outdent the selected lines.
    Outdent,
    /// Indent every line the selections touch, with or without a selection
    /// (Ctrl+]).
    IndentLines,
    /// Move the selected lines one line down (`true`) or up (Alt+Down,
    /// Alt+Up).
    MoveLines {
        /// Down, or up.
        down: bool,
    },
    /// Copy the selected lines below (`true`, the selection follows the
    /// copy) or above (Shift+Alt+Down, Shift+Alt+Up).
    CopyLines {
        /// Below, or above.
        down: bool,
    },
    /// Delete the selected lines (Ctrl+Shift+K).
    DeleteLines,
    /// Comment the selected lines out with the language's line comment, or
    /// uncomment them when every non-blank one is commented (Ctrl+/).
    ToggleLineComment,
    /// Undo one group.
    Undo,
    /// Redo one group.
    Redo,
    /// Copy the selections (whole lines when nothing is selected).
    Copy,
    /// Cut the selections (whole lines when nothing is selected).
    Cut,
    /// Paste text from the clipboard.
    Paste(String),
    /// A primary press at byte `at`: a caret there, or the selection
    /// extended to it with Shift.
    PlaceCaret {
        /// Where.
        at: usize,
        /// Shift held.
        extend: bool,
    },
    /// A double press: the word at `at`.
    SelectWord {
        /// Where.
        at: usize,
    },
    /// A triple press: the line at `at`, with its line end.
    SelectLine {
        /// Where.
        at: usize,
    },
    /// A drag with the button down: the primary's caret to `at`.
    DragTo {
        /// Where.
        at: usize,
    },
    /// Replace every selection with its own text (find and replace). Kept
    /// here so a replace is one transaction and one undo group.
    ReplaceRanges {
        /// Byte ranges and their replacements, non-overlapping.
        edits: Vec<(std::ops::Range<usize>, String)>,
    },
    /// Select these ranges (find results).
    Select {
        /// The ranges, the last one primary.
        ranges: Vec<std::ops::Range<usize>>,
    },
    /// Select the word at a lone caret, else add the next occurrence of the
    /// primary's text as a new selection (Ctrl+D).
    AddNextMatch,
    /// Move the primary to the next occurrence instead (Ctrl+K Ctrl+D).
    SkipToNextMatch,
    /// Select every occurrence of the primary's text (Ctrl+Shift+L).
    SelectAllMatches,
    /// Add a caret one row above the topmost caret, or below the
    /// bottommost (Ctrl+Alt+Up, Ctrl+Alt+Down).
    AddCaretVertical {
        /// Below, or above.
        down: bool,
    },
    /// A caret at the end of every line each selection spans, and on its
    /// last line at the selection's end (Shift+Alt+I).
    AddCaretsToLineEnds,
    /// Add a caret at `at`, or drop the selection holding it (Alt+click).
    ToggleCaret {
        /// Where.
        at: usize,
    },
    /// One selection per line over the same drawn columns, from
    /// `(line, cells)` to `(line, cells)` (column select).
    ColumnSelect {
        /// Where the drag started.
        from: (usize, usize),
        /// Where it is now.
        to: (usize, usize),
    },
    /// Jump each caret to the partner of the bracket beside it, or to the
    /// closer of the pair around it (Ctrl+Shift+\\).
    JumpToBracket,
    /// Fold these regions.
    Fold {
        /// Header and last hidden line of each.
        folds: Vec<super::rows::Fold>,
    },
    /// Open the folds headed at `line`, or hiding it.
    Unfold {
        /// The 0-based line.
        line: usize,
    },
    /// Open every fold.
    UnfoldAll,
    /// Grow each selection to its whole lines, or by the next line when it
    /// already is whole lines (Ctrl+L).
    ExpandLineSelection,
    /// A new line below each caret's line (Ctrl+Enter), or above it
    /// (Ctrl+Shift+Enter), indented as that line is.
    InsertLine {
        /// Above, or below.
        above: bool,
    },
    /// Change the case of each selection, or of the word at a bare caret.
    TransformCase(CaseTransform),
    /// Sort the selected lines by their text.
    SortLines {
        /// Z to A, or A to Z.
        descending: bool,
    },
    /// Join the selected lines, or a line and the next, with one space.
    JoinLines,
    /// Wrap each selection in the language's block comment, or unwrap it
    /// (Ctrl+Shift+A).
    ToggleBlockComment,
    /// Put the carets back where they were before the last caret move
    /// (Ctrl+U).
    CursorUndo,
}

/// The case [`EditCommand::TransformCase`] changes text to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaseTransform {
    /// All upper case.
    Upper,
    /// All lower case.
    Lower,
    /// The first letter of each word upper case, the rest lower.
    Title,
}
