//! A code view's decorations: what a caller lays over the text of each
//! visible row besides its colours (spec 006).
//!
//! # The shape of the layer
//!
//! ```text
//!   Decorations (per document, owned by the application)
//!   ├── layers, one per producer ("find", "git", "lsp", ...)
//!   │   ├── ranges  (byte range, RangeKind)   → TextMarks on the row's text
//!   │   └── lines   (line, GutterMark)        → shapes in the gutter
//!   └── edited(records)                       → every layer follows the text
//!
//!   CodeLine (per visible row, built from the above)
//!   ├── carets, marks (TextMark)              → painted around the glyphs
//!   ├── gutter (GutterMark), fold (FoldMark)  → drawn as a canvas per lane
//!   └── band (RowBand)                        → the whole row's ground
//! ```
//!
//! Producers write their own layer and never see each other's; a row asks
//! [`Decorations::ranges_in`] for the bytes it shows and gets every layer's
//! marks at once. Each kind maps to a shape first and a token second
//! ([`RangeKind::marks`], [`gutter_list`]), so two marks that mean different
//! things differ by shape, never by hue alone (U-05).
//!
//! Only visible rows are built: the cost of a frame is the rows on screen,
//! whatever the size of the file. A query is a binary search over sorted
//! ranges. The overview ruler ([`overview_ruler`]) buckets marks by pixel
//! row, so a file with a hundred thousand find matches draws at most three
//! lanes of one rect per pixel row.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use crate::draw::{ColorRef, Command, Corners, DrawList, Paint, PathVerb, Stroke, Width};
use crate::edit::EditRecord;
use crate::geom::{Point, Rect, Size};
use crate::token::TokenName;
use crate::tree::{MarkShape, TextMark};

/// What a decorated byte range means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RangeKind {
    /// A find match.
    FindMatch,
    /// The find match the bar points at.
    FindCurrent,
    /// One bracket of the pair at the caret.
    BracketPair,
    /// Another occurrence of the word under the caret.
    WordHighlight,
    /// A diagnostic: an error.
    Error,
    /// A diagnostic: a warning.
    Warning,
    /// A diagnostic: information.
    Info,
    /// A diagnostic: a hint.
    Hint,
    /// A name that goes somewhere when pressed (Ctrl held over a symbol
    /// with a definition): a solid line under the glyphs, as a link.
    Link,
}

/// Find matches: a band one layer step off the ground.
const FIND_BAND: &str = "layer-active";
/// The current match's band: the selection's own ground.
const FIND_CURRENT_BAND: &str = "layer-selected-hover";
/// The current match's frame and the bracket frame: a 3:1 non-text mark.
const FRAME_INK: &str = "border-strong";
/// The word highlight: the softest band.
const WORD_BAND: &str = "layer-hover";

/// The overview ruler's window: the rows on screen, at rest. It is the
/// view's scrollbar thumb when a minimap stands beside the rows, so it
/// paints a tone a reader finds without hunting, as VS Code's resting
/// scrollbar slider does (about eleven L* over the ground), not the faint
/// hover step. The ruler's marks paint over it.
pub const RULER_WINDOW_INK: &str = "layer-selected-hover";
/// The selection's ruler mark: a [`Tick::Band`] in the border tone, a step
/// over the window and well under the text tones, as VS Code's selection
/// mark is faint. A find match on the same rows paints over it.
pub const RULER_SELECTION_INK: &str = "border.subtle";
/// Diagnostic inks.
const ERROR_INK: &str = "support-error";
const WARNING_INK: &str = "support-warning";
const INFO_INK: &str = "accent.primary";
const HINT_INK: &str = "text.muted";
/// A link's line: the accent, a 3:1 non-text mark.
const LINK_INK: &str = "accent.primary";

fn tok(name: &str) -> TokenName {
    TokenName::new(name).expect("a constant token name")
}

impl RangeKind {
    /// The marks this kind draws over `range` (offsets in the row's drawn
    /// text). Find matches are bands; the current one is a band in a
    /// frame; a bracket is a frame; diagnostics are four different lines
    /// under the glyphs.
    #[must_use]
    pub fn marks(self, range: Range<usize>) -> Vec<TextMark> {
        let one = |shape, token: &str| vec![TextMark::new(range.clone(), shape, tok(token))];
        match self {
            Self::FindMatch => one(MarkShape::Band, FIND_BAND),
            Self::FindCurrent => vec![
                TextMark::new(range.clone(), MarkShape::Band, tok(FIND_CURRENT_BAND)),
                TextMark::new(range.clone(), MarkShape::Frame, tok(FRAME_INK)),
            ],
            Self::BracketPair => one(MarkShape::Frame, FRAME_INK),
            Self::WordHighlight => one(MarkShape::Band, WORD_BAND),
            Self::Error => one(MarkShape::Squiggle, ERROR_INK),
            Self::Warning => one(MarkShape::Dashed, WARNING_INK),
            Self::Info => one(MarkShape::Dotted, INFO_INK),
            Self::Link => one(MarkShape::Rule, LINK_INK),
            Self::Hint => {
                // VS Code draws a hint as three dots under its first
                // characters, not the whole range.
                let end = range.end.min(range.start + 3).max(range.start);
                vec![TextMark::new(
                    range.start..end,
                    MarkShape::Dotted,
                    tok(HINT_INK),
                )]
            }
        }
    }

