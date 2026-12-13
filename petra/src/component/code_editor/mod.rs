//! A code view's rows: gutter, text, colour runs, carets and decorations
//! (spec 006, and spec 016's read-only viewer).
//!
//! The view is a scroll on both axes over a virtualized [`NodeKind::Collection`]
//! of **visual rows**. A row is one line, or one wrap segment of a long line
//! ([`crate::edit::RowLayout`] says which), so the collection keeps one
//! fixed pitch per row and a folded or wrapped document is only a different
//! row count. Each row is a gutter cell pinned at the view's left edge (it
//! stays put while the code scrolls sideways under it) and the text as one
//! `typography.code-lg` text node with its colour runs.
//!
//! The gutter cell has three parts, as VS Code's has:
//!
//! ```text
//!  ┌glyphs┐┌numbers┐┌changes┐ text …  ⋯
//!  ◆ ▲ ○    123     ▌ ▤ ◣  v
//!  diag.            bar   fold          (a folded line: the "…" pill)
//! ```
//!
//! The two lanes are canvases ([`decor::glyph_list`], [`decor::change_list`]):
//! every mark is a shape, and the numbers are text. The primary caret is the
//! text node's [`Props::cursor`], so it stands at the shaped glyph edge;
//! every other caret, band, frame and under-line is a
//! [`crate::tree::TextMark`] on the same node ([`decor`] has the vocabulary
//! and the per-document store a caller fills it from).
//!
//! A virtualized list never measures rows it has not placed, so it cannot say
//! how wide the file is. [`code_ruler`] can: it is the widest line laid out as
//! a row with no height and no ink, and the page is as wide as it. One row,
//! however long the file. [`cell_width`] reads a monospace cell's width off
//! its placed width, which is what [`locate`] needs to turn a pointer into a
//! column.
//!
//! Rows own their text ([`ViewNode::owning_its_text`]): the application's own
//! selection, in document positions, is the one that selects here, drawn as
//! run backgrounds (a selection changes the ink of what it covers, so it is
//! a run, not a mark).

pub mod decor;
pub mod minimap;

use std::sync::Arc;

use super::stack;
use super::text::text;
use super::tokens::t;
use crate::draw::DrawList;
use crate::frame::{PetrifiedFrame, Placement};
use crate::geom::{Align, Axis, Point};
use crate::tree::{
    AxisConstraint, Constraints, InsetRefs, Interaction, NodeKind, Props, Role, TextCursor,
    TextMark, TextRun, TextWrap, ViewNode,
};

pub use decor::{
    Decorations, FoldMark, GutterMark, Lane, Layer, RangeKind, RowBand, RulerMark, Tick,
};

/// The key of the scroll that holds the rows: the node whose scroll offset
/// sideways moves change, and the one that holds focus.
pub const CODE_KEY: &str = "code";

/// The key of the frame that holds the scroll and the overview ruler beside
/// it ([`code_view_with_overview`]).
pub const FRAME_KEY: &str = "code-frame";

/// The key of the overview ruler canvas.
pub const OVERVIEW_KEY: &str = "overview";

/// The key of the overlay that holds the scroll and the sticky strip over
/// it ([`code_view_with_lanes`]).
pub const VIEW_HOST_KEY: &str = "view-host";

/// The key of the sticky-scroll strip ([`sticky_strip`]).
pub const STICKY_KEY: &str = "sticky";

/// The most header rows a sticky strip holds.
pub const STICKY_MAX: usize = 5;

/// The hairline under a sticky strip.
const STICKY_RULE: &str = "border-subtle-01";

/// The key of the minimap lane ([`code_view_with_lanes`]).
pub const MINIMAP_KEY: &str = "minimap";

/// The key of the virtualized row list.
pub const LINES_KEY: &str = "lines";

/// The key of the widest-line row ([`code_ruler`]).
pub const RULER_KEY: &str = "ruler";

/// One row's height: `typography.code-lg`'s line height. The collection
/// starts its window on a grid of this pitch and places rows at their
/// measured height, so a pitch taller than a line would leave the bottom of
/// the window empty and land a go-to-line off centre.
pub const LINE_PITCH: f32 = 20.0;

/// The overview ruler's width.
pub const OVERVIEW_WIDTH: f32 = 12.0;

/// Room after the widest line, so its last character is not on the view's
/// edge when scrolled to the end. (The gap between the numbers and the code
/// is the change lane, [`decor::CHANGE_LANE`], inside the pinned gutter
/// cell, so code scrolled under the gutter never shows in the gap.)
const LINE_END_ROOM: &str = "spacing-05";

/// The surface the rows sit on.
const GROUND: &str = "chrome.ground";

/// The "…" pill after a folded line.
const PILL_GROUND: &str = "layer-active";

/// The key of line `number`'s first row.
#[must_use]
pub fn line_key(number: u64) -> String {
    format!("line-{number}")
}

/// The key of wrap segment `segment` of line `number` (segment 0 is
/// [`line_key`]).
#[must_use]
pub fn row_key(number: u64, segment: usize) -> String {
    if segment == 0 {
        line_key(number)
    } else {
        format!("line-{number}~{segment}")
    }
}

/// The 1-based line number a row key names, the inverse of [`line_key`]
/// (a wrap segment's key names its line).
#[must_use]
pub fn line_of_key(key: &str) -> Option<u64> {
    row_of_key(key).map(|(line, _)| line)
}

/// The 1-based line and the wrap segment a row key names.
#[must_use]
pub fn row_of_key(key: &str) -> Option<(u64, usize)> {
    let rest = key.strip_prefix("line-")?;
    match rest.split_once('~') {
        Some((line, seg)) => Some((line.parse().ok()?, seg.parse().ok()?)),
        None => Some((rest.parse().ok()?, 0)),
    }
}

/// What one row shows.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeLine {
    /// The 1-based line number.
    pub number: u64,
    /// Digits the gutter is padded to: the widest number in the file.
    pub number_width: usize,
    /// The wrap segment this row draws: `0` for a line's first row, which
    /// shows the number; later segments show none.
    pub segment: usize,
    /// The row's text as drawn (tabs already expanded to spaces).
    pub text: String,
    /// Colour runs tiling `text`, or empty for plain text.
    pub runs: Vec<TextRun>,
    /// The primary caret's byte offset in `text`, when it is on this row and
    /// the view is focused.
    pub caret: Option<usize>,
    /// Every other mark over `text`: further carets, find bands, the
    /// bracket frames, diagnostics' under-lines ([`RangeKind::marks`]).
    pub marks: Vec<TextMark>,
    /// Gutter marks ([`GutterMark`]).
    pub gutter: Vec<GutterMark>,
    /// The fold chevron, and with [`FoldMark::Closed`] the "…" pill.
    pub fold: Option<FoldMark>,
    /// A ground for the whole row; `None` with `current` set is the caret
    /// line's band.
    pub band: Option<RowBand>,
    /// This is the caret's line: the bright number, and the band unless
    /// `band` says otherwise.
    pub current: bool,
    /// The document text scale the row is drawn at (the lanes' shapes and
    /// widths follow it).
    pub scale: f32,
    /// Words drawn into the row that are not its text (a language server's
    /// inlay hints), by byte of `text`. [`code_line`] splices them in and
    /// moves the runs, caret and marks after each.
    pub inlays: Vec<Inlay>,
}

/// Text drawn inside a row that is not part of it: muted, on a band one
/// step off the ground, with an optional unbanded space on either side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inlay {
    /// The byte of the row's `text` it stands before.
    pub at: usize,
    /// What it says.
    pub text: String,
    /// A space before it.
    pub pad_left: bool,
    /// A space after it.
    pub pad_right: bool,
}

impl Inlay {
    /// The bytes it adds to the drawn row, padding included (one cell per
    /// byte for the ASCII a hint is; a wider character takes its own cells).
    #[must_use]
    pub fn drawn_len(&self) -> usize {
        self.text.len() + usize::from(self.pad_left) + usize::from(self.pad_right)
    }

    /// The cells it takes in a monospace row, padding included.
    #[must_use]
    pub fn cells(&self) -> usize {
        self.text.chars().count() + usize::from(self.pad_left) + usize::from(self.pad_right)
    }
}

/// The inlay's ink and band.
const INLAY_INK: &str = "text.muted";
const INLAY_BAND: &str = "layer-hover";

/// Splice `inlays` into a row's text, runs, caret and marks. A position at
/// an inlay's byte stays before it, except where a non-empty mark starts:
/// that mark begins after it, as the text it marks does.
fn splice_inlays(
    text: String,
    runs: Vec<TextRun>,
    caret: Option<usize>,
    marks: Vec<TextMark>,
    mut inlays: Vec<Inlay>,
) -> (String, Vec<TextRun>, Option<usize>, Vec<TextMark>) {
    inlays.retain(|i| i.at <= text.len() && text.is_char_boundary(i.at) && !i.text.is_empty());
    if inlays.is_empty() {
        return (text, runs, caret, marks);
    }
    inlays.sort_by_key(|i| i.at);
    // Bytes added before `at`, counting an inlay at `at` when `inclusive`.
    let shift = |at: usize, inclusive: bool| -> usize {
        inlays
            .iter()
            .filter(|i| i.at < at || (inclusive && i.at == at))
            .map(Inlay::drawn_len)
            .sum::<usize>()
            + at
    };
    let mut runs = if runs.is_empty() {
        vec![TextRun {
            len: text.len(),
            ..TextRun::default()
        }]
    } else {
        runs
    };
    // Cut the runs at every inlay, then put the inlay's runs between.
    let mut out_runs = Vec::with_capacity(runs.len() + inlays.len() * 3);
    let mut out_text =
        String::with_capacity(text.len() + inlays.iter().map(Inlay::drawn_len).sum::<usize>());
    let mut next = inlays.iter().peekable();
    let mut pos = 0;
    let plain = |len: usize| TextRun {
        len,
        ..TextRun::default()
    };
    let emit = |inlay: &Inlay, out_runs: &mut Vec<TextRun>, out_text: &mut String| {
        if inlay.pad_left {
            out_text.push(' ');
            out_runs.push(plain(1));
        }
        out_text.push_str(&inlay.text);
        out_runs.push(TextRun {
            len: inlay.text.len(),
            foreground: Some(t(INLAY_INK)),
            background: Some(t(INLAY_BAND)),
            ..TextRun::default()
        });
        if inlay.pad_right {
            out_text.push(' ');
            out_runs.push(plain(1));
        }
    };
    runs.reverse();
    while let Some(mut run) = runs.pop() {
        while let Some(inlay) = next.peek() {
            if inlay.at > pos + run.len {
                break;
            }
            let head = inlay.at - pos;
            if head > 0 {
                out_runs.push(TextRun {
                    len: head,
                    ..run.clone()
                });
                out_text.push_str(&text[pos..inlay.at]);
            }
            pos = inlay.at;
            run.len -= head;
            emit(inlay, &mut out_runs, &mut out_text);
            next.next();
        }
        if run.len > 0 {
            out_text.push_str(&text[pos..pos + run.len]);
            pos += run.len;
            out_runs.push(run);
        }
    }
    // Text past the runs (a short run list) and inlays at the very end.
    if pos < text.len() {
        out_text.push_str(&text[pos..]);
        out_runs.push(plain(text.len() - pos));
    }
    for inlay in next {
        emit(inlay, &mut out_runs, &mut out_text);
    }
    let caret = caret.map(|c| shift(c, false));
    let marks = marks
        .into_iter()
        .map(|mut m| {
            let empty = m.start == m.end;
            m.start = shift(m.start, !empty);
            m.end = if empty { m.start } else { shift(m.end, false) };
            m
        })
        .collect();
    (out_text, out_runs, caret, marks)
}