    /// The overview-ruler lane this kind's marks go in.
    #[must_use]
    pub fn lane(self) -> Option<Lane> {
        match self {
            Self::FindMatch | Self::FindCurrent | Self::WordHighlight => Some(Lane::Centre),
            Self::Error | Self::Warning | Self::Info => Some(Lane::Right),
            Self::BracketPair | Self::Hint | Self::Link => None,
        }
    }

    /// The ruler shape: kinds that share a lane differ by shape, not only
    /// by ink.
    fn tick(self) -> Tick {
        match self {
            Self::Error => Tick::Full,
            Self::FindMatch | Self::FindCurrent | Self::WordHighlight | Self::Warning => Tick::Half,
            Self::Info | Self::Hint | Self::BracketPair | Self::Link => Tick::Wedge,
        }
    }

    fn ruler_ink(self) -> &'static str {
        match self {
            Self::FindMatch | Self::FindCurrent => FRAME_INK,
            Self::WordHighlight => "border-subtle-01",
            Self::Error => ERROR_INK,
            Self::Warning => WARNING_INK,
            Self::Info | Self::Hint => INFO_INK,
            Self::BracketPair => FRAME_INK,
            Self::Link => LINK_INK,
        }
    }
}

/// A mark in the gutter of one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GutterMark {
    /// Lines added since the base text: a solid bar.
    Added,
    /// Lines changed since the base text: a hatched bar.
    Modified,
    /// Lines removed just above this one: a wedge on the top edge.
    DeletedAbove,
    /// Lines removed just below this one (the end of the file): a wedge
    /// on the bottom edge.
    DeletedBelow,
    /// An error on the line: a filled diamond.
    Error,
    /// A warning on the line: a filled triangle.
    Warning,
    /// Information on the line: a ring.
    Info,
    /// A breakpoint: a filled disc.
    Breakpoint,
    /// Where a breakpoint would go: a faint disc.
    BreakpointReady,
    /// Fixes exist for the line: a bulb on a short base. It takes the
    /// glyph lane from the line's severity glyph, as the reference editor's
    /// bulb does; the squiggle keeps the severity in the text.
    Lightbulb,
    /// A preferred fix exists: the bulb with a four-point spark at its
    /// upper right, a shape apart from [`Self::Lightbulb`] without its hue.
    LightbulbAutofix,
}

impl GutterMark {
    /// Whether the mark sits in the glyph lane (left of the numbers) rather
    /// than the change lane (right of them).
    #[must_use]
    pub fn in_glyph_lane(self) -> bool {
        matches!(
            self,
            Self::Error
                | Self::Warning
                | Self::Info
                | Self::Breakpoint
                | Self::BreakpointReady
                | Self::Lightbulb
                | Self::LightbulbAutofix
        )
    }

    /// The overview-ruler lane.
    #[must_use]
    pub fn lane(self) -> Option<Lane> {
        match self {
            Self::Added | Self::Modified | Self::DeletedAbove | Self::DeletedBelow => {
                Some(Lane::Left)
            }
            Self::Error | Self::Warning | Self::Info => Some(Lane::Right),
            Self::Breakpoint | Self::BreakpointReady | Self::Lightbulb | Self::LightbulbAutofix => {
                None
            }
        }
    }

    /// The ruler shape, as [`RangeKind`] has one.
    fn tick(self) -> Tick {
        match self {
            Self::Added
            | Self::Error
            | Self::Breakpoint
            | Self::BreakpointReady
            | Self::Lightbulb
            | Self::LightbulbAutofix => Tick::Full,
            Self::Modified | Self::Warning => Tick::Half,
            Self::DeletedAbove | Self::DeletedBelow | Self::Info => Tick::Wedge,
        }
    }

    fn ink(self) -> &'static str {
        match self {
            Self::Added => ADDED_INK,
            Self::Modified => MODIFIED_INK,
            Self::DeletedAbove | Self::DeletedBelow => DELETED_INK,
            Self::Error | Self::Breakpoint | Self::BreakpointReady => ERROR_INK,
            Self::Warning => WARNING_INK,
            Self::Info => INFO_INK,
            Self::Lightbulb => BULB_INK,
            Self::LightbulbAutofix => AUTOFIX_INK,
        }
    }
}