impl Default for CodeLine {
    fn default() -> Self {
        Self {
            number: 0,
            number_width: 0,
            segment: 0,
            text: String::new(),
            runs: Vec::new(),
            caret: None,
            marks: Vec::new(),
            gutter: Vec::new(),
            fold: None,
            band: None,
            current: false,
            scale: 1.0,
            inlays: Vec::new(),
        }
    }
}

/// A canvas `w` wide that stretches to its row's height. A lane with no
/// marks is an empty box of the same width, so it paints nothing and is
/// counted as nothing rather than as a canvas that drew no shape.
fn lane(key: &str, list: Arc<DrawList>, w: f32) -> ViewNode {
    let node = if list.is_empty() {
        ViewNode::new(NodeKind::Stack, key)
    } else {
        ViewNode::new(NodeKind::Canvas, key).with_props(Props {
            canvas: Some(list),
            ..Props::default()
        })
    };
    node.with_constraints(Constraints {
        horizontal: AxisConstraint {
            min: Some(w),
            max: Some(w),
            priority: 0,
        },
        vertical: AxisConstraint::default(),
    })
}

/// One row: the pinned gutter cell, then the code.
#[must_use]
pub fn code_line(line: CodeLine) -> ViewNode {
    let CodeLine {
        number,
        number_width,
        segment,
        text: content,
        runs,
        caret,
        marks,
        gutter,
        fold,
        band,
        current,
        scale,
        inlays,
    } = line;
    let (content, runs, caret, marks) = splice_inlays(content, runs, caret, marks, inlays);
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let height = LINE_PITCH * scale;
    let shown = if segment == 0 {
        format!("{number:>number_width$}")
    } else {
        " ".repeat(number_width)
    };
    let mut numbers = code_text("gutter", shown).owning_its_text();
    // The caret line's number is in the primary ink, every other one faint:
    // the gutter is furniture. A lightness step, not a hue.
    numbers.props.tokens.insert(
        "foreground".into(),
        t(if current {
            "text.primary"
        } else {
            "text.faint"
        }),
    );
    let glyphs = lane(
        "glyphs",
        decor::glyph_list(&gutter, height, scale),
        decor::GLYPH_LANE * scale,
    );
    let changes = lane(
        "changes",
        decor::change_list(
            &gutter,
            if segment == 0 { fold } else { None },
            height,
            scale,
        ),
        decor::CHANGE_LANE * scale,
    );
    let band_token = band
        .or(current.then_some(RowBand::Current))
        .map(RowBand::token);
    let mut cell = flush(
        "gutter-cell",
        Axis::Horizontal,
        vec![glyphs, numbers, changes],
    );
    cell.props.pinned = Some(true);
    cell.props.z = Some(1);
    cell.props
        .tokens
        .insert("background".into(), t(band_token.unwrap_or(GROUND)));
    let mut code = code_text("text", content);
    code.props.runs = runs;
    code.props.cursor = caret.map(TextCursor::at);
    code.props.marks = marks;
    let mut children = vec![cell, code];
    if segment == 0 && fold == Some(FoldMark::Closed) {
        children.push(fold_pill());
    }
    let mut row = flush(row_key(number, segment), Axis::Horizontal, children).owning_its_text();
    row.props.padding = Some(InsetRefs {
        right: Some(t(LINE_END_ROOM)),
        ..InsetRefs::default()
    });
    if let Some(token) = band_token {
        row.props.tokens.insert("background".into(), t(token));
    }
    row
}

/// The "…" after a folded line's text: a chip a press opens.
fn fold_pill() -> ViewNode {
    let mut dots = code_text("dots", "⋯".to_owned());
    dots.props
        .tokens
        .insert("foreground".into(), t("text.muted"));
    let mut pill = flush("pill", Axis::Horizontal, vec![dots]);
    pill.props.padding = Some(InsetRefs {
        left: Some(t("spacing-02")),
        right: Some(t("spacing-02")),
        ..InsetRefs::default()
    });
    pill.props
        .tokens
        .insert("background".into(), t(PILL_GROUND));
    pill.props
        .tokens
        .insert("radius".into(), t("shape.corner-xs"));
    let mut room = stack("pill-room", Axis::Horizontal, None, vec![pill]);
    room.props.padding = Some(InsetRefs {
        left: Some(t("spacing-03")),
        ..InsetRefs::default()
    });
    room.props.align = Some(Align::Center);
    room
}

/// The widest line, laid out as a row with no height and no ink, so the page
/// is as wide as the file (see the module docs). `widest` is drawn text.
#[must_use]
pub fn code_ruler(widest: String, number_width: usize) -> ViewNode {
    code_ruler_scaled(widest, number_width, 1.0)
}

/// [`code_ruler`] at document text scale `scale`, so its gutter lanes are
/// as wide as the rows'.
#[must_use]
pub fn code_ruler_scaled(widest: String, number_width: usize, scale: f32) -> ViewNode {
    let mut ruler = code_line(CodeLine {
        number: 1,
        number_width,
        text: widest,
        scale,
        ..CodeLine::default()
    });
    ruler.key = RULER_KEY.into();
    ruler.props.opacity = Some(0.0);
    ruler.constraints.vertical.max = Some(0.0);
    ruler
}

/// The code view: one scroll on both axes over the row list. `name` is the
/// accessible name (the file name); `source` is the row source the
/// application's `RowSource` answers; `total_rows` is the visual row count
/// ([`crate::edit::RowLayout::total_rows`]); `text_scale` is the document
/// zoom. `raw_claim` makes the view take plain keys and Tab ahead of the
/// binding table, as an editor must (spec 006 FR-013); a read-only view
/// leaves it off.
#[must_use]
pub fn code_view(
    name: &str,
    total_rows: usize,
    source: String,
    text_scale: f32,
    ruler: Option<ViewNode>,
    raw_claim: bool,
) -> ViewNode {
    let collection = ViewNode::new(NodeKind::Collection, LINES_KEY).with_props(Props {
        total_count: Some(total_rows),
        source: Some(source),
        estimated_extent: Some(LINE_PITCH * text_scale),
        ..Props::default()
    });
    let mut page = Vec::with_capacity(2);
    page.extend(ruler);
    page.push(collection);
    // An editing view also takes the secondary press: an editor opens its
    // context menu there.
    let interactions: &[Interaction] = if raw_claim {
        &[
            Interaction::Scroll,
            Interaction::Focus,
            Interaction::Key,
            Interaction::TextEdit,
            Interaction::SecondaryClick,
        ]
    } else {
        &[Interaction::Scroll, Interaction::Focus, Interaction::Key]
    };
    // Declares the wheel, or the wheel and a trackpad's swipe go to the tile
    // around it and the code never moves.
    let mut view = ViewNode::new(NodeKind::Scroll, CODE_KEY)
        .with_props(Props {
            axis: Some(Axis::Vertical),
            cross_scroll: Some(true),
            text_scale: (text_scale != 1.0).then_some(text_scale),
            ..Props::default()
        })
        .interactive(Role::Scroll, name.to_owned(), interactions)
        .child(flush("page", Axis::Vertical, page));
    if raw_claim {
        // An editor marks its focus with its caret, as every text editor
        // does. A bar under the scroll would underline its widest line,
        // a full-width stripe at the foot of the page that marks nothing.
        view = view
            .with_raw_claim()
            .with_focus_figure(crate::tree::FocusFigure::Quiet);
    }
    view
}

/// `view` (a [`code_view`]) with the overview ruler (`overview`, from
/// [`decor::overview_ruler`]) standing at its right edge, in a frame keyed
/// [`FRAME_KEY`]. The scroll keeps its key, one level down.
#[must_use]
pub fn code_view_with_overview(view: ViewNode, overview: Arc<DrawList>) -> ViewNode {
    code_view_with_lanes(view, None, MinimapLane::Off, overview)
}

/// The minimap lane of [`code_view_with_lanes`]: left out, or there with
/// its picture. A lane that is on stands at its full width from the first
/// frame, before a picture exists (the view's height is not known yet, or
/// it holds no row): the code beside it never jumps narrower a frame after
/// it first paints.
#[derive(Clone, Debug, Default)]
pub enum MinimapLane {
    /// No lane.
    #[default]
    Off,
    /// The lane, with the picture from [`minimap::raster`] when there is one.
    On(Option<Arc<crate::tree::Raster>>),
}

/// `view` with the sticky strip over its top (`sticky`, from
/// [`sticky_strip`]), the minimap lane ([`MinimapLane`]) and the overview
/// ruler at its right edge, in that order, as VS Code stands them. `None`
/// or [`MinimapLane::Off`] leaves a part out. The minimap's picture is drawn at one
/// cell per logical pixel from the lane's top, so the cells stay square.
///
/// With a minimap the scroll draws no thumb along its axis
/// ([`crate::tree::ScrollIndicators::CrossOnly`]): the overview ruler past
/// the minimap is the scrollbar, VS Code's order of code, minimap,
/// scrollbar. Without one the scroll keeps its thumb beside the ruler.
///
/// The scroll stands in an overlay keyed [`VIEW_HOST_KEY`], with the strip
/// over it when there is one. The overlay is there with or without a strip,
/// so the scroll's path (`code-frame/view-host/code`) never moves and focus
/// stays on it as the strip comes and goes. The strip declares no
/// interaction, so a wheel over it still reaches the scroll under it.
#[must_use]
pub fn code_view_with_lanes(
    mut view: ViewNode,
    sticky: Option<ViewNode>,
    minimap: MinimapLane,
    overview: Arc<DrawList>,
) -> ViewNode {
    let mut ruler = lane(OVERVIEW_KEY, overview, OVERVIEW_WIDTH);
    ruler.props.tokens.insert("background".into(), t(GROUND));
    if matches!(minimap, MinimapLane::On(_)) && view.kind == NodeKind::Scroll {
        view.props.indicators = Some(crate::tree::ScrollIndicators::CrossOnly);
    }
    let mut children = vec![view_host(view, sticky)];
    if let MinimapLane::On(raster) = minimap {
        children.push(minimap_lane(raster));
    }
    children.push(ruler);
    let mut frame = flush(FRAME_KEY, Axis::Horizontal, children);
    frame.props.tokens.insert("background".into(), t(GROUND));
    frame
}