/// The bulb: the warning hue, as the reference editor's bulb is yellow.
const BULB_INK: &str = "support-warning";
/// The preferred-fix bulb: the accent, as the reference editor's is blue;
/// the spark is the channel that holds the meaning.
const AUTOFIX_INK: &str = "accent.primary";
const ADDED_INK: &str = "syntax.diff.plus";
const MODIFIED_INK: &str = "accent.primary";
const DELETED_INK: &str = "syntax.diff.minus";
const CHEVRON_INK: &str = "text.muted";

/// A fold chevron in the gutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FoldMark {
    /// The line starts a region that can fold: a chevron pointing down.
    Open,
    /// The region is folded: a chevron pointing right, and a "…" pill after
    /// the line's text.
    Closed,
}

/// A whole row's ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowBand {
    /// The caret's line.
    Current,
    /// A line shown as added (an inline hunk).
    Added,
    /// A line shown as removed (an inline hunk's old side).
    Removed,
}

impl RowBand {
    /// The band's token. The diff pair rests on lightness
    /// (`token::syntax::DIFF_BANDS`); the `+` and `-` the rows carry are the
    /// channel that holds the meaning.
    #[must_use]
    pub fn token(self) -> &'static str {
        match self {
            Self::Current => "layer-selected",
            Self::Added => "diff.plus",
            Self::Removed => "diff.minus",
        }
    }
}

/// An overview-ruler lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Version-control changes.
    Left,
    /// Find matches, the selection, word highlights.
    Centre,
    /// Diagnostics.
    Right,
}

/// How a mark stands on the overview ruler. Two kinds that share a lane
/// (added and modified lines, an error and a warning, the selection and a
/// find match) never differ by ink alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tick {
    /// The lane's full width, under every other mark in the lane: the
    /// selection, in [`RULER_SELECTION_INK`]. A band is a ground, not a
    /// mark: a half-width find match on its rows stays whole over it, where
    /// a full mark that shares its pixel rows would hide it.
    Band,
    /// The lane's full width: added lines, errors.
    Full,
    /// Half the lane's width: modified lines, warnings, find matches.
    Half,
    /// A wedge pointing at the text, never shorter than it is wide:
    /// deleted lines, information.
    Wedge,
}

/// One mark on the overview ruler: visual rows `first..=last`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RulerMark {
    /// The first visual row.
    pub first: usize,
    /// The last visual row.
    pub last: usize,
    /// The lane.
    pub lane: Lane,
    /// The token it is drawn in.
    pub ink: &'static str,
    /// Its shape.
    pub tick: Tick,
}

/// One producer's decorations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    /// Byte ranges, sorted by start.
    ranges: Vec<(Range<usize>, RangeKind)>,
    /// The longest range, so a window query knows how far back to look.
    longest: usize,
    /// Gutter marks by 0-based line, sorted by line.
    lines: Vec<(usize, GutterMark)>,
}

impl Layer {
    /// A layer of `ranges` and `lines` (any order).
    #[must_use]
    pub fn new(
        mut ranges: Vec<(Range<usize>, RangeKind)>,
        mut lines: Vec<(usize, GutterMark)>,
    ) -> Self {
        ranges.sort_by_key(|(r, k)| (r.start, r.end, *k));
        lines.sort();
        let longest = ranges.iter().map(|(r, _)| r.len()).max().unwrap_or(0);
        Self {
            ranges,
            longest,
            lines,
        }
    }

    /// Whether the layer holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty() && self.lines.is_empty()
    }

    /// The ranges, sorted by start.
    #[must_use]
    pub fn ranges(&self) -> &[(Range<usize>, RangeKind)] {
        &self.ranges
    }

    /// The gutter marks, sorted by line.
    #[must_use]
    pub fn lines(&self) -> &[(usize, GutterMark)] {
        &self.lines
    }
}

/// Every producer's decorations for one document. See the module docs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decorations {
    layers: BTreeMap<&'static str, Layer>,
}

impl Decorations {
    /// Replace producer `owner`'s layer; an empty layer removes it.
    pub fn set(&mut self, owner: &'static str, layer: Layer) {
        if layer.is_empty() {
            self.layers.remove(owner);
        } else {
            self.layers.insert(owner, layer);
        }
    }

    /// Drop producer `owner`'s layer.
    pub fn clear(&mut self, owner: &'static str) {
        self.layers.remove(owner);
    }

    /// Producer `owner`'s layer.
    #[must_use]
    pub fn layer(&self, owner: &str) -> Option<&Layer> {
        self.layers.get(owner)
    }