/// The sticky strip: `rows` (header rows from [`code_line`], outermost
/// first, each `pitch` tall) at the top of the view, with a hairline under
/// them. The last row slides `push` up (`0` to `pitch`) as its scope's last
/// line scrolls past: it stands in a clipped box one row tall and moves up
/// by `push` inside it ([`Props::clipped`], [`Props::offset`]), so its top
/// is cut off under the row above, or under the view's top edge when it is
/// the only row, and the box's last `push` units show the code under the
/// strip. The hairline moves up with it. The box keeps a whole row's height
/// so the row is never squeezed. `None` for no rows.
///
/// ```text
///   ┌ row 0 ──────────────┐
///   │ row 1               │
///   ├ slide ──────────────┤  clipped, one row tall; the last row moved up by push
///   └─────────────────────┘  hairline, moved up by push
/// ```
#[must_use]
pub fn sticky_strip(rows: Vec<ViewNode>, push: f32, pitch: f32) -> Option<ViewNode> {
    if rows.is_empty() || pitch <= 0.0 {
        return None;
    }
    let push = push.clamp(0.0, pitch);
    let tall = |node: ViewNode, h: f32| {
        node.with_constraints(Constraints {
            horizontal: AxisConstraint::default(),
            vertical: AxisConstraint {
                min: Some(h),
                max: Some(h),
                priority: 0,
            },
        })
    };
    let mut rows: Vec<ViewNode> = rows
        .into_iter()
        .map(|mut row| {
            row.props.tokens.insert("background".into(), t(GROUND));
            tall(row, pitch)
        })
        .collect();
    let mut last = rows.pop()?;
    last.props.offset = Some([0.0, -push]);
    let mut slide = tall(flush("slide", Axis::Vertical, vec![last]), pitch);
    slide.props.clipped = Some(true);
    let mut rule = tall(ViewNode::new(NodeKind::Stack, "rule"), 1.0);
    rule.props.offset = Some([0.0, -push]);
    rule.props
        .tokens
        .insert("background".into(), t(STICKY_RULE));
    rows.push(slide);
    rows.push(rule);
    let mut strip = flush("strip", Axis::Vertical, rows);
    // The strip stops short of the scroll's thumb, by the thumb's own inset
    // and thickness, so the thumb stays in sight beside it.
    strip.props.padding = Some(InsetRefs {
        right: Some(t(crate::layout::scroll::THUMB_THICKNESS)),
        ..InsetRefs::default()
    });
    let mut sticky = flush(STICKY_KEY, Axis::Vertical, vec![strip]);
    sticky.props.padding = Some(InsetRefs {
        right: Some(t(crate::layout::scroll::THUMB_INSET)),
        ..InsetRefs::default()
    });
    Some(sticky)
}

/// The header line under `pos` in the sticky strip of the view whose rows
/// come from `source`: its 1-based number. `None` off the strip.
#[must_use]
pub fn sticky_at(frame: &PetrifiedFrame, source: &str, pos: Point) -> Option<u64> {
    let view = view_id(frame, source)?;
    let host = view.strip_suffix(&format!("/{CODE_KEY}"))?;
    let prefix = format!("{host}/{STICKY_KEY}/");
    // The topmost placement under `pos` inside a header row: the strip's
    // gaps and hairline layer cover the rows too, and name no line.
    frame.paint_order().into_iter().rev().find_map(|p| {
        let tail = p.id.strip_prefix(&prefix)?;
        (p.rect.contains(pos) && p.clip.contains(pos)).then_some(())?;
        tail.split('/').rev().find_map(line_of_key)
    })
}

/// The id of the frame keyed [`FRAME_KEY`] around the code view `view`,
/// whether or not the view stands in a [`VIEW_HOST_KEY`] overlay.
fn frame_of(view: &str) -> Option<&str> {
    let tail = format!("/{FRAME_KEY}/");
    let at = view.rfind(&tail)?;
    Some(&view[..at + tail.len() - 1])
}

/// The minimap lane: a column [`minimap::MINIMAP_WIDTH`] wide holding the
/// picture at its own size, top-aligned, or empty before there is one.
fn minimap_lane(raster: Option<Arc<crate::tree::Raster>>) -> ViewNode {
    let fixed = |v: f32| AxisConstraint {
        min: Some(v),
        max: Some(v),
        priority: 0,
    };
    let picture = raster.map(|raster| {
        let (w, h) = (raster.width() as f32, raster.height() as f32);
        ViewNode::new(NodeKind::Canvas, "picture")
            .with_props(Props {
                raster: Some(raster),
                ..Props::default()
            })
            .with_constraints(Constraints {
                horizontal: fixed(w),
                vertical: fixed(h),
            })
    });
    let mut column = stack(
        MINIMAP_KEY,
        Axis::Vertical,
        None,
        picture.into_iter().collect(),
    );
    column.props.align = Some(Align::Start);
    column.props.tokens.insert("background".into(), t(GROUND));
    column.with_constraints(Constraints {
        horizontal: fixed(minimap::MINIMAP_WIDTH),
        vertical: AxisConstraint::default(),
    })
}

/// `view` in the frame keyed [`FRAME_KEY`] with no ruler: a read-only text
/// view keeps the same path to its scroll as an editor's, so one id names
/// the code view of every tile.
#[must_use]
pub fn code_frame(view: ViewNode) -> ViewNode {
    flush(FRAME_KEY, Axis::Horizontal, vec![view_host(view, None)])
}

/// The overlay keyed [`VIEW_HOST_KEY`] holding the scroll and, over it, the
/// sticky strip.
fn view_host(view: ViewNode, sticky: Option<ViewNode>) -> ViewNode {
    let mut layers = vec![view];
    layers.extend(sticky);
    ViewNode::new(NodeKind::Overlay, VIEW_HOST_KEY).with_children(layers)
}

/// Where in a row a pointer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// Over the text, or past its end.
    Text,
    /// The glyph lane (diagnostics, breakpoints).
    Glyphs,
    /// The line numbers.
    Numbers,
    /// The change lane (the change bar and the fold chevron).
    Changes,
    /// The "…" pill after a folded line.
    Pill,
}

/// Where a pointer is over a code view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    /// The 1-based line of the row under (or, reaching, nearest) the
    /// pointer.
    pub line: u64,
    /// The wrap segment of that line the row draws.
    pub segment: usize,
    /// The pointer's distance from the left edge of that row's text.
    pub x: f32,
    /// Which part of the row.
    pub zone: Zone,
}

/// The row list placed for `source` in `frame`.
fn list<'f>(frame: &'f PetrifiedFrame, source: &str) -> Option<(usize, &'f Placement)> {
    frame
        .placements
        .iter()
        .enumerate()
        .find(|(_, p)| p.semantics.row_source.as_deref() == Some(source))
}

/// The row under `pos` in the code view whose rows come from `source`. With
/// `reach`, the nearest row when the pointer is above or below every row, as
/// a drag past the edge needs; a press must land on one.
#[must_use]
pub fn locate(frame: &PetrifiedFrame, source: &str, pos: Point, reach: bool) -> Option<Located> {
    let (index, _) = list(frame, source)?;
    let mut rows = frame
        .placements
        .iter()
        .filter(|p| p.parent == Some(index) && p.rect.h > 0.0);
    let row = if reach {
        rows.min_by(|a, b| {
            let gap = |p: &&Placement| {
                (p.rect.y - pos.y)
                    .max(pos.y - (p.rect.y + p.rect.h))
                    .max(0.0)
            };
            gap(a).total_cmp(&gap(b))
        })?
    } else {
        rows.find(|p| p.rect.contains(pos) && p.clip.contains(pos))?
    };
    let (line, segment) = row_of_key(row.id.rsplit('/').next()?)?;
    let text = frame.placement(&format!("{}/text", row.id))?;
    let over = |key: &str| {
        frame
            .placement(&format!("{}/{key}", row.id))
            .is_some_and(|p| pos.x >= p.rect.x && pos.x < p.rect.x + p.rect.w)
    };
    let zone = if over("gutter-cell/glyphs") {
        Zone::Glyphs
    } else if over("gutter-cell/changes") {
        Zone::Changes
    } else if over("gutter-cell") {
        Zone::Numbers
    } else if over("pill-room/pill") {
        Zone::Pill
    } else {
        Zone::Text
    };
    Some(Located {
        line,
        segment,
        x: pos.x - text.rect.x,
        zone,
    })
}

/// Where on the overview ruler `pos` is, as a fraction of its height from
/// the top, when the pointer is on the ruler of the view whose rows come
/// from `source`.
#[must_use]
pub fn overview_at(frame: &PetrifiedFrame, source: &str, pos: Point) -> Option<f32> {
    let view = view_id(frame, source)?;
    let frame_id = frame_of(&view)?;
    let ruler = frame.placement(&format!("{frame_id}/{OVERVIEW_KEY}"))?;
    (ruler.rect.contains(pos) && ruler.rect.h > 0.0)
        .then(|| ((pos.y - ruler.rect.y) / ruler.rect.h).clamp(0.0, 1.0))
}

/// Where `pos` is along the overview ruler of the view whose rows come from
/// `source`, as a fraction of its height clamped to `0..=1`, wherever the
/// pointer is across: a scrollbar drag that leaves the ruler keeps going.
#[must_use]
pub fn overview_fraction(frame: &PetrifiedFrame, source: &str, pos: Point) -> Option<f32> {
    let view = view_id(frame, source)?;
    let frame_id = frame_of(&view)?;
    let ruler = frame.placement(&format!("{frame_id}/{OVERVIEW_KEY}"))?;
    (ruler.rect.h > 0.0).then(|| ((pos.y - ruler.rect.y) / ruler.rect.h).clamp(0.0, 1.0))
}

/// Where on the minimap `pos` is, in visual rows from the lane's top
/// (fractional), when the pointer is on the minimap of the view whose rows
/// come from `source`.
#[must_use]
pub fn minimap_at(frame: &PetrifiedFrame, source: &str, pos: Point) -> Option<f32> {
    let view = view_id(frame, source)?;
    let frame_id = frame_of(&view)?;
    let lane = frame.placement(&format!("{frame_id}/{MINIMAP_KEY}"))?;
    lane.rect
        .contains(pos)
        .then(|| (pos.y - lane.rect.y) / minimap::ROW_CELLS as f32)
}