    /// Every range of every layer that overlaps `window` (a caret-sized
    /// range touching the window counts), in layer order.
    pub fn ranges_in(
        &self,
        window: Range<usize>,
    ) -> impl Iterator<Item = (Range<usize>, RangeKind)> + '_ {
        self.layers.values().flat_map(move |layer| {
            let from = window.start.saturating_sub(layer.longest);
            let at = layer.ranges.partition_point(|(r, _)| r.start < from);
            let window = window.clone();
            layer.ranges[at..]
                .iter()
                .take_while(move |(r, _)| r.start <= window.end)
                .filter(move |(r, _)| overlaps(r, &window))
                .cloned()
        })
    }

    /// Every gutter mark on 0-based `line`, sorted.
    #[must_use]
    pub fn gutter_on(&self, line: usize) -> Vec<GutterMark> {
        let mut out: Vec<GutterMark> = self
            .layers
            .values()
            .flat_map(|layer| {
                let at = layer.lines.partition_point(|(l, _)| *l < line);
                layer.lines[at..]
                    .iter()
                    .take_while(move |(l, _)| *l == line)
                    .map(|(_, m)| *m)
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Follow applied edits so marks stay on their text until their
    /// producer answers again. A range that an edit swallows whole is
    /// dropped; one it cuts keeps what is left; a gutter mark on a line an
    /// edit removed is dropped.
    pub fn edited(&mut self, records: &[EditRecord]) {
        for layer in self.layers.values_mut() {
            for r in records {
                let delta = r.new_end_byte as isize - r.old_end_byte as isize;
                let map = |x: usize, end: bool| -> usize {
                    if x < r.start_byte || (x == r.start_byte && !end) {
                        x
                    } else if x >= r.old_end_byte {
                        x.wrapping_add_signed(delta)
                    } else if end {
                        r.new_end_byte.max(r.start_byte)
                    } else {
                        r.start_byte
                    }
                };
                layer.ranges.retain_mut(|(range, _)| {
                    let was_empty = range.start == range.end;
                    let swallowed =
                        !was_empty && range.start >= r.start_byte && range.end <= r.old_end_byte;
                    *range =
                        map(range.start, false)..map(range.end, true).max(map(range.start, false));
                    !swallowed
                });
                let (a, b, nb) = (r.start_point.0, r.old_end_point.0, r.new_end_point.0);
                let line_delta = nb as isize - b as isize;
                layer.lines.retain_mut(|(line, _)| {
                    if *line <= a {
                        true
                    } else if *line > b {
                        *line = line.wrapping_add_signed(line_delta);
                        true
                    } else {
                        false
                    }
                });
            }
            layer.ranges.sort_by_key(|(r, k)| (r.start, r.end, *k));
            layer.longest = layer.ranges.iter().map(|(r, _)| r.len()).max().unwrap_or(0);
        }
    }

    /// Every mark as an overview-ruler entry: `(first line, last line,
    /// lane, token)`. Ranges are given as lines through `line_of`.
    pub fn overview(&self, line_of: impl Fn(usize) -> usize) -> Vec<RulerMark> {
        let mut out = Vec::new();
        for layer in self.layers.values() {
            for (range, kind) in &layer.ranges {
                // A word highlight is too common to mark: every identifier
                // the caret rests on would paint the ruler.
                if *kind == RangeKind::WordHighlight {
                    continue;
                }
                if let Some(lane) = kind.lane() {
                    out.push(RulerMark {
                        first: line_of(range.start),
                        last: line_of(range.end),
                        lane,
                        ink: kind.ruler_ink(),
                        tick: kind.tick(),
                    });
                }
            }
            for (line, mark) in &layer.lines {
                if let Some(lane) = mark.lane() {
                    out.push(RulerMark {
                        first: *line,
                        last: *line,
                        lane,
                        ink: mark.ink(),
                        tick: mark.tick(),
                    });
                }
            }
        }
        out
    }
}

/// Whether decorated range `r` shows in `window`: a non-empty range
/// that shares a byte with it (or covers an empty window's position), or
/// an empty range inside it.
fn overlaps(r: &Range<usize>, window: &Range<usize>) -> bool {
    if r.is_empty() {
        r.start >= window.start && r.start <= window.end
    } else if window.is_empty() {
        r.start <= window.start && r.end > window.start
    } else {
        r.start < window.end && r.end > window.start
    }
}

/// The glyph lane's width: left of the line numbers.
pub const GLYPH_LANE: f32 = 16.0;
/// The change lane's width: right of the numbers, the change bar and the
/// fold chevron.
pub const CHANGE_LANE: f32 = 22.0;
/// The change bar's width.
const BAR_W: f32 = 3.0;
/// The change bar's left edge in the change lane.
const BAR_X: f32 = 2.0;

fn filled(token: &str) -> Paint {
    Paint::filled(ColorRef::Token(token.to_owned()))
}

fn stroked(token: &str, width: f32) -> Paint {
    Paint::stroked(Stroke {
        width: Width::Logical(width),
        color: ColorRef::Token(token.to_owned()),
    })
}

fn rect(x: f32, y: f32, w: f32, h: f32, paint: Paint) -> Command {
    Command::Rect {
        rect: Rect::new(x, y, w, h),
        radius: Corners::SQUARE,
        snap: true,
        paint,
    }
}

fn poly(points: &[(f32, f32)], paint: Paint, closed: bool) -> Command {
    let mut verbs = Vec::with_capacity(points.len());
    for (i, &(x, y)) in points.iter().enumerate() {
        let p = Point::new(x, y);
        verbs.push(if i == 0 {
            PathVerb::MoveTo(p)
        } else {
            PathVerb::LineTo(p)
        });
    }
    Command::Path {
        verbs,
        closed,
        paint,
    }
}

/// The glyph lane's picture for `marks` in a row `height` tall at `scale`.
/// One shape per mark, the most severe drawn last (on top).
#[must_use]
pub fn glyph_list(marks: &[GutterMark], height: f32, scale: f32) -> Arc<DrawList> {
    let s = scale;
    let (cx, cy) = (GLYPH_LANE * s / 2.0, height / 2.0);
    let r = 4.0 * s;
    let mut commands = Vec::new();
    let mut lane: Vec<GutterMark> = marks
        .iter()
        .copied()
        .filter(|m| m.in_glyph_lane())
        .collect();
    lane.sort_by_key(|m| std::cmp::Reverse(*m));
    let bulb = lane
        .iter()
        .any(|m| matches!(m, GutterMark::Lightbulb | GutterMark::LightbulbAutofix));
    if bulb {
        lane.retain(|m| {
            !matches!(
                m,
                GutterMark::Error | GutterMark::Warning | GutterMark::Info
            )
        });
    }
    for mark in lane {
        match mark {
            GutterMark::Error => commands.push(poly(
                &[(cx, cy - r), (cx + r, cy), (cx, cy + r), (cx - r, cy)],
                filled(mark.ink()),
                true,
            )),
            GutterMark::Warning => commands.push(poly(
                &[(cx, cy - r), (cx + r, cy + r * 0.8), (cx - r, cy + r * 0.8)],
                filled(mark.ink()),
                true,
            )),
            GutterMark::Info => commands.push(Command::Ellipse {
                center: Point::new(cx, cy),
                radii: Size::new(r - 0.75 * s, r - 0.75 * s),
                paint: stroked(mark.ink(), 1.5 * s),
            }),
            GutterMark::Breakpoint | GutterMark::BreakpointReady => {
                let ready = mark == GutterMark::BreakpointReady;
                if ready {
                    commands.push(Command::Push {
                        transform: None,
                        clip: None,
                        opacity: Some(0.4),
                    });
                }
                commands.push(Command::Ellipse {
                    center: Point::new(cx, cy),
                    radii: Size::new(r, r),
                    paint: filled(mark.ink()),
                });
                if ready {
                    commands.push(Command::Pop);
                }
            }
            GutterMark::Lightbulb | GutterMark::LightbulbAutofix => {
                let paint = || filled(mark.ink());
                // The glass: a disc above centre. The base: a short bar
                // under it with a gap, as a bulb's screw cap.
                let glass = r * 0.8;
                let gy = cy - r * 0.3;
                commands.push(Command::Ellipse {
                    center: Point::new(cx, gy),
                    radii: Size::new(glass, glass),
                    paint: paint(),
                });
                commands.push(rect(
                    cx - glass * 0.5,
                    gy + glass * 0.7,
                    glass,
                    glass * 0.55,
                    paint(),
                ));
                commands.push(rect(
                    cx - glass * 0.35,
                    gy + glass * 1.4,
                    glass * 0.7,
                    glass * 0.3,
                    paint(),
                ));
                if mark == GutterMark::LightbulbAutofix {
                    // A four-point spark at the upper right: two thin
                    // rhombi crossed, as a filled path must be convex.
                    let (sx, sy, a, b) = (cx + r * 1.05, cy - r * 1.05, r * 0.55, r * 0.16);
                    commands.push(poly(
                        &[(sx, sy - a), (sx + b, sy), (sx, sy + a), (sx - b, sy)],
                        paint(),
                        true,
                    ));
                    commands.push(poly(
                        &[(sx - a, sy), (sx, sy - b), (sx + a, sy), (sx, sy + b)],
                        paint(),
                        true,
                    ));
                }
            }
            _ => {}
        }
    }
    Arc::new(DrawList::new(commands).expect("a gutter glyph list is in budget"))
}

/// The change lane's picture: the change bar for `marks` and the chevron
/// for `fold`, in a row `height` tall at `scale`.
#[must_use]
pub fn change_list(
    marks: &[GutterMark],
    fold: Option<FoldMark>,
    height: f32,
    scale: f32,
) -> Arc<DrawList> {
    let s = scale;
    let (x, w) = (BAR_X * s, BAR_W * s);
    let mut commands = Vec::new();
    for mark in marks.iter().filter(|m| !m.in_glyph_lane()) {
        match mark {
            GutterMark::Added => commands.push(rect(x, 0.0, w, height, filled(mark.ink()))),
            GutterMark::Modified => {
                // Diagonal stripes inside the bar: a hatch, so the bar reads
                // apart from a solid one without its hue.
                commands.push(Command::Push {
                    transform: None,
                    clip: Some(Rect::new(x, 0.0, w, height)),
                    opacity: None,
                });
                let pitch = 4.0 * s;
                let mut y = -w;
                while y < height {
                    commands.push(poly(
                        &[
                            (x, y + w),
                            (x + w, y),
                            (x + w, y + pitch / 2.0),
                            (x, y + w + pitch / 2.0),
                        ],
                        filled(mark.ink()),
                        true,
                    ));
                    y += pitch;
                }
                commands.push(Command::Pop);
            }
            GutterMark::DeletedAbove => commands.push(poly(
                &[
                    (x - 1.0 * s, 0.0),
                    (x + 6.0 * s, 0.0),
                    (x - 1.0 * s, 5.0 * s),
                ],
                filled(mark.ink()),
                true,
            )),
            GutterMark::DeletedBelow => commands.push(poly(
                &[
                    (x - 1.0 * s, height),
                    (x - 1.0 * s, height - 5.0 * s),
                    (x + 6.0 * s, height),
                ],
                filled(mark.ink()),
                true,
            )),
            _ => {}
        }
    }
    if let Some(fold) = fold {
        let cx = (BAR_X + BAR_W + 9.0) * s;
        let cy = height / 2.0;
        let a = 3.0 * s;
        let points = match fold {
            FoldMark::Open => [
                (cx - a, cy - a / 2.0),
                (cx, cy + a / 2.0),
                (cx + a, cy - a / 2.0),
            ],
            FoldMark::Closed => [
                (cx - a / 2.0, cy - a),
                (cx + a / 2.0, cy),
                (cx - a / 2.0, cy + a),
            ],
        };
        commands.push(poly(&points, stroked(CHEVRON_INK, 1.5 * s), false));
    }
    Arc::new(DrawList::new(commands).expect("a gutter change list is in budget"))
}

/// The overview ruler: `marks` as `(first row, last row, lane, token)` over
/// `total_rows`, drawn in a strip `width` by `height`, with the view's
/// window (`(top row, rows shown)`) as a faint slider. Marks are bucketed
/// per pixel row and lane, so the list is at most three rects per pixel row
/// whatever the mark count.
#[must_use]
pub fn overview_ruler(
    marks: &[RulerMark],
    total_rows: usize,
    window: Option<(usize, usize)>,
    width: f32,
    height: f32,
) -> Arc<DrawList> {
    let mut commands = Vec::new();
    if height <= 0.0 || total_rows == 0 {
        return Arc::new(DrawList::default());
    }
    let per_row = height / total_rows as f32;
    if let Some((top, shown)) = window {
        let y = top as f32 * per_row;
        let h = (shown as f32 * per_row)
            .max(4.0)
            .min(height - y.min(height));
        commands.push(rect(0.0, y, width, h, filled(RULER_WINDOW_INK)));
    }
    let lane_w = width / 3.0;
    // Bucket: (lane, pixel row) -> the first mark's ink and shape there;
    // runs of the same pair on consecutive pixel rows merge into one shape.
    // Bands bucket apart and paint first, so a mark on their rows stays
    // whole over them.
    let rows = height.ceil() as usize + 1;
    let mut bands: [Vec<Option<(&'static str, Tick)>>; 3] =
        [vec![None; rows], vec![None; rows], vec![None; rows]];
    let mut grid: [Vec<Option<(&'static str, Tick)>>; 3] =
        [vec![None; rows], vec![None; rows], vec![None; rows]];
    for m in marks {
        let (first, last, lane) = (m.first, m.last, m.lane);
        let k = match lane {
            Lane::Left => 0,
            Lane::Centre => 1,
            Lane::Right => 2,
        };
        let y0 = (first as f32 * per_row).floor() as usize;
        let y1 = ((last as f32 + 1.0) * per_row).ceil().max(y0 as f32 + 2.0) as usize;
        let cells = if m.tick == Tick::Band {
            &mut bands[k]
        } else {
            &mut grid[k]
        };
        for cell in cells.iter_mut().take(y1.min(rows)).skip(y0.min(rows)) {
            // Diagnostics: the most severe wins (error over warning over
            // info); elsewhere the first mark stays.
            match cell {
                Some((t, _)) if k == 2 && *t != ERROR_INK && m.ink == ERROR_INK => {
                    *cell = Some((m.ink, m.tick));
                }
                Some(_) => {}
                None => *cell = Some((m.ink, m.tick)),
            }
        }
    }
    for (k, lane) in bands.iter().chain(grid.iter()).enumerate() {
        let k = k % 3;
        let x = k as f32 * lane_w;
        let mut y = 0;
        while y < lane.len() {
            let Some((token, tick)) = lane[y] else {
                y += 1;
                continue;
            };
            let start = y;
            while y < lane.len() && lane[y] == Some((token, tick)) {
                y += 1;
            }
            let top = start as f32;
            let h = ((y - start) as f32).min(height - top);
            let w = lane_w - 1.0;
            commands.push(match tick {
                Tick::Band | Tick::Full => rect(x + 0.5, top, w, h, filled(token)),
                Tick::Half => rect(x + 0.5, top, (w / 2.0).max(1.0), h, filled(token)),
                Tick::Wedge => {
                    // Point at the text (left); as tall as the lane is
                    // wide, so it reads as a wedge on a one-row mark.
                    let h = h.max(w + 2.0);
                    poly(
                        &[
                            (x + 0.5, top + h / 2.0),
                            (x + 0.5 + w, top),
                            (x + 0.5 + w, top + h),
                        ],
                        filled(token),
                        true,
                    )
                }
            });
            if commands.len() >= crate::draw::MAX_DRAW_COMMANDS - 1 {
                break;
            }
        }
    }
    commands.truncate(crate::draw::MAX_DRAW_COMMANDS);
    Arc::new(DrawList::new(commands).expect("the ruler is bucketed under budget"))
}

#[cfg(test)]
mod tests {
    use super::{
        Decorations, GutterMark, Lane, Layer, RangeKind, RulerMark, Tick, change_list, glyph_list,
        overview_ruler,
    };
    use crate::edit::{EditCommand, EditorConfig, EditorState};
    use crate::tree::MarkShape;

    #[test]
    fn every_kind_is_its_own_shape() {
        let shapes =
            |k: RangeKind| -> Vec<MarkShape> { k.marks(0..5).iter().map(|m| m.shape).collect() };
        assert_eq!(shapes(RangeKind::Error), vec![MarkShape::Squiggle]);
        assert_eq!(shapes(RangeKind::Warning), vec![MarkShape::Dashed]);
        assert_eq!(shapes(RangeKind::Info), vec![MarkShape::Dotted]);
        assert_eq!(shapes(RangeKind::BracketPair), vec![MarkShape::Frame]);
        assert_eq!(
            shapes(RangeKind::FindCurrent),
            vec![MarkShape::Band, MarkShape::Frame]
        );
        assert_eq!(RangeKind::Hint.marks(0..10)[0].range(), 0..3);
    }

    #[test]
    fn a_window_query_finds_every_layer_and_marks_follow_edits() {
        let mut d = Decorations::default();
        d.set(
            "find",
            Layer::new(
                vec![
                    (10..13, RangeKind::FindMatch),
                    (40..43, RangeKind::FindMatch),
                ],
                vec![],
            ),
        );
        d.set(
            "lsp",
            Layer::new(
                vec![(0..30, RangeKind::Error)],
                vec![(2, GutterMark::Error)],
            ),
        );
        let got: Vec<_> = d.ranges_in(12..20).collect();
        assert_eq!(
            got,
            vec![(10..13, RangeKind::FindMatch), (0..30, RangeKind::Error)]
        );
        let mut s = EditorState::new(&"x\n".repeat(30), EditorConfig::default());
        s.apply(
            EditCommand::PlaceCaret {
                at: 0,
                extend: false,
            },
            0,
        );
        s.apply(EditCommand::Insert("ab\n".into()), 0);
        d.edited(&s.take_records());
        assert_eq!(d.layer("find").expect("find").ranges()[0].0, 13..16);
        assert_eq!(d.gutter_on(3), vec![GutterMark::Error]);
    }

    /// The window paints first, under the marks, in the resting ink, at
    /// the rows on screen: rows 10..50 of 100 on a 200-unit ruler.
    #[test]
    fn the_ruler_window_rests_in_its_own_ink_under_the_marks() {
        let marks = [RulerMark {
            first: 20,
            last: 20,
            lane: Lane::Centre,
            ink: "text.primary",
            tick: Tick::Half,
        }];
        let list = overview_ruler(&marks, 100, Some((10, 40)), 12.0, 200.0);
        let Some(crate::draw::Command::Rect { rect, paint, .. }) = list.commands().first() else {
            panic!("the window first");
        };
        assert_eq!(*rect, crate::geom::Rect::new(0.0, 20.0, 12.0, 80.0));
        assert_eq!(*paint, super::filled(super::RULER_WINDOW_INK));
        assert_ne!(
            super::RULER_WINDOW_INK,
            "layer-hover",
            "not the faint hover step"
        );
        assert!(list.len() > 1, "the mark paints over it");
    }

    /// A band paints under the marks of its lane, whatever order they come
    /// in: a find match on a selected row stays whole, half the lane wide,
    /// over the band's full width.
    #[test]
    fn a_band_paints_under_the_marks_on_its_rows() {
        let band = RulerMark {
            first: 10,
            last: 30,
            lane: Lane::Centre,
            ink: super::RULER_SELECTION_INK,
            tick: Tick::Band,
        };
        let find = RulerMark {
            first: 20,
            last: 20,
            lane: Lane::Centre,
            ink: "border-strong",
            tick: Tick::Half,
        };
        let list = overview_ruler(&[band, find], 100, None, 12.0, 200.0);
        let rects: Vec<(crate::geom::Rect, crate::draw::Paint)> = list
            .commands()
            .iter()
            .filter_map(|c| match c {
                crate::draw::Command::Rect { rect, paint, .. } => Some((*rect, paint.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 2, "{rects:?}");
        assert_eq!(rects[0].1, super::filled(super::RULER_SELECTION_INK));
        assert_eq!(rects[1].1, super::filled("border-strong"));
        assert!(rects[1].0.w < rects[0].0.w, "the match is narrower");
        assert!(
            rects[1].0.y >= rects[0].0.y && rects[1].0.y < rects[0].0.y + rects[0].0.h,
            "the match sits on the band's rows"
        );
        assert_ne!(
            super::RULER_SELECTION_INK,
            "text.primary",
            "the selection mark is faint"
        );
    }

    #[test]
    fn the_ruler_buckets_a_huge_mark_count_under_budget() {
        let marks: Vec<_> = (0..100_000)
            .map(|i| RulerMark {
                first: i,
                last: i,
                lane: Lane::Centre,
                ink: "border-strong",
                tick: Tick::Half,
            })
            .collect();
        let list = overview_ruler(&marks, 100_000, Some((10, 40)), 12.0, 500.0);
        assert!(list.len() < 600, "{}", list.len());
    }

    #[test]
    fn kinds_that_share_a_ruler_lane_differ_by_shape() {
        let one = |mark: GutterMark| {
            let marks = [RulerMark {
                first: 50,
                last: 50,
                lane: mark.lane().expect("on the ruler"),
                ink: "text.primary",
                tick: mark.tick(),
            }];
            overview_ruler(&marks, 100, None, 12.0, 200.0)
                .commands()
                .to_vec()
        };
        // The same ink, so only the shape tells them apart.
        let (added, modified, deleted) = (
            one(GutterMark::Added),
            one(GutterMark::Modified),
            one(GutterMark::DeletedAbove),
        );
        assert_ne!(added, modified);
        assert_ne!(added, deleted);
        assert_ne!(modified, deleted);
        assert_ne!(one(GutterMark::Error), one(GutterMark::Warning));
    }

    #[test]
    fn the_three_change_marks_draw_differently() {
        let one = |m| change_list(&[m], None, 20.0, 1.0);
        let added = one(GutterMark::Added);
        let modified = one(GutterMark::Modified);
        let deleted = one(GutterMark::DeletedAbove);
        assert_eq!(added.len(), 1);
        assert!(modified.len() > 3, "a hatch is several stripes");
        assert_ne!(added.commands(), deleted.commands());
    }

    /// The bulb takes the glyph lane from a severity glyph on its line; the
    /// preferred-fix bulb adds its spark, a shape the plain bulb lacks; and
    /// neither marks the overview ruler.
    #[test]
    fn the_bulb_takes_the_lane_and_the_spark_sets_the_autofix_apart() {
        let one = |marks: &[GutterMark]| glyph_list(marks, 20.0, 1.0).commands().to_vec();
        let bulb = one(&[GutterMark::Lightbulb]);
        assert_eq!(one(&[GutterMark::Error, GutterMark::Lightbulb]), bulb);
        let autofix = one(&[GutterMark::Warning, GutterMark::LightbulbAutofix]);
        assert_eq!(
            autofix.len(),
            bulb.len() + 2,
            "the spark is two more shapes"
        );
        assert!(GutterMark::Lightbulb.in_glyph_lane());
        assert_eq!(GutterMark::LightbulbAutofix.lane(), None);
    }
}