/// One monospace cell's width in `frame`: the ruler's placed text width over
/// its drawn cells. `None` until the ruler is placed or when it is empty.
#[must_use]
pub fn cell_width(frame: &PetrifiedFrame, source: &str, ruler_cells: usize) -> Option<f32> {
    if ruler_cells == 0 {
        return None;
    }
    let (_, list) = list(frame, source)?;
    let page = list.id.strip_suffix(&format!("/{LINES_KEY}"))?;
    let ruler = frame.placement(&format!("{page}/{RULER_KEY}/text"))?;
    Some(ruler.rect.w / ruler_cells as f32)
}

/// The code view's placement id in `frame`: the scroll around the rows from
/// `source`.
#[must_use]
pub fn view_id(frame: &PetrifiedFrame, source: &str) -> Option<String> {
    let (_, list) = list(frame, source)?;
    frame.scroll_ancestor(&list.id).map(|p| p.id.clone())
}

/// How many drawn cells of `cell` width fit across the text area of the
/// view whose rows come from `source`: the soft-wrap width. `None` until
/// the view is placed.
#[must_use]
pub fn text_cells(frame: &PetrifiedFrame, source: &str, cell: f32) -> Option<usize> {
    let view = frame.placement(&view_id(frame, source)?)?;
    let (_, list) = list(frame, source)?;
    let page = list.id.strip_suffix(&format!("/{LINES_KEY}"))?;
    let text = frame.placement(&format!("{page}/{RULER_KEY}/text"))?;
    // The text starts after the gutter; two cells stay clear at the right
    // for the room after a line's end and the scroll thumb.
    let left = text.rect.x - view.rect.x;
    let usable = view.rect.w - left - 2.0 * cell;
    (cell > 0.0 && usable > 0.0).then(|| ((usable / cell).floor() as usize).max(1))
}

/// A single-line text in the code face, clipped at the tile edge.
fn code_text(key: &str, content: String) -> ViewNode {
    let mut node = text(key, content);
    node.props.style = Some(t("typography.code-lg"));
    node.props.wrap = Some(TextWrap::Clip);
    node
}

/// A stack with no gap whose children stretch on the cross axis.
fn flush(key: impl Into<crate::tree::Key>, axis: Axis, children: Vec<ViewNode>) -> ViewNode {
    let mut node = stack(key, axis, None, children);
    node.props.align = Some(Align::Stretch);
    node
}

#[cfg(test)]
mod tests {
    use super::{
        CodeLine, FoldMark, GutterMark, Inlay, code_line, code_ruler, code_view, splice_inlays,
    };
    use crate::tree::{MarkShape, NodeKind, TextCursor, TextMark, TextRun, ViewNode};

    /// An editing code view shows its caret and no focus figure; a
    /// read-only one, which has no caret, is a focusable region and wears
    /// the ring inside its edge (`Role::is_region`).
    #[test]
    fn an_editing_code_view_marks_focus_with_its_caret_alone() {
        use crate::tree::FocusFigure;
        let editing = code_view("a.rs", 3, "rows".to_owned(), 1.0, None, true);
        assert_eq!(editing.semantics.focus_figure, FocusFigure::Quiet);
        let reading = code_view("a.rs", 3, "rows".to_owned(), 1.0, None, false);
        assert_eq!(reading.semantics.focus_figure, FocusFigure::Border);
    }

    fn find<'a>(node: &'a ViewNode, key: &str) -> Option<&'a ViewNode> {
        if node.key.as_str() == key {
            return Some(node);
        }
        node.children.iter().find_map(|c| find(c, key))
    }

    #[test]
    fn a_row_key_names_its_line_and_back() {
        assert_eq!(super::line_of_key(&super::line_key(42)), Some(42));
        assert_eq!(super::row_of_key(&super::row_key(42, 3)), Some((42, 3)));
        assert_eq!(super::line_of_key(&super::row_key(42, 3)), Some(42));
        assert_eq!(super::line_of_key("gutter-cell"), None);
    }

    #[test]
    fn a_row_carries_the_caret_on_its_text_and_bands_the_current_line() {
        let row = code_line(CodeLine {
            number: 7,
            number_width: 3,
            text: "let x;".into(),
            caret: Some(4),
            current: true,
            ..CodeLine::default()
        });
        assert_eq!(row.key.as_str(), "line-7");
        let text = find(&row, "text").expect("text");
        assert_eq!(text.props.cursor, Some(TextCursor::at(4)));
        let gutter = find(&row, "gutter").expect("gutter");
        assert_eq!(gutter.props.text.as_deref(), Some("  7"));
        assert_eq!(
            row.props.tokens.get("background").map(|t| t.as_str()),
            Some("layer-selected")
        );
    }

    #[test]
    fn a_row_carries_marks_lanes_and_a_folded_pill() {
        let caret = TextMark::new(
            2..2,
            MarkShape::Caret,
            crate::token::TokenName::new("text.primary").expect("token"),
        );
        let row = code_line(CodeLine {
            number: 3,
            number_width: 2,
            text: "fn a() {".into(),
            marks: vec![caret.clone()],
            gutter: vec![GutterMark::Added, GutterMark::Error],
            fold: Some(FoldMark::Closed),
            ..CodeLine::default()
        });
        assert_eq!(find(&row, "text").expect("text").props.marks, vec![caret]);
        let glyphs = find(&row, "glyphs").expect("glyph lane");
        assert_eq!(glyphs.kind, NodeKind::Canvas);
        let bare = code_line(CodeLine::default());
        assert_eq!(
            find(&bare, "glyphs").map(|g| g.kind),
            Some(NodeKind::Stack),
            "a lane with no marks is an empty box"
        );
        assert_eq!(glyphs.props.canvas.as_ref().map(|c| c.len()), Some(1));
        let changes = find(&row, "changes").expect("change lane");
        // The bar and the chevron.
        assert_eq!(changes.props.canvas.as_ref().map(|c| c.len()), Some(2));
        assert!(find(&row, "pill").is_some());
        // A wrap segment shows no number, no chevron and no pill.
        let cont = code_line(CodeLine {
            number: 3,
            number_width: 2,
            segment: 1,
            fold: Some(FoldMark::Closed),
            ..CodeLine::default()
        });
        assert_eq!(cont.key.as_str(), "line-3~1");
        assert_eq!(
            find(&cont, "gutter").and_then(|g| g.props.text.as_deref()),
            Some("  ")
        );
        assert!(find(&cont, "pill").is_none());
    }

    #[test]
    fn the_view_claims_raw_keys_only_when_editable() {
        let edit = code_view(
            "a.rs",
            10,
            "rows".into(),
            1.0,
            Some(code_ruler("x".into(), 2)),
            true,
        );
        let read = code_view("a.rs", 10, "rows".into(), 1.0, None, false);
        assert!(edit.raw_claim);
        assert!(!read.raw_claim);
        assert_eq!(edit.kind, NodeKind::Scroll);
        let ruler = find(&edit, "ruler").expect("ruler");
        assert_eq!(ruler.props.opacity, Some(0.0));
    }

    /// An inlay lands in the text with its own muted, banded run; the runs,
    /// caret and marks after it move by its length; a caret at its byte
    /// stays before it, and a mark that starts there begins after it.
    #[test]
    fn an_inlay_splices_into_the_row_and_moves_what_follows() {
        let token = |n: &str| crate::token::TokenName::new(n).expect("token");
        let runs = vec![
            TextRun {
                len: 4,
                foreground: Some(token("text.primary")),
                ..TextRun::default()
            },
            TextRun {
                len: 6,
                ..TextRun::default()
            },
        ];
        let marks = vec![
            TextMark::new(5..10, MarkShape::Squiggle, token("support-error")),
            TextMark::new(5..5, MarkShape::Caret, token("text.primary")),
        ];
        let inlays = vec![
            Inlay {
                at: 5,
                text: "x:".into(),
                pad_left: false,
                pad_right: true,
            },
            Inlay {
                at: 10,
                text: ": i32".into(),
                ..Inlay::default()
            },
        ];
        let (text, runs, caret, marks) =
            splice_inlays("let a = 12".into(), runs, Some(5), marks, inlays);
        assert_eq!(text, "let ax:  = 12: i32");
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        let hint: Vec<&TextRun> = runs.iter().filter(|r| r.background.is_some()).collect();
        assert_eq!(hint.len(), 2);
        assert_eq!(hint[0].len, 2);
        assert_eq!(caret, Some(5), "the caret stays before the hint");
        assert_eq!(
            (marks[0].start, marks[0].end),
            (8, 13),
            "the squiggle starts after it"
        );
        assert_eq!((marks[1].start, marks[1].end), (5, 5));
        let row = code_line(CodeLine {
            text: "ab".into(),
            inlays: vec![Inlay {
                at: 2,
                text: "c".into(),
                ..Inlay::default()
            }],
            ..CodeLine::default()
        });
        assert!(format!("{row:?}").contains("\"abc\""));
    }

    /// The last row stands in a clipped box `push` shorter than a row,
    /// moved up by `push`; a lone row slides the same way.
    #[test]
    fn a_sticky_strip_slides_its_last_row_out_of_a_clipped_box() {
        let row = |n| {
            code_line(CodeLine {
                number: n,
                number_width: 2,
                text: "fn x() {".into(),
                ..CodeLine::default()
            })
        };
        let strip = super::sticky_strip(vec![row(1), row(2), row(3)], 8.0, 20.0).expect("strip");
        assert_eq!(strip.key.as_str(), super::STICKY_KEY);
        let slide = find(&strip, "slide").expect("slide");
        assert_eq!(slide.props.clipped, Some(true));
        assert_eq!(slide.constraints.vertical.max, Some(20.0));
        assert_eq!(slide.children[0].key.as_str(), "line-3");
        assert_eq!(slide.children[0].props.offset, Some([0.0, -8.0]));
        let rule = find(&strip, "rule").expect("rule");
        assert_eq!(rule.props.offset, Some([0.0, -8.0]));
        let lone = super::sticky_strip(vec![row(1)], 8.0, 20.0).expect("strip");
        let slide = find(&lone, "slide").expect("slide");
        assert_eq!(slide.children[0].props.offset, Some([0.0, -8.0]));
        // The slide never passes a row.
        let gone = super::sticky_strip(vec![row(1)], 50.0, 20.0).expect("strip");
        let slide = find(&gone, "slide").expect("slide");
        assert_eq!(slide.children[0].props.offset, Some([0.0, -20.0]));
        assert!(super::sticky_strip(Vec::new(), 0.0, 20.0).is_none());
    }
}
