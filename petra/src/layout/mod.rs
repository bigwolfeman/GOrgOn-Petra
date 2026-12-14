//! Layout negotiation: proposals down, responses up, one placement per node.
//!
//! The engine measures with [`measure`] and places with [`place`]. Both
//! dispatch on [`crate::tree::NodeKind`] into the per-container modules in this
//! directory; both are pure functions of the tree, the state snapshot, the
//! viewport, the theme snapshot, and the scale (FR-006). Nothing in this module
//! knows about a toolkit: content measurement enters through
//! [`ContentMeasure`] and row materialization through [`RowSource`], and both
//! are implemented outside this crate.

pub mod constraints;
pub mod extents;
pub mod grid;
pub mod hold;
pub mod leaf;
pub mod overlay;
pub mod overlay_surface;
pub mod proposal;
pub mod reuse;
pub mod row_memo;
pub mod scroll;
pub mod selection;
pub mod stack;
pub mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use crate::frame::placement::{
    CaretPaint, PaintContent, PlacementList, PlacementSemantics, PlacementSink, TextMarkPaint,
    TextPaint, TextRunPaint,
};
use crate::geom::{Axis, Insets, Rect, Scale, Size};
use crate::input::{Capture, TextSelection};
use crate::token::{ThemeSnapshot, TokenName};
use crate::tree::props::ScrollProps;
use crate::tree::{InsetRefs, KeyPath, NodeKind, Reveal, Role, TextRun, TextWrap, ViewNode};

pub use extents::RowExtents;
pub use proposal::{ChangeSet, MeasureCache, MeasureKey, Proposal, SizeProposal};

/// What a text node needs measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextRequest<'a> {
    /// The content.
    pub text: &'a str,
    /// Typography token name, or `None` for the theme's body style.
    pub style: Option<&'a str>,
    /// Truncation policy.
    pub wrap: TextWrap,
    /// Line cap, or `None` for unlimited.
    pub max_lines: Option<usize>,
    /// Width the run may use, or `None` for an open probe.
    pub available_width: Option<f32>,
    /// The runs over [`TextRequest::text`], for the two things in them that
    /// are shaping inputs: [`TextRun::weight`], [`TextRun::italic`] and
    /// [`TextRun::code`]. Ink,
    /// underline and band are read by the painter from the frame and never
    /// change an extent.
    pub runs: TextRuns<'a>,
    /// The text scale in force ([`crate::tree::Props::text_scale`]): the
    /// style's font size, line height and tracking are multiplied by it.
    /// [`Scale::ONE`] is the style as the theme declares it.
    pub text_scale: Scale,
}

/// The runs a [`TextRequest`] shapes with, borrowed in whichever form the
/// caller already holds, so neither layout nor the painter copies a list to
/// ask for a measurement.
///
/// Layout measures from the tree's runs and the painter shapes from the
/// frame's; both name the same lengths and faces
/// (`layout::paint_content_of` copies one into the other), which is what
/// keeps a measured run and its painted run the same width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TextRuns<'a> {
    /// One face over the whole string.
    #[default]
    Plain,
    /// A node's own [`crate::tree::Props::runs`].
    Tree(&'a [TextRun]),
    /// A frame's [`TextPaint::runs`].
    Frame(&'a [TextRunPaint]),
}

/// The face a run is set in: the shaping half of a run. `Default` is the
/// node's own face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RunFace {
    /// [`TextRun::weight`]: `None` keeps the style's own weight.
    pub weight: Option<crate::token::TypographyWeight>,
    /// [`TextRun::italic`].
    pub italic: bool,
    /// [`TextRun::code`]: the mono face at the code ratio, with clear space
    /// at each end of the run.
    pub code: bool,
}

impl RunFace {
    /// The node's own face: no weight named, upright.
    #[must_use]
    pub fn is_plain(self) -> bool {
        self == Self::default()
    }
}

impl TextRuns<'_> {
    /// `(byte length, face)` per run, tiling the text the way the runs do,
    /// or empty when every run is in the node's own face. Empty shapes
    /// exactly what [`TextRuns::Plain`] shapes, so a shaper keys and lays
    /// out a colour-only list as the plain string it is.
    #[must_use]
    pub fn faces(&self) -> Vec<(usize, RunFace)> {
        // Checked before anything is built: this runs on every measurement,
        // and almost every run list is colour only.
        let face = |weight, italic, code| RunFace {
            weight,
            italic,
            code,
        };
        match self {
            Self::Tree(runs)
                if runs
                    .iter()
                    .any(|r| r.weight.is_some() || r.italic || r.code) =>
            {
                runs.iter()
                    .map(|r| (r.len, face(r.weight, r.italic, r.code)))
                    .collect()
            }
            Self::Frame(runs)
                if runs
                    .iter()
                    .any(|r| r.weight.is_some() || r.italic || r.code) =>
            {
                runs.iter()
                    .map(|r| (r.len, face(r.weight, r.italic, r.code)))
                    .collect()
            }
            Self::Plain | Self::Tree(_) | Self::Frame(_) => Vec::new(),
        }
    }
}

/// What a shaper answers with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextMeasurement {
    /// Extent of the shaped run in logical units.
    pub size: Size,
    /// Whether content was dropped to fit.
    pub truncated: bool,
    /// Rendered line count.
    pub lines: usize,
    /// Glyph ink that reaches past the run's box vertically.
    pub ink: InkOverflow,
}

/// How far a shaped run's glyph ink reaches above the top and below the
/// bottom of its box, in logical units. Zero when every glyph sits inside.
///
/// A run's box is its line boxes, and the line height comes from the
/// primary face. A fallback face can draw past it: Arabic dots below the
/// baseline, stacked Vietnamese or Thai marks above the cap height. Type
/// lets that ink paint, as CSS does with `overflow: visible`. The text clip
/// grows by these two distances and no further, so the marks draw and an
/// overflowing second line is still cut at the box.
///
/// Only the vertical axis. A horizontal overhang is where an elided or
/// clipped run ends, and that edge stays the box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InkOverflow {
    /// Ink above the top of the box.
    pub above: f32,
    /// Ink below the bottom of the box.
    pub below: f32,
}

/// Measurement of content the engine cannot size on its own.
///
/// This is the U-09 boundary in trait form: `gorgon-petra` declares what it
/// needs measured, `gorgon-petra-egui` answers with shaped galleys, and no
/// egui type crosses.
pub trait ContentMeasure {
    /// Shape a text run.
    fn text(&mut self, req: &TextRequest<'_>) -> TextMeasurement;
    /// The width of the widest word in `req`'s run: the narrowest line it
    /// can wrap to without breaking inside a word (CSS's min-content). A
    /// word is a stretch with no whitespace in it, set in its run's own
    /// face. Zero for an empty run.
    ///
    /// A wrapping text answers this to a [`Proposal::Zero`] probe, so a
    /// parent concedes its other children's slack before it narrows a column
    /// past a whole word. A run placed narrower than this still breaks inside
    /// the word, because then the word alone does not fit the line.
    fn min_content_width(&mut self, req: &TextRequest<'_>) -> f32;
    /// The rectangles the bytes `range` of `req`'s shaped run cover, one per
    /// line they cross, relative to the run's top-left, in line order.
    ///
    /// The second half of the U-09 delegation. The engine holds no glyph
    /// geometry and does not want any; it asks this for exactly one thing,
    /// where a link run's words landed, so the link can be a placement of its
    /// own ([`crate::tree::TextRun::link`]). The answer must come from the
    /// same shaping [`ContentMeasure::text`] does for the same request, or a
    /// link's hit area drifts off its words.
    ///
    /// Empty when none of the range is drawn: cut by a line cap or an
    /// ellipsis, or an empty range.
    fn fragments(&mut self, req: &TextRequest<'_>, range: Range<usize>) -> Vec<Rect>;
    /// Size an image for an offer.
    fn image(&mut self, source: &str, proposal: SizeProposal) -> Size;
    /// Size a host-registered custom node for an offer. `key` is the node's
    /// `Props::custom_key`, so one measurer can size many instances.
    fn custom(&mut self, name: &str, key: Option<&str>, proposal: SizeProposal) -> Size;
}

/// Materialization of virtualized collection rows.
///
/// A `collection` node declares a row count and a source name; the rows
/// themselves live in the store (D-075), so the engine asks for the window it
/// is about to place and never holds the whole list.
pub trait RowSource {
    /// The rows in `range` of `source`, in order. A source that cannot answer
    /// returns fewer rows; the caller reports the shortfall rather than
    /// fabricating nodes.
    ///
    /// A `collection` re-fetches its rows every frame, so a row that is not
    /// shared can never be pointer-equal to what a previous frame placed and
    /// its subtree can never be reused. Returning the same `Arc` a previous
    /// frame handed back for an unchanged row is what makes a caching
    /// implementation's subtree reusable; returning a fresh `Arc` each time
    /// is correct, only slower.
    fn rows(&mut self, source: &str, range: Range<usize>) -> Vec<Arc<ViewNode>>;
}

/// The read-only state one frame negotiates against.
///
/// # The last three members are not measure inputs
///
/// `hovered`, `pressed` and `capture` are the host's pointer snapshot
/// (`contracts/interaction-state.md` §2), and they are here for exactly one
/// consumer: [`semantics_of`], which runs *after* a container has decided
/// what size a node takes. **No container may branch on them during
/// measurement.** A layout that got wider on hover would re-lay-out the page
/// under the pointer, which is the reflow every hover-driven design system
/// exists to avoid, and it would make the frame's geometry a function of
/// where a mouse happens to be resting — so an idle window would never be
/// byte-identical twice.
///
/// This cannot be enforced by the type, because `LayoutCtx` hands the whole
/// `LayoutState` to every container and that handoff is what `scroll_offsets`
/// needs. It is enforced by a gate instead: `tests/zero_idle_interaction.rs`
/// places one tree twice with different `hovered` values and requires every
/// measured rect to be byte-identical (§9).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutState {
    /// Scroll offset per scroll-container id, in logical units along its axis.
    pub scroll_offsets: BTreeMap<String, f32>,
    /// Offset across the axis, per two-axis scroll-container id
    /// ([`crate::tree::Props::cross_scroll`]). A separate map rather than a
    /// pair in `scroll_offsets`, so every one-axis reader keeps its one
    /// number.
    pub cross_offsets: BTreeMap<String, f32>,
    /// The focused node id, if any.
    pub focused: Option<String>,
    /// The one node the pointer is over, if any. Derived by the host from
    /// [`crate::input::hit_test`], never declared by an application — see the
    /// type doc above for why it may not be read during measurement.
    pub hovered: Option<String>,
    /// The node that is pressed: it holds the pointer capture *and* the
    /// pointer is still inside its rect
    /// ([`crate::input::PointerState::pressed`]).
    pub pressed: Option<String>,
    /// The pointer capture in force, if any. Outlives `pressed`: a button
    /// dragged off its own rect is still captured and no longer pressed.
    pub capture: Option<Capture>,
    /// The stretch of one text node's own string the operator has selected,
    /// if any.
    ///
    /// The sixth member of the host's interaction snapshot and under exactly
    /// the same rule as `hovered` and `pressed`: **it may not be read during
    /// measurement.** A run of code that got wider because half of it was
    /// selected would reflow the page under the pointer that is selecting it.
    /// It is read once, by `crate::layout::place`, onto
    /// [`crate::frame::PaintContent::selection`], which is a paint-time
    /// payload.
    ///
    /// Derived by the host, never declared by an application: the mapping
    /// from a window position to a byte offset needs shaped glyphs, and
    /// shaping is the host's side of the U-09 boundary. See
    /// [`TextSelection`].
    pub text_selection: Option<TextSelection>,
}

impl LayoutState {
    /// The scroll offset for `id`, clamped to zero or more.
    #[must_use]
    pub fn scroll_offset(&self, id: &str) -> f32 {
        sane_offset(self.scroll_offsets.get(id))
    }

    /// The cross-axis offset for the two-axis scroll `id`, clamped to zero
    /// or more.
    #[must_use]
    pub fn cross_offset(&self, id: &str) -> f32 {
        sane_offset(self.cross_offsets.get(id))
    }
}

/// A stored offset as layout reads it: a missing, non-finite or negative
/// entry is 0.
fn sane_offset(stored: Option<&f32>) -> f32 {
    stored
        .copied()
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
        .max(0.0)
}

/// One enclosing `scroll` container, as the subtree inside it sees it.
///
/// A `collection` is virtualized against the `scroll` that carries it, and
/// the scrolling parameters belong to that ancestor rather than to the list
/// (`contracts/view-tree.md` §"Virtualized collections": "a `scroll`
/// container with a collection child materializes only the visible window
/// plus declared overscan"). The walk is what knows the ancestry, so the walk
/// is what carries it: [`scroll::place`] and [`scroll::measure`] push a frame
/// around their child, and [`scroll::place_collection`] reads the innermost
/// one back off [`LayoutCtx::enclosing_scroll`].
///
/// The frame deliberately carries no offset and no viewport rect. The offset
/// is already in the geometry — a `scroll` places its child at `-offset`, so
/// the distance from a descendant's own rect to the clip in force *is* the
/// offset that reached it, composed across however many containers and
/// however many nested scrolls sit between them. Copying the number in here
/// as well would be a second source for one fact.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollFrame {
    /// Canonical id of the `scroll` node this frame belongs to.
    pub id: String,
    /// That node's resolved scrolling parameters.
    pub props: ScrollProps,
    /// The viewport as far as it is known: `Exact` on an axis whose length
    /// is settled (always, at place time), the open offer otherwise. A
    /// [`ContainerRelative`](crate::tree::ContainerRelative) size reads it.
    pub viewport: SizeProposal,
    /// How far the scroll has moved its content, on each axis: zero while
    /// measuring, the clamped offsets it placed with while placing. A held
    /// point anchor reads it (`overlay_surface`).
    pub offset: crate::geom::Point,
}

/// The chain of `scroll` ancestors in force at one point in the walk,
/// innermost last.
///
/// Constructed empty and mutated only by [`LayoutCtx::within_scroll`] and
/// [`LayoutCtx::outside_scroll`], which bracket exactly one call each: no
/// container can push without popping.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScrollStack(Vec<ScrollFrame>);

impl ScrollStack {
    /// An empty stack: the walk starts outside every scroll container.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The innermost enclosing `scroll`, or `None` outside every scroll.
    #[must_use]
    pub fn innermost(&self) -> Option<&ScrollFrame> {
        self.0.last()
    }

    /// How many `scroll` containers enclose this point in the walk.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.0.len()
    }

    /// Every enclosing `scroll`, outermost first.
    #[must_use]
    pub fn frames(&self) -> &[ScrollFrame] {
        &self.0
    }
}

/// Everything a negotiation pass carries.
pub struct LayoutCtx<'a> {
    /// Content measurement boundary.
    pub content: &'a mut dyn ContentMeasure,
    /// Row materialization boundary.
    pub rows: &'a mut dyn RowSource,
    /// Memoized responses.
    pub cache: &'a mut MeasureCache,
    /// What each virtualized collection's rows measured on earlier frames,
    /// and the scroll shifts that keep their visible rows still
    /// ([`extents`]).
    pub extents: &'a mut RowExtents,
    /// The state snapshot this frame reads.
    pub state: &'a LayoutState,
    /// The theme snapshot in force for this frame.
    ///
    /// A container that reads a styling token resolves the name here, at the
    /// read site, rather than against some earlier resolution: the snapshot
    /// is immutable for the whole pass, so every read in one frame answers
    /// from the same theme. [`ThemeSnapshot`] is complete against its
    /// vocabulary by construction ([`crate::token::Theme::build`]), so a name
    /// an accepted tree may carry always resolves and no container needs a
    /// fallback branch.
    ///
    /// This is *not* the measure-cache key: [`LayoutCtx::key`] keys on
    /// `theme_rev`, which is the same fact as one comparable number.
    pub theme: &'a ThemeSnapshot,
    /// Theme snapshot revision in force.
    ///
    /// The revision of [`LayoutCtx::theme`] in a real host. It is a separate
    /// field because it is a separate job: a revision can key a cache and
    /// hash into a digest, and a snapshot can do neither.
    pub theme_rev: u64,
    /// Display scale.
    pub scale: Scale,
    /// The text scale in force where the walk currently is
    /// ([`crate::tree::Props::text_scale`]). Start it at [`Scale::ONE`]; the
    /// walk maintains it. It keys every measurement
    /// ([`LayoutCtx::key`]), so a node measured under one scale never
    /// answers for another.
    pub text_scale: Scale,
    /// The `scroll` ancestors of wherever the walk currently is. Start it
    /// empty; the walk maintains it.
    pub scroll: ScrollStack,
    /// The previous frame, when this pass is allowed to carry subtrees over
    /// from it. `None` is a full negotiation, which is what every caller
    /// outside [`crate::frame::petrify_with_memo`] wants.
    pub reuse: Option<reuse::ReuseState<'a>>,
    /// Where every node named by an [`Anchor::Node`] or [`Anchor::Sibling`]
    /// was placed, harvested before this pass's real walk, keyed by the
    /// canonical id the anchor resolved to.
    ///
    /// Start it empty ([`AnchorRects::new`]); [`place`] fills it at the root
    /// of the walk and clears it again for a tree that anchors nothing. It is
    /// a field on the context rather than a parameter threaded through the
    /// twelve container modules because it is exactly what this struct is
    /// for: everything one negotiation pass carries, available at the read
    /// site (`contracts/anchored-placement.md` §1 step 3).
    pub anchors: AnchorRects,
    /// Where one [`crate::frame::petrify`] spent its wall-clock time, when
    /// the host installed a clock. `None` costs nothing and records nothing.
    pub profile: Option<PhaseProfile>,
    /// What the placement walk learned about the containers that hold their
    /// overlays ([`crate::tree::Props::holds_overlays`]), and how many passes
    /// the last frame took to settle their room. Start it empty
    /// ([`hold::Holding::default`]); [`crate::frame::petrify`] maintains it.
    pub holding: hold::Holding,
}

/// The wall-clock split of one [`crate::frame::petrify`], in seconds.
///
/// This crate owns no clock, because a clock is a host fact (wasm has none
/// that `std` can read, and a driver steps its own). The host hands one in
/// as a plain function, and [`crate::frame::petrify`] reads it between its
/// phases. A pass that petrifies more than once (a focus correction places
/// the same tree again) adds into the same profile, so the numbers are the
/// pass's, not the last call's.
#[derive(Clone, Copy, Debug)]
pub struct PhaseProfile {
    /// Seconds since any fixed origin. Only differences are read.
    pub clock: fn() -> f64,
    /// Docked surfaces taken off the window.
    pub docks: f64,
    /// The measure walk from the root.
    pub measure: f64,
    /// The place walk, the anchor harvest included.
    pub place: f64,
    /// The text-selection pass over the finished list.
    pub resolve: f64,
    /// The Merkle subtree hashes and the frame digest.
    pub digest: f64,
}

impl PhaseProfile {
    /// An empty profile that reads `clock`.
    #[must_use]
    pub fn new(clock: fn() -> f64) -> Self {
        Self {
            clock,
            docks: 0.0,
            measure: 0.0,
            place: 0.0,
            resolve: 0.0,
            digest: 0.0,
        }
    }

    /// The five phases summed.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.docks + self.measure + self.place + self.resolve + self.digest
    }
}

impl LayoutCtx<'_> {
    /// The cache key for `path` under `proposal`.
    ///
    /// The scroll context is deliberately not part of the key: a node's key
    /// path already determines its ancestry, so two entries under the same
    /// `path` cannot have been measured under two different scroll frames.
    /// Content is not part of the key either — a changed node is invalidated
    /// by [`MeasureCache::apply`] once per frame rather than compared here on
    /// every lookup ([`ChangeSet`]).
    #[must_use]
    pub fn key(&self, path: &KeyPath, proposal: SizeProposal) -> MeasureKey {
        MeasureKey {
            node: path.id(),
            proposal,
            theme_rev: self.theme_rev,
            scale: self.scale,
            text_scale: self.text_scale,
        }
    }

    /// The innermost enclosing `scroll`, or `None` outside every scroll.
    #[must_use]
    pub fn enclosing_scroll(&self) -> Option<&ScrollFrame> {
        self.scroll.innermost()
    }

    /// The gap a styling token reference names, in logical units.
    ///
    /// The read a container performs on `props.spacing`,
    /// `props.column_spacing`, or `props.row_spacing`, resolved against the
    /// snapshot this pass carries. Absence answers
    /// [`crate::tree::props::DEFAULT_SPACING`].
    ///
    /// Here rather than free-standing so that a container never has to reach
    /// for a theme itself: [`LayoutCtx::theme`] is the theme for this frame,
    /// and taking the resolution through the context is what makes that true
    /// at the read site instead of true by convention.
    #[must_use]
    pub fn spacing(&self, reference: &Option<TokenName>) -> f32 {
        crate::tree::props::resolve_spacing(self.theme, reference)
    }

    /// The four content insets a styling token reference names, in logical
    /// units. [`LayoutCtx::spacing`] on four edges; absence answers
    /// [`crate::geom::Insets::NONE`].
    #[must_use]
    pub fn padding(&self, reference: &Option<InsetRefs>) -> Insets {
        crate::tree::props::resolve_insets(self.theme, reference)
    }

    /// What a flow container at `path` insets its children by: its declared
    /// padding, plus the overlay room in force when it holds its overlays
    /// ([`crate::tree::Props::holds_overlays`], [`hold`]).
    ///
    /// The one read `stack`, `grid` and `overlay` take in both `measure` and
    /// `place`, so a holder's room grows its measured size and moves its
    /// content by the same amount. A node that holds nothing pays one flag
    /// read; the id is built only for a holder while some room is in force.
    #[must_use]
    pub fn insets(&self, node: &ViewNode, path: &KeyPath) -> Insets {
        let padding = self.padding(&node.props.padding);
        if node.props.holds_overlays != Some(true) || !self.cache.has_rooms() {
            return padding;
        }
        let id = path.id();
        // While the walk places this holder, the room it can spend; while
        // anything measures it, the room it asks for.
        let room = self
            .holding
            .laying_out(&id)
            .unwrap_or_else(|| self.cache.room(&id));
        Insets {
            top: padding.top + room.top,
            right: padding.right + room.right,
            bottom: padding.bottom + room.bottom,
            left: padding.left + room.left,
        }
    }

    /// Run `f` with `frame` as the innermost enclosing scroll.
    ///
    /// The push and the pop bracket one call with nothing between them, so
    /// there is no early return, no `?`, and no conditional that can leave
    /// the stack unbalanced. (A panic escaping `f` unwinds out of the whole
    /// negotiation pass, which drops the context, so an unbalanced stack is
    /// not observable there either.)
    pub fn within_scroll<R>(&mut self, frame: ScrollFrame, f: impl FnOnce(&mut Self) -> R) -> R {
        self.scroll.0.push(frame);
        let answer = f(self);
        self.scroll.0.pop();
        answer
    }

    /// Run `f` with no enclosing scroll at all.
    ///
    /// A `surface` floats free of its ancestors' flow, and that includes
    /// their scrolling: it is anchored in viewport coordinates and is not
    /// moved by an ancestor `scroll`'s offset (`layout::overlay_surface`).
    /// A list inside a popup is therefore not virtualized against the panel
    /// the popup was declared in. Bracketed the same way as
    /// [`LayoutCtx::within_scroll`].
    pub fn outside_scroll<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let saved = std::mem::take(&mut self.scroll);
        let answer = f(self);
        self.scroll = saved;
        answer
    }
}

/// Where one node an [`Anchor::Node`] names was placed.
///
/// Both halves of what the harvest walk records
/// (`contracts/anchored-placement.md` §1 step 2): the rect the anchor node
/// took, and the clip that was in force over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnchorRect {
    /// The anchor node's own placed rect.
    pub rect: Rect,
    /// The clip in force over it — the chain of every `scroll` and every
    /// clipped container between the anchor and the root.
    pub clip: Rect,
}

impl AnchorRect {
    /// The part of the anchor a surface is placed against: the rect, narrowed
    /// to the clip over it.
    ///
    /// A row scrolled half out of its viewport is anchored to the half that
    /// is on screen, not to the whole row: a tooltip that pointed at the
    /// hidden half would point past the edge of the list at nothing. A row
    /// scrolled entirely out collapses to a zero-extent rect on the clip's
    /// boundary — still a determinate place, and the surface still lands
    /// against the edge of the container the anchor went out of, which is the
    /// nearest honest answer available.
    #[must_use]
    pub fn visible(self) -> Rect {
        self.rect.intersect(self.clip)
    }
}

/// The anchor rects one pass resolves node anchors against, keyed by
/// canonical id, plus the pruning set in force while they are being
/// harvested.
///
/// Ordered, and it has to be: `contracts/anchored-placement.md` §7 requires
/// the harvest-to-place hand-off be order-independent, and a hash-keyed map
/// here would make iteration order a nondeterminism bug that only some runs
/// would show. `BTreeMap` iterates in key order on every target, which is
/// the same reason `frame::digest` hashes the token map out of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorRects {
    rects: BTreeMap<String, AnchorRect>,
    /// Every id the harvest walk may descend into: the anchor targets and
    /// their ancestors. `None` outside a harvest walk, which is what makes
    /// [`AnchorRects::pruned`] free on the real walk.
    harvest: Option<BTreeSet<String>>,
}

impl AnchorRects {
    /// Empty: nothing harvested, no harvest walk running.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the node with canonical id `id` was placed, if the harvest
    /// reached it.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<AnchorRect> {
        self.rects.get(id).copied()
    }

    /// How many anchors were harvested. Zero for every tree that declares no
    /// [`Anchor::Node`] at all.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rects.len()
    }

    /// Whether nothing was harvested.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// Whether the walk should stop here: true only inside a harvest walk,
    /// and only for a subtree holding no anchor target
    /// (`contracts/anchored-placement.md` §1 step 2, "MUST prune into a
    /// subtree only when it contains a `T` member").
    ///
    /// The real walk answers `false` without building an id at all, which is
    /// what "a tree with no anchors pays nothing" means in practice.
    fn pruned(&self, path: &KeyPath) -> bool {
        match &self.harvest {
            None => false,
            Some(keep) => !keep.contains(&path.id()),
        }
    }
}

/// `outer` multiplied by a declared [`crate::tree::Props::text_scale`], or
/// `outer` unchanged when the product is not a usable scale. The one rule
/// both walks apply, so a measure and a placement never disagree on it.
fn compose_text_scale(outer: Scale, factor: f32) -> Scale {
    Scale::new(outer.factor() * factor).unwrap_or(outer)
}

/// The rect, paint order, clip, and opacity a parent gives one child, and
/// the window every slot in the walk descends from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// Where the child goes, logical units.
    pub rect: Rect,
    /// Paint order.
    pub z: i32,
    /// The clip in force.
    pub clip: Rect,
    /// Cumulative opacity in `[0, 1]`.
    pub opacity: f32,
    /// The rect the *root* of this walk was placed into: the frame's
    /// viewport, in a frame from [`crate::frame::petrify`].
    ///
    /// Carried unchanged through every [`Slot::with_rect`] and
    /// [`Slot::clipped_to`] on the way down, so a `surface` at any depth can
    /// read the one rect a floating box is placed against
    /// (`contracts/anchored-placement.md` §4, "V is the window"). It is a
    /// field on the slot rather than on [`LayoutCtx`] because it is a fact
    /// about *this walk from this root*: a walk begun on a subtree, which
    /// this crate's own tests do, has that subtree's rect as its window, and
    /// nothing on the context would know the difference. Being on the slot
    /// also makes it part of the reuse test's slot equality for free — a
    /// resized window changes every slot, and a surface centred in the old
    /// window is never carried over into the new one.
    pub window: Rect,
    /// Whether the nearest enclosing [`Reveal::Group`] is engaged, or `None`
    /// outside every group. Written by the dispatcher at a group; read by it
    /// at a [`Reveal::WithGroup`] node. See [`Reveal`].
    ///
    /// On the slot rather than on [`LayoutCtx`] for the reason
    /// [`Slot::window`] is: slot equality is the reuse test, so a group whose
    /// engagement moved offers every child a different slot and no
    /// carried-over descendant keeps the reveal it was placed with.
    pub group_engaged: Option<bool>,
    /// Whether this slot sits inside a concealed [`Reveal::WithGroup`]
    /// subtree. Cumulative like [`Slot::opacity`]: once set, every
    /// descendant's slot carries it. The sink projects it onto
    /// [`crate::frame::PlacementSemantics::concealed`].
    pub concealed: bool,
    /// The text scale in force ([`crate::tree::Props::text_scale`]),
    /// cumulative like [`Slot::opacity`]: each declaration on the way down
    /// multiplies it.
    ///
    /// On the slot for the reason [`Slot::group_engaged`] is: slot equality
    /// is the reuse test, so a subtree whose ancestor changed its scale is
    /// offered a different slot and is placed again, even when its own
    /// `Arc` did not move. A carried-over subtree keeps the text size it
    /// was placed with, which is exactly the stale picture that test exists
    /// to refuse.
    pub text_scale: Scale,
}

impl Slot {
    /// A slot filling `rect` with no clipping beyond it, as the window.
    #[must_use]
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            z: 0,
            clip: rect,
            opacity: 1.0,
            window: rect,
            group_engaged: None,
            concealed: false,
            text_scale: Scale::ONE,
        }
    }

    /// This slot with the text scale multiplied by `factor`
    /// ([`crate::tree::Props::text_scale`]). A factor that is not finite
    /// and positive leaves it alone; acceptance refuses one before a walk
    /// ever sees it.
    #[must_use]
    pub fn text_scaled(self, factor: f32) -> Self {
        Self {
            text_scale: compose_text_scale(self.text_scale, factor),
            ..self
        }
    }

    /// This slot as one engagement group offers it to its children: the
    /// group's own engagement replaces whatever an outer group carried.
    #[must_use]
    pub fn engaged(self, engaged: bool) -> Self {
        Self {
            group_engaged: Some(engaged),
            ..self
        }
    }

    /// This slot concealed: opacity zero, so the subtree paints nothing
    /// through the path every fade already takes, and
    /// [`Slot::concealed`] set, so hit testing passes through it. Layout is
    /// untouched; the subtree keeps its box.
    #[must_use]
    pub fn concealed(self) -> Self {
        Self {
            opacity: 0.0,
            concealed: true,
            ..self
        }
    }

    /// This slot moved to `rect`, keeping z, clip, and opacity.
    #[must_use]
    pub fn with_rect(self, rect: Rect) -> Self {
        Self { rect, ..self }
    }

    /// This slot with the clip narrowed to the intersection with `clip`.
    #[must_use]
    pub fn clipped_to(self, clip: Rect) -> Self {
        Self {
            clip: self.clip.intersect(clip),
            ..self
        }
    }

    /// This slot with the clip *replaced* by `clip`, discarding whatever
    /// the ancestry had narrowed it to.
    ///
    /// Only a `surface` wants this. Every flow container narrows
    /// ([`Slot::clipped_to`]) because its children live inside its
    /// ancestors' boxes; a surface's children live inside the surface's own
    /// placed rect, which is placed against the window and may lie wholly
    /// outside the card that declared it. Carrying the card's clip down into
    /// a modal's content would clip the modal's buttons to a card they are
    /// not in.
    #[must_use]
    pub fn with_clip(self, clip: Rect) -> Self {
        Self { clip, ..self }
    }

    /// This slot with `z` added to the paint order.
    #[must_use]
    pub fn above(self, z: i32) -> Self {
        Self {
            z: self.z.saturating_add(z),
            ..self
        }
    }

    /// This slot with opacity multiplied by `factor`.
    #[must_use]
    pub fn faded(self, factor: f32) -> Self {
        Self {
            opacity: (self.opacity * factor).clamp(0.0, 1.0),
            ..self
        }
    }
}

/// Measure `node` under `proposal`.
///
/// Applies the node's own constraints to whatever its kind answers, and
/// memoizes the result. `path` is the walk's key path: it is pushed and popped
/// here, so a caller passes the *parent's* path.
///
/// A `surface` answers zero, constraints notwithstanding. It floats
/// (`overlay_surface`'s module doc): its box is sized in [`place`] from its
/// own content and placed against the window, so it takes no room in the
/// flow of whatever stack or grid declares it — an open menu does not push
/// the paragraph under its trigger down by its own height, and a modal
/// declared inside a card leaves no hole in the card. Its constraints bound
/// that floating box, not a flow footprint, which is why they are not
/// applied here: a scrim asking for more than the window would otherwise
/// report that request to its parent.
pub fn measure(
    node: &ViewNode,
    ctx: &mut LayoutCtx<'_>,
    path: &mut KeyPath,
    proposal: SizeProposal,
) -> Size {
    if node.kind == NodeKind::Surface {
        return Size::ZERO;
    }
    path.push(node.key.clone());
    // The node's own text scale is in force for itself and everything under
    // it, and so is part of its own key: the same multiplication
    // `place_node` applies to the slot.
    let outer_text_scale = ctx.text_scale;
    if let Some(factor) = node.props.text_scale {
        ctx.text_scale = compose_text_scale(outer_text_scale, factor);
    }
    let (proposal, relative) = container_relative(node, ctx, proposal);
    let cap = char_cap(node, ctx, outer_text_scale);
    let proposal = match (cap, proposal.horizontal) {
        (Some(cap), Proposal::Exact(offer)) if offer > cap => {
            proposal.with_axis(crate::geom::Axis::Horizontal, Proposal::Exact(cap))
        }
        _ => proposal,
    };
    let key = ctx.key(path, proposal);
    let answer = if let Some(hit) = ctx.cache.peek(&key) {
        hit
    } else {
        let mut raw = measure_kind(node, ctx, path, proposal);
        if let Some((axis, length)) = relative {
            raw = Size::from_axes(axis, length, raw.along(axis.cross()));
        }
        if let Some(cap) = cap {
            raw.w = match proposal.horizontal {
                Proposal::Exact(offer) => offer.max(0.0),
                _ => raw.w,
            }
            .min(cap);
        }
        let clamped = node.constraints.clamp_size(raw).sane();
        ctx.cache.insert(key, clamped);
        clamped
    };
    ctx.text_scale = outer_text_scale;
    path.pop();
    answer
}

/// Place `node` into `slot`, emitting one placement for it and for every node
/// under it. `path` is pushed and popped here, as in [`measure`].
///
/// At the root of a walk — `path` empty, which is what
/// [`crate::frame::petrify`] hands in and what nothing below the root ever
/// can, since this function pushes and pops exactly one key per node — the
/// anchor rects are harvested first ([`harvest_anchor_rects`]). Every
/// recursive call arrives with a non-empty path, so the harvest runs once per
/// frame and the containers below know nothing about it.
pub fn place(
    node: &ViewNode,
    ctx: &mut LayoutCtx<'_>,
    path: &mut KeyPath,
    slot: Slot,
    sink: &mut dyn PlacementSink,
) {
    if path.is_empty() {
        harvest_anchor_rects(node, ctx, slot);
    }
    place_node(node, ctx, path, slot, sink);
}

/// Every canonical id a node anchor in this tree names — an
/// [`Anchor::Node`]'s `id` as declared, an [`Anchor::Sibling`]'s key
/// resolved against its surface's parent path ([`Anchor::target_id`]) — and
/// how deeply anchored surfaces nest around those ids.
///
/// The depth is the count of *anchored* surfaces enclosing an anchor target,
/// maximised over the targets: a target inside an `Anchor::Viewport` surface
/// adds nothing, because such a surface is placed without reference to any
/// other node and so is already correct in the first harvest walk. This is
/// the `d` of `contracts/anchored-placement.md` §1 step 4, and it is computed
/// from the tree, never from a previous frame.
///
/// Related to `tree::validate`'s own anchor walk but not the same question:
/// that one asks whether the anchors can be resolved at all, and its refusals
/// are what let this one assume every target exists and no chain loops.
fn anchor_targets(root: &ViewNode) -> (BTreeSet<String>, usize) {
    fn walk(
        node: &ViewNode,
        path: &mut KeyPath,
        surfaces_above: usize,
        targets: &mut BTreeSet<String>,
        enclosure: &mut BTreeMap<String, usize>,
    ) {
        path.push(node.key.clone());
        // `path` is this node's own full path, the context a sibling anchor
        // resolves against; a node anchor's id is taken as declared.
        let anchored = match node
            .props
            .anchor
            .as_ref()
            .and_then(|anchor| anchor.target_id(path))
        {
            Some(id) => {
                targets.insert(id);
                true
            }
            None => false,
        };
        // A surface counts its *own* anchor, not only its ancestors': a
        // surface anchored directly to another anchored surface's rect needs
        // that surface placed first, exactly as one anchored to a node inside
        // it does. Counting only ancestors here left that case on one walk,
        // resolving against a rect the first walk had centred in the viewport.
        let own = surfaces_above + usize::from(anchored);
        if own > 0 {
            enclosure.insert(path.id(), own);
        }
        for child in &node.children {
            walk(child, path, own, targets, enclosure);
        }
        path.pop();
    }

    let mut targets = BTreeSet::new();
    let mut enclosure = BTreeMap::new();
    walk(root, &mut KeyPath::root(), 0, &mut targets, &mut enclosure);
    let depth = targets
        .iter()
        .filter_map(|id| enclosure.get(id).copied())
        .max()
        .unwrap_or(0);
    (targets, depth)
}

/// Place the anchor set into `ctx.anchors`, so the real walk below can
/// resolve every node anchor ([`Anchor::Node`] or [`Anchor::Sibling`])
/// against a rect that exists.
///
/// This is `contracts/anchored-placement.md` §1 end to end. `1 + d` pruned
/// walks run, each seeded by the one before it, where `d` is the surface-
/// anchor nesting depth [`anchor_targets`] reads off the tree. A tree that
/// names no anchor runs none of them and the pass costs one walk of the tree
/// to find that out.
///
/// Two things it deliberately does not do. It does not read a placement back
/// out of the sink mid-walk — the harvest is a whole extra walk precisely so
/// that every anchor is answered the same way, rather than only those that
/// happen to be placed before the surface asking. And it does not consult the
/// memo: the reuse cursor is set aside for the duration, because a harvested
/// rect that came from the previous frame would be exactly the stale answer
/// §6 exists to prevent. The measure cache *is* shared, which is what keeps
/// this from being a second measurement pass — the harvest warms it and the
/// real walk reads it back.
///
/// One cost this does pay, named rather than hidden: [`RowSource::rows`] is
/// not cached, so a `collection` on the path to an anchor is materialized
/// once per harvest walk as well as once for the real walk. That is safe by
/// that trait's own contract — "a `collection` re-fetches its rows every
/// frame" — and it is bounded by the pruning, which descends into a
/// collection only when the anchor is inside it. A host whose row source is
/// expensive and whose anchors live inside lists pays for it, and the fix
/// there is the caching the trait already invites, not a second cache here.
fn harvest_anchor_rects(root: &ViewNode, ctx: &mut LayoutCtx<'_>, slot: Slot) {
    ctx.anchors = AnchorRects::new();
    let (targets, depth) = anchor_targets(root);
    if targets.is_empty() {
        return;
    }

    // Every id the walk is allowed to descend into: the targets, and the
    // ancestors it has to pass through to reach them.
    let mut keep: BTreeSet<String> = BTreeSet::new();
    for id in &targets {
        keep.extend(KeyPath::ancestor_ids(id));
        keep.insert(id.clone());
    }
    let mut keep = Some(keep);

    let held = ctx.reuse.take();
    for _ in 0..=depth {
        ctx.anchors.harvest = keep.take();
        let mut sink = PlacementList::new();
        place_node(root, ctx, &mut KeyPath::root(), slot, &mut sink);
        keep = ctx.anchors.harvest.take();
        ctx.anchors.rects = sink
            .as_slice()
            .iter()
            .filter(|p| targets.contains(&p.id))
            .map(|p| {
                (
                    p.id.clone(),
                    AnchorRect {
                        rect: p.rect,
                        clip: p.clip,
                    },
                )
            })
            .collect();
    }
    ctx.reuse = held;
}

/// `slot` after this node's own part in engagement reveal ([`Reveal`]).
///
/// A group writes its engagement onto the slot its children inherit; a
/// revealed node conceals itself and its subtree while the group above it is
/// not engaged. Run by the dispatcher, once per node, so the twelve kinds
/// cannot disagree on it. `path` is this node's own path.
///
/// A [`Reveal::WithGroup`] node with no group above it is concealed, but
/// `tree::validate` refuses that tree, so layout never sees one.
fn reveal_slot(node: &ViewNode, state: &LayoutState, path: &KeyPath, slot: Slot) -> Slot {
    match node.reveal {
        Reveal::Always => slot,
        Reveal::Group => slot.engaged(group_engaged(node, &path.id(), state)),
        Reveal::WithGroup if slot.group_engaged == Some(true) => slot,
        Reveal::WithGroup => slot.concealed(),
    }
}

/// Whether the engagement group `node`, placed at `id`, is engaged under
/// `state`: the pointer or focus is on a node whose **nearest** group is this
/// one, or the group declares itself selected. See [`Reveal`].
///
/// Read from the same snapshot [`semantics_of`] reads `hovered` and
/// `focused` from, so the reveal and the hover look of one frame cannot
/// disagree.
#[must_use]
pub fn group_engaged(node: &ViewNode, id: &str, state: &LayoutState) -> bool {
    let engages = |named: &Option<String>| {
        named
            .as_deref()
            .is_some_and(|named| nearest_group_of(node, id, named))
    };
    node.semantics.selected || engages(&state.hovered) || engages(&state.focused)
}

/// Whether the group `group`, placed at `id`, is the nearest
/// [`Reveal::Group`] at or above the node `named`.
///
/// Nearest wins, as a nested list row expects: the pointer on a child row
/// shows the child's actions and not its parent's. The walk follows
/// `named`'s key path down `group`'s own children and answers `false` at the
/// first group it meets on the way, `named` itself included.
///
/// A collection's rows are not children in the tree; its
/// [`RowSource`] makes them during placement. A path that goes into one
/// leaves the walk there, so an inner group inside a collection row does not
/// take engagement from a group above the collection. Both engage.
fn nearest_group_of(group: &ViewNode, id: &str, named: &str) -> bool {
    if !KeyPath::is_at_or_under(named, id) {
        return false;
    }
    let (Some(target), Some(here)) = (KeyPath::parse(named), KeyPath::parse(id)) else {
        return false;
    };
    let mut node = group;
    for key in &target.segments()[here.len()..] {
        let Some(child) = node.children.iter().find(|child| child.key == *key) else {
            return true;
        };
        if child.reveal == Reveal::Group {
            return false;
        }
        node = child;
    }
    true
}

/// [`place`] below the root: no harvest, and the harvest walk's own pruning.
/// A pinned node's slot ([`crate::tree::Props::pinned`]): moved along the
/// enclosing two-axis scroll's cross axis just far enough that its leading
/// edge is not carried past the clip's. Derived from geometry, like every
/// other offset under a scroll: the distance from the clip to the rect is
/// the offset that reached it.
fn pin(slot: Slot, scroll: Option<&ScrollFrame>) -> Slot {
    let Some(frame) = scroll.filter(|frame| frame.props.cross_scroll) else {
        return slot;
    };
    let shift = match frame.props.axis.cross() {
        Axis::Horizontal => (slot.clip.x - slot.rect.x).max(0.0),
        Axis::Vertical => (slot.clip.y - slot.rect.y).max(0.0),
    };
    if shift <= 0.0 {
        return slot;
    }
    let mut rect = slot.rect;
    match frame.props.axis.cross() {
        Axis::Horizontal => rect.x += shift,
        Axis::Vertical => rect.y += shift,
    }
    Slot { rect, ..slot }
}

/// `v`, or `0` when it is not finite.
fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn place_node(
    node: &ViewNode,
    ctx: &mut LayoutCtx<'_>,
    path: &mut KeyPath,
    slot: Slot,
    sink: &mut dyn PlacementSink,
) {
    path.push(node.key.clone());
    if ctx.anchors.pruned(path) {
        path.pop();
        return;
    }
    let slot = match node.props.opacity {
        Some(o) => slot.faded(o),
        None => slot,
    };
    let slot = match node.props.z {
        Some(z) => slot.above(z),
        None => slot,
    };
    let slot = if node.props.pinned == Some(true) {
        pin(slot, ctx.enclosing_scroll())
    } else {
        slot
    };
    let slot = reveal_slot(node, ctx.state, path, slot);
    let slot = match node.props.text_scale {
        Some(factor) => slot.text_scaled(factor),
        None => slot,
    };
    // Clip to the placed rect first, then move: a clipped node's own offset
    // slides its content inside the box it was given, as SwiftUI's
    // `.offset(...).clipped()` on a parent and child does.
    let slot = if node.props.clipped == Some(true) {
        slot.clipped_to(slot.rect)
    } else {
        slot
    };
    let slot = match node.props.offset {
        Some([dx, dy]) => {
            let (dx, dy) = (finite_or_zero(dx), finite_or_zero(dy));
            slot.with_rect(crate::geom::Rect::new(
                slot.rect.x + dx,
                slot.rect.y + dy,
                slot.rect.w,
                slot.rect.h,
            ))
        }
        None => slot,
    };

    // Can this whole subtree be carried over from the previous frame? The
    // tests run cheapest-first, and the dirty scan runs last because it is
    // the only one that has to build this node's id, which allocates. A pass
    // with no memo skips all of it.
    let counterpart = ctx
        .reuse
        .as_mut()
        .and_then(|state| state.counterpart(&node.key));
    if let (Some(state), Some((old_node, old_index))) = (ctx.reuse.as_ref(), counterpart)
        && state.reusable(node, old_node, old_index, slot)
        && !state.dirty(&path.id())
    {
        let sub = state.subtree(old_index);
        let len = sub.placements.len();
        sink.reuse_subtree(sub);
        if let Some(state) = ctx.reuse.as_mut() {
            state.note_reuse(len);
        }
        path.pop();
        return;
    }
    // Every container pushes its own placement before any child's, so the
    // index the dispatcher noted before the call is this node's. Attaching
    // here rather than inside each container means no container has to
    // remember to carry paint content, and the twelve kinds cannot drift
    // apart on what "carrying" means.
    let index = sink.len();
    if let Some(state) = ctx.reuse.as_mut() {
        state.note_replaced();
        state.enter(counterpart);
    }
    // Whatever this container measures while it places its children is
    // measured under the scale its slot carries. Restored after, because a
    // sibling's slot carries its own.
    let outer_text_scale = std::mem::replace(&mut ctx.text_scale, slot.text_scale);
    // A holder opens an entry its overlays add their rects to (`hold`), on
    // every walk, so a harvest lays its content out exactly as the real walk
    // does; only the real walk keeps a record. The room in force is spent
    // only as far as the parent gave the holder slack for it: a parent that
    // pins the holder's size gets the content at its natural size and the
    // overlay is passed out to the next holder.
    let holds = holds_overlays(node);
    if holds {
        let id = path.id();
        let room = ctx.cache.room(&id);
        let real = ctx.anchors.harvest.is_none();
        let padding = ctx.padding(&node.props.padding);
        ctx.holding
            .enter(id, slot.rect, slot.clip, padding, room, real);
        if room != Insets::NONE {
            let spend = room_to_spend(node, ctx, path, room, slot.rect.size());
            ctx.holding.lay_out_with(spend);
        }
    }
    let caret = place_kind(node, ctx, path, slot, sink);
    if holds {
        ctx.holding.leave();
    }
    ctx.text_scale = outer_text_scale;
    if let Some(state) = ctx.reuse.as_mut() {
        state.leave();
    }
    if sink.len() > index {
        debug_assert_eq!(
            sink.placed()[index].id,
            path.id(),
            "a container must push its own placement before its children's"
        );
        let mut content = paint_content_of(node);
        // The text scale is a fact about where the node sits, not about the
        // node, so the walk writes it, as it writes the caret below. The
        // painter shapes from it and the digest hashes it.
        if let Some(text) = content.text.as_mut() {
            text.scale = slot.text_scale;
            // `keep_in_view` is answered against the box this walk just
            // gave the text, so it reads the placement, not the tree.
            if let Some(keep) = node.props.keep_in_view.clone() {
                let width = sink.placed()[index].rect.w;
                keep_in_view(text, keep, width, ctx.content);
            }
        }
        // The resolved side of an anchored surface is not knowable to an
        // author and not derivable from the tree — only the ladder that just
        // ran knows which way the box flipped — so this is the one payload
        // member the placement pass hands the dispatcher rather than the
        // other way round (`contracts/anchored-placement.md` §5).
        content.caret = caret;
        // `PaintContent::selection` is deliberately *not* written here. It
        // used to be, back when a selection lived in one node and this walk
        // could answer for it by comparing an id. A selection that runs from
        // one node to another cannot be answered node by node: whether this
        // run is inside the span depends on placements this walk has not
        // reached yet. `crate::layout::selection::resolve` answers once the
        // list is complete, and `crate::frame::petrify` calls it.
        if !content.is_empty() {
            sink.attach(index, content);
        }
        // The offer, not the answer. Noted after the subtree is complete so
        // that a container cannot forget it, and noted here rather than in
        // `place_kind` so the twelve kinds cannot disagree about whether
        // "the slot" means before or after this node's own opacity and z.
        sink.note_slot(index, slot);
    }
    path.pop();
}

/// How much of `room` the holder `node` can spend in a slot of `given`:
/// what is left after its content at its natural size, on each axis
/// ([`hold::spendable`]).
///
/// The content is measured with no room, which is what the walk has in
/// force for the holder it just entered. Its width is its natural width;
/// its height is its height at the width left once the room across is
/// spent, so content that wraps is measured wrapped. Unclamped and
/// uncached: the holder's own constraints and its cached sizes are what
/// it asked for with the room, not what its content needs without it.
/// Runs only for a holder with room in force.
fn room_to_spend(
    node: &ViewNode,
    ctx: &mut LayoutCtx<'_>,
    path: &mut KeyPath,
    room: Insets,
    given: Size,
) -> Insets {
    let natural = measure_kind(node, ctx, path, SizeProposal::unspecified());
    let across = hold::spendable(room, given, natural);
    let width = (given.w - across.left - across.right).max(0.0);
    let wrapped = measure_kind(
        node,
        ctx,
        path,
        SizeProposal {
            horizontal: Proposal::Exact(width),
            vertical: Proposal::Unspecified,
        },
    );
    hold::spendable(room, given, Size::new(natural.w, wrapped.h))
}

/// Whether `node` holds its overlays: it declares
/// [`crate::tree::Props::holds_overlays`] and is a kind that reads its
/// insets through [`LayoutCtx::insets`].
pub(crate) fn holds_overlays(node: &ViewNode) -> bool {
    node.props.holds_overlays == Some(true)
        && matches!(
            node.kind,
            NodeKind::Stack | NodeKind::Grid | NodeKind::Overlay
        )
}

/// What a word may start after besides whitespace, for
/// [`Props::keep_in_view`]'s cut: the brackets and quotes that open one.
const OPENERS: &str = "([{<\"'`";

/// The one glyph a dropped start draws ([`Props::keep_in_view`]).
const HEAD_ELLIPSIS: &str = "…";

/// Drop the start of one line of `text` so the bytes `keep` show in
/// `width` ([`Props::keep_in_view`]).
///
/// Nothing changes when the line ends `keep` inside the box, with room for
/// the end's `…` when more follows under [`TextWrap::Ellipsis`]. Otherwise
/// the cut is the earliest word start at or before `keep.start` from which
/// `…` plus the line up to `keep.end` (and that end `…`) fits; with no such start the cut is
/// `keep.start`. A word start is a byte after whitespace or after an
/// opening bracket or quote ([`OPENERS`]). Positions come from the measurer's own
/// shaping (`ContentMeasure::fragments`), so the cut follows the real glyph
/// widths at the scale in force. The runs move with the text, and the `…`
/// takes the ink of the run it replaces, with no underline, strike or band.
fn keep_in_view(
    text: &mut TextPaint,
    keep: std::ops::Range<usize>,
    width: f32,
    measure: &mut dyn ContentMeasure,
) {
    let line = text.text.as_str();
    let end = keep.end.min(line.len());
    let start = keep.start.min(end);
    if !line.is_char_boundary(start) || !line.is_char_boundary(end) || start == 0 {
        return;
    }
    let ellipsis = measure
        .text(&TextRequest {
            text: HEAD_ELLIPSIS,
            style: text.style.as_deref(),
            wrap: TextWrap::Clip,
            max_lines: Some(1),
            available_width: None,
            runs: TextRuns::Plain,
            text_scale: text.scale,
        })
        .size
        .w;
    let request = TextRequest {
        text: line,
        style: text.style.as_deref(),
        wrap: TextWrap::Clip,
        max_lines: Some(1),
        available_width: None,
        runs: TextRuns::Frame(&text.runs),
        text_scale: text.scale,
    };
    let mut x_of = |byte: usize| -> f32 {
        if byte == 0 {
            return 0.0;
        }
        measure
            .fragments(&request, 0..byte)
            .iter()
            .map(|r| r.right())
            .fold(0.0, f32::max)
    };
    // A line that fits whole draws no `…` at either end. Checked first, as
    // a box that hugs its text is exactly the line's width, and the end
    // `…` below is wider than a short tail it would never replace.
    if x_of(line.len()) <= width {
        return;
    }
    // What follows the range ellipsizes at the end, and that `…` needs its
    // own room after the range, or it eats the range's last glyphs.
    let tail = if end < line.len() && text.wrap == TextWrap::Ellipsis {
        ellipsis
    } else {
        0.0
    };
    let reach = x_of(end) + tail;
    if reach <= width {
        return;
    }
    // Word starts up to the range: after whitespace or an opening bracket
    // or quote, never on whitespace. Not after `.`, `:` or `-`, which join
    // a path, a file name or a word a reader takes as one.
    let starts: Vec<usize> = line
        .char_indices()
        .take_while(|&(i, _)| i <= start)
        .map(|(i, _)| i)
        .filter(|&i| {
            i > 0
                && line[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_whitespace() || OPENERS.contains(c))
                && !line[i..].starts_with(char::is_whitespace)
        })
        .collect();
    // The earliest start whose remainder fits: the starts are in order and
    // their x only grows, so a binary search finds it.
    let need = reach + ellipsis - width;
    let (mut lo, mut hi) = (0usize, starts.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if x_of(starts[mid]) >= need {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let cut = starts.get(lo).copied().unwrap_or(start);
    let shown = format!("{HEAD_ELLIPSIS}{}", &line[cut..]);
    let mut runs = Vec::with_capacity(text.runs.len() + 1);
    if !text.runs.is_empty() {
        let mut at = 0usize;
        for run in &text.runs {
            let run_end = at + run.len;
            if run_end > cut {
                if runs.is_empty() {
                    runs.push(TextRunPaint {
                        len: HEAD_ELLIPSIS.len(),
                        underline: false,
                        strike: false,
                        background: None,
                        ..run.clone()
                    });
                }
                let len = run_end - at.max(cut);
                if len > 0 {
                    runs.push(TextRunPaint { len, ..run.clone() });
                }
            }
            at = run_end;
        }
    }
    text.text = shown;
    // Marks were placed against the whole line; a head-cut line is a
    // different string.
    text.marks.clear();
    text.runs = runs;
}

/// What this node draws, beyond its rect.
///
/// Derived from the tree and from nothing else, because the placement
/// deliberately holds only what the digest hashes
/// (`contracts/frame-identity.md`).
///
/// Interaction state does **not** enter here. A node that binds `background`
/// and `background@hover` hands both to the painter, and
/// `crate::token::resolve_slot` chooses between them at paint time from the
/// placement's own flags (`contracts/interaction-state.md` §4). Resolving
/// early would make this content differ by hover — an interaction state
/// leaking into the placement stream — and Carbon names combinations rather
/// than layering them, so `background@selected-hover` has to stay reachable
/// as its own key rather than being folded away.
#[must_use]
pub fn paint_content_of(node: &ViewNode) -> PaintContent {
    let props = &node.props;
    // `own` says the painted string is the node's own `props.text`, which is
    // the string `props.runs` were measured against and accepted against. An
    // `input` falling back to its placeholder paints a different string, and
    // a run list carried onto that would colour the wrong bytes.
    let (text, own) = match node.kind {
        NodeKind::Text => (Some(props.text.clone().unwrap_or_default()), true),
        // An empty field draws its placeholder, which is why the placeholder
        // is what gets painted rather than the empty string.
        NodeKind::Input => match props.text.as_deref() {
            Some(t) if !t.is_empty() => {
                // A password field keeps the secret in `props.text` and
                // paints bullets. `semantics.value == "password"` is the
                // hidden state; `"password-shown"` paints the secret.
                // Runs are dropped: a bullet string is not the bytes the
                // runs were measured against.
                if node.semantics.value.as_deref() == Some("password") {
                    (Some("•".repeat(t.chars().count())), false)
                } else {
                    (Some(t.to_owned()), true)
                }
            }
            _ => (Some(props.placeholder.clone().unwrap_or_default()), false),
        },
        _ => (None, false),
    };
    let (selection, insertion) = field_cursor(node, text.as_deref(), own);
    // A plain field is one clipped line: the rule `leaf::measure` applies,
    // so the painter draws the line the walk measured. `TextWrap`'s default
    // is Wrap, and painting a field with it wrapped a long query under its
    // own well while the well kept one line's height.
    let (wrap, max_lines) = match node.kind {
        NodeKind::Input => {
            let wrap = props.wrap.unwrap_or(TextWrap::Clip);
            let max_lines = match props.max_lines {
                Some(n) => Some(n),
                None if wrap == TextWrap::Wrap => None,
                None => Some(1),
            };
            (wrap, max_lines)
        }
        _ => (props.wrap.unwrap_or_default(), props.max_lines),
    };
    PaintContent {
        text: text.map(|text| TextPaint {
            marks: if own && node.kind == NodeKind::Text {
                text_marks(&props.marks, &text)
            } else {
                Vec::new()
            },
            text,
            style: props.style.as_ref().map(|t| t.as_str().to_owned()),
            // The walk writes the scale in force (`place_node`); a node
            // read on its own is at the theme's size.
            scale: Scale::ONE,
            wrap,
            max_lines,
            runs: if own {
                props
                    .runs
                    .iter()
                    .map(|run| TextRunPaint {
                        len: run.len,
                        foreground: run.foreground.as_ref().map(|n| n.as_str().to_owned()),
                        underline: run.underline,
                        strike: run.strike,
                        background: run.background.as_ref().map(|n| n.as_str().to_owned()),
                        weight: run.weight,
                        italic: run.italic,
                        code: run.code,
                    })
                    .collect()
            } else {
                Vec::new()
            },
        }),
        image: match node.kind {
            NodeKind::Image => props.image.clone(),
            _ => None,
        },
        custom: match node.kind {
            NodeKind::Custom => props.custom_kind.clone(),
            _ => None,
        },
        custom_key: match node.kind {
            NodeKind::Custom => props.custom_key.clone(),
            _ => None,
        },
        canvas: match node.kind {
            // `Arc::clone`, not a deep copy: this runs once per canvas per
            // frame, and the whole point of the `Arc` is that a picture the
            // author did not change costs a refcount bump.
            NodeKind::Canvas => props.canvas.clone(),
            _ => None,
        },
        raster: match node.kind {
            NodeKind::Canvas => props.raster.clone(),
            _ => None,
        },
        // Verbatim, and from every kind rather than from `Canvas` alone: the
        // question this answers is "what does a reader take when there is no
        // text here", and a future drawn mark on some other kind has the same
        // hole. `selected_text` is what refuses to read it off a node that
        // paints its own string.
        markdown: props.markdown.clone(),
        // From the tree for one case only: an `input`'s own declared
        // cursor (`field_cursor`). A document selection is made with a
        // pointer over shaped glyphs and is therefore host-derived
        // interaction state, so it is attached by `place` from
        // `LayoutState`, the same way `caret` is attached from the
        // anchored-placement ladder. See `PaintContent::selection`.
        selection,
        insertion,
        // Verbatim, state-decorated keys and all. `crate::token::resolve_slot`
        // picks the winning key at paint time from the placement's own flags;
        // collapsing here would put an interaction state into the placement
        // stream and throw away the bindings an agent needs to read.
        tokens: props
            .tokens
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().to_owned()))
            .collect(),
        // Written by the placement pass through the dispatcher, never
        // authored: see `crate::layout::place`.
        caret: None,
    }
}

/// A `text` node's [`crate::tree::Props::marks`] against the string it
/// paints: clamped to it, floored to `char` boundaries, and dropped when
/// they mark nothing (an empty range that is not a caret).
fn text_marks(marks: &[crate::tree::TextMark], painted: &str) -> Vec<TextMarkPaint> {
    let floor = |at: usize| {
        let mut at = at.min(painted.len());
        while !painted.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    marks
        .iter()
        .filter_map(|mark| {
            let start = floor(mark.start);
            let end = floor(mark.end.max(mark.start));
            // A caret and a guide stand at one edge: an empty range is
            // their whole shape.
            let caret = matches!(
                mark.shape,
                crate::tree::MarkShape::Caret | crate::tree::MarkShape::Guide
            );
            (caret || end > start).then(|| TextMarkPaint {
                range: if caret { start..start } else { start..end },
                shape: mark.shape,
                token: mark.token.as_str().to_owned(),
            })
        })
        .collect()
}

/// An `input`'s or a `text` node's declared [`crate::tree::Props::cursor`]
/// as the two paint facts it becomes: the highlighted range when something
/// is selected, the caret bar's offset when nothing is. Both are offsets into
/// `painted`.
///
/// A `text` node carries a cursor when an application edits a document line
/// by line and draws each line as its own text (an editor's rows, spec 006):
/// the caret then stands at the shaped glyph edge, measured by the galley
/// that paints the line, exactly as a field's does.
///
/// `own` is `paint_content_of`'s flag: whether `painted` is the field's own
/// `text`. A password field paints one bullet per character, so the offsets
/// are carried over by character count. A field showing its placeholder has
/// no value to select inside, so it draws only the bar, at the start.
fn field_cursor(
    node: &ViewNode,
    painted: Option<&str>,
    own: bool,
) -> (Option<std::ops::Range<usize>>, Option<usize>) {
    let (NodeKind::Input | NodeKind::Text, Some(cursor), Some(painted)) =
        (node.kind, node.props.cursor, painted)
    else {
        return (None, None);
    };
    let value = node.props.text.as_deref().unwrap_or("");
    let cursor = cursor.clamped(value);
    if value.is_empty() {
        return (None, Some(0));
    }
    let to_painted = |offset: usize| {
        if own {
            offset
        } else {
            // Bullets: the n-th character of the value is the n-th bullet.
            let chars = value[..offset].chars().count();
            painted
                .char_indices()
                .nth(chars)
                .map_or(painted.len(), |(at, _)| at)
        }
    };
    let range = cursor.range();
    if range.is_empty() {
        (None, Some(to_painted(cursor.focus)))
    } else {
        (Some(to_painted(range.start)..to_painted(range.end)), None)
    }
}

/// The widest a [`Props::max_chars`](crate::tree::Props::max_chars) node may
/// be: that many zeros of the theme's body style, measured by the shaper
/// that measures every run, so the cap follows the body face's size and the
/// text scale in force at `node` (its own [`Props::text_scale`] included).
/// `outer` is the scale above `node`; a text zoom therefore widens the
/// column in step with the words it holds.
///
/// [`Props::text_scale`]: crate::tree::Props::text_scale
pub(crate) fn char_cap(node: &ViewNode, ctx: &mut LayoutCtx<'_>, outer: Scale) -> Option<f32> {
    let chars = node.props.max_chars?;
    let text_scale = node
        .props
        .text_scale
        .map_or(outer, |factor| compose_text_scale(outer, factor));
    let zeros = "0".repeat(usize::from(chars));
    Some(
        ctx.content
            .text(&TextRequest {
                text: &zeros,
                style: None,
                wrap: TextWrap::Clip,
                max_lines: None,
                available_width: None,
                runs: TextRuns::Plain,
                text_scale,
            })
            .size
            .w,
    )
}

/// The offer a [`ContainerRelative`](crate::tree::ContainerRelative) node
/// measures under, and the exact length it answers on its axis.
///
/// The container's length is the nearest scroll's viewport on that axis, or,
/// with no scroll above, the parent's offer. An open length leaves the offer
/// as it was. The resolved length rides in the offer, so the measure cache
/// keys on it and a viewport resize measures again.
fn container_relative(
    node: &ViewNode,
    ctx: &LayoutCtx<'_>,
    proposal: SizeProposal,
) -> (SizeProposal, Option<(crate::geom::Axis, f32)>) {
    let Some(relative) = node.props.container_relative else {
        return (proposal, None);
    };
    let axis = relative.axis;
    let container = match ctx.enclosing_scroll() {
        Some(frame) => frame.viewport.axis(axis).exact(),
        None => proposal.axis(axis).exact(),
    };
    let Some(container) = container else {
        return (proposal, None);
    };
    let length = (container * relative.fraction).max(0.0);
    (
        proposal.with_axis(axis, Proposal::Exact(length)),
        Some((axis, length)),
    )
}

fn measure_kind(
    node: &ViewNode,
    ctx: &mut LayoutCtx<'_>,
    path: &mut KeyPath,
    proposal: SizeProposal,
) -> Size {
    match node.kind {
        NodeKind::Stack => stack::measure(node, ctx, path, proposal),
        NodeKind::Grid => grid::measure(node, ctx, path, proposal),
        NodeKind::Overlay => overlay::measure(node, ctx, path, proposal),
        NodeKind::Scroll => scroll::measure(node, ctx, path, proposal),
        NodeKind::Collection => scroll::measure_collection(node, ctx, path, proposal),
        // Answered before the cache in `measure`, which is the only caller
        // of this function; see its doc for why a surface has no flow size.
        NodeKind::Surface => Size::ZERO,
        NodeKind::Text => text::measure(node, ctx, proposal),
        NodeKind::Image
        | NodeKind::Input
        | NodeKind::Spacer
        | NodeKind::Separator
        | NodeKind::Custom
        // A canvas is a leaf that never reaches `ctx.content`: it has no
        // intrinsic size to ask for (`contracts/draw-list.md` §7).
        | NodeKind::Canvas => leaf::measure(node, ctx, proposal),
        // Expansion (`crate::component::registry::expand`) runs on the shell
        // side ahead of stage-2 acceptance, and `validate` refuses an
        // unexpanded reference, so layout cannot be reached with one. Panic
        // rather than fall into `leaf::measure`: a component silently
        // measured as a zero-size leaf is a surface that renders blank with
        // every frame-level test still green, which is the one failure this
        // codebase has already paid for once.
        NodeKind::Component => unreachable!(
            "node `{}` is still a component reference at layout; \
             `component::registry::expand` must run before the tree is laid out",
            node.key
        ),
    }
}

/// Dispatch one node's placement, and carry back the one payload only the
/// placement pass can know: an anchored surface's caret.
///
/// Eleven of the twelve kinds return `None` because there is nothing about
/// their placement an author could not have written down; a `surface`
/// anchored to a node returns the caret the ladder resolved for it.
fn place_kind(
    node: &ViewNode,
    ctx: &mut LayoutCtx<'_>,
    path: &mut KeyPath,
    slot: Slot,
    sink: &mut dyn PlacementSink,
) -> Option<CaretPaint> {
    match node.kind {
        // Expansion (`crate::component::registry::expand`) runs on the shell
        // side ahead of stage-2 acceptance, and `validate` refuses an
        // unexpanded reference, so layout cannot be reached with one. Panic
        // rather than fall into `leaf::measure`: a component silently
        // measured as a zero-size leaf is a surface that renders blank with
        // every frame-level test still green, which is the one failure this
        // codebase has already paid for once.
        NodeKind::Component => unreachable!(
            "node `{}` is still a component reference at layout; \
             `component::registry::expand` must run before the tree is laid out",
            node.key
        ),
        NodeKind::Stack => stack::place(node, ctx, path, slot, sink),
        NodeKind::Grid => grid::place(node, ctx, path, slot, sink),
        NodeKind::Overlay => overlay::place(node, ctx, path, slot, sink),
        NodeKind::Scroll => scroll::place(node, ctx, path, slot, sink),
        NodeKind::Collection => scroll::place_collection(node, ctx, path, slot, sink),
        NodeKind::Surface => return overlay_surface::place(node, ctx, path, slot, sink),
        NodeKind::Text => text::place(node, ctx, path, slot, sink),
        NodeKind::Image
        | NodeKind::Input
        | NodeKind::Spacer
        | NodeKind::Separator
        | NodeKind::Custom
        | NodeKind::Canvas => leaf::place(node, ctx, path, slot, sink),
    }
    None
}

/// The semantic payload for one node, built the same way by every container.
///
/// `id` is the node's canonical key path — the same string its
/// [`Placement`](crate::frame::Placement) carries — and `state` is the
/// snapshot this frame is placed from. The two are here for one flag:
/// [`PlacementSemantics::focused`] is the projection of
/// [`LayoutState::focused`] onto the node it names, and this is the single
/// place it is computed so that the twelve node kinds cannot each get it
/// differently. Every container already has both values in hand at the point
/// it builds its placement.
#[must_use]
pub fn semantics_of(node: &ViewNode, id: &str, state: &LayoutState) -> PlacementSemantics {
    PlacementSemantics {
        role: node
            .semantics
            .role
            .clone()
            .or_else(|| default_role(node.kind)),
        label: node.semantics.label.clone(),
        value: node.semantics.value.clone(),
        focused: state.focused.as_deref() == Some(id),
        // Engine-derived, from the pointer snapshot this frame is placed
        // from, exactly the way `focused` reads `state.focused` one line up.
        //
        // The `!disabled` guard is rank 2 of
        // `contracts/interaction-state.md` §4, which says disabled *clears*
        // hover, active and capture rather than merely outranking them.
        // `hit_test` already refuses a disabled placement, so the host cannot
        // put a disabled node in any of these three states in the first
        // place — but the snapshot is a frame old (it was taken against the
        // frame on screen, the way focus is), and a node the application
        // disabled since then would otherwise paint one frame lit before the
        // reconciliation caught it.
        hovered: !node.semantics.disabled && state.hovered.as_deref() == Some(id),
        active: !node.semantics.disabled && state.pressed.as_deref() == Some(id),
        captured: !node.semantics.disabled
            && state
                .capture
                .as_ref()
                .is_some_and(|capture| capture.node == id),
        // Decided by the dispatcher on the slot, not here, because it is a
        // fact about the subtree this node sits in; the sink projects it
        // (`PlacementSink::note_slot`).
        concealed: false,
        // App-declared, so these two project straight off the node the way
        // `disabled` does, and are complete as of this change.
        read_only: node.semantics.read_only,
        skeleton: node.semantics.skeleton,
        disabled: node.semantics.disabled,
        selected: node.semantics.selected,
        expanded: node.semantics.expanded,
        stale: node.semantics.stale,
        level: node.semantics.level,
        pos_in_set: node.semantics.pos_in_set,
        set_size: node.semantics.set_size,
        focus_figure: node.semantics.focus_figure,
        focus_shown_on: node.semantics.focus_shown_on,
        focus_run: node.semantics.focus_run,
        focus_quiet_on_press: node.semantics.focus_quiet_on_press,
        owns_its_text: node.semantics.owns_its_text,
        ambient: node.ambient,
        actions: node.interactions.clone(),
        total_count: node.props.total_count,
        row_source: node.props.source.clone(),
        // Written by `scroll::place_collection` once it knows its window.
        first_row: None,
        cross_axis: match node.kind {
            NodeKind::Scroll => {
                let scroll = node.props.scroll();
                scroll.cross_scroll.then(|| scroll.axis.cross())
            }
            _ => None,
        },
        // App-declared, projected straight off the node the way `ambient`
        // is one line up — spec 010's router reads these off the placement.
        behaviour: node.behaviour,
        raw_claim: node.raw_claim,
        bindings: node.bindings.clone(),
        // A link run's, written by `text::place_links` after this answers.
        fragments: Vec::new(),
    }
}

/// The role a built-in kind carries when the author declares none.
#[must_use]
pub fn default_role(kind: NodeKind) -> Option<Role> {
    Some(match kind {
        // A reference carries no role of its own; the expanded subtree's root
        // carries whatever role its constructor gave it.
        NodeKind::Component => return None,
        NodeKind::Stack | NodeKind::Grid | NodeKind::Overlay => Role::Pane,
        NodeKind::Scroll => Role::Scroll,
        NodeKind::Collection => Role::List,
        NodeKind::Surface => Role::Overlay,
        NodeKind::Text => Role::Label,
        NodeKind::Image => Role::Image,
        NodeKind::Input => Role::TextInput,
        NodeKind::Separator => Role::Separator,
        // A spacer is empty space, a custom node is whatever its host says it
        // is, and a canvas is whatever its author drew. Inventing a role for
        // any of the three would put a node in the accessibility tree that
        // describes nothing — and a canvas is the one most tempting to call an
        // `image`, which would promise a screen reader an alt text the payload
        // does not carry.
        NodeKind::Spacer | NodeKind::Custom | NodeKind::Canvas => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{LayoutCtx, LayoutState, SizeProposal, Slot, default_role, semantics_of};
    use crate::geom::Rect;
    use crate::token::{TokenName, TokenValue};
    use crate::tree::{Interaction, NodeKind, Role, ViewNode};

    /// A row moved up inside a clipped box shorter than it: it stands where
    /// it was moved, and paints (and is hit) only inside the box, so its
    /// top is cut off. Its sibling after the box is laid out as if nothing
    /// moved.
    #[test]
    fn an_offset_row_in_a_clipped_box_shows_only_its_bottom() {
        use crate::frame::placement::PlacementList;
        use crate::geom::Axis;
        use crate::testing::Harness;
        use crate::tree::{AxisConstraint, Constraints, KeyPath, Props};
        let tall = |h: f32| Constraints {
            horizontal: AxisConstraint::default(),
            vertical: AxisConstraint {
                min: Some(h),
                max: Some(h),
                priority: 0,
            },
        };
        let stack = |key: &str, props: Props| {
            ViewNode::new(NodeKind::Stack, key).with_props(Props {
                axis: Some(Axis::Vertical),
                ..props
            })
        };
        let row = ViewNode::new(NodeKind::Spacer, "row")
            .with_props(Props {
                offset: Some([0.0, -8.0]),
                ..Props::default()
            })
            .with_constraints(tall(20.0));
        let boxed = stack(
            "box",
            Props {
                clipped: Some(true),
                ..Props::default()
            },
        )
        .with_constraints(tall(12.0))
        .child(row);
        let after = ViewNode::new(NodeKind::Spacer, "after").with_constraints(tall(5.0));
        let root = stack("root", Props::default()).child(boxed).child(after);
        let mut h = Harness::new();
        let mut sink = PlacementList::new();
        super::place(
            &root,
            &mut h.ctx(),
            &mut KeyPath::root(),
            Slot::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
            &mut sink,
        );
        let at = |id: &str| {
            sink.as_slice()
                .iter()
                .find(|p| p.id == id)
                .unwrap_or_else(|| panic!("{id}"))
                .clone()
        };
        let row = at("/root/box/row");
        assert_eq!(row.rect.y, -8.0);
        assert_eq!(row.clip, Rect::new(0.0, 0.0, 100.0, 12.0));
        assert_eq!(at("/root/after").rect.y, 12.0);
        // Not finite reads as no move.
        let mut odd = root.clone();
        let boxed = std::sync::Arc::make_mut(&mut odd.children[0]);
        std::sync::Arc::make_mut(&mut boxed.children[0])
            .props
            .offset = Some([f32::NAN, 0.0]);
        let mut sink = PlacementList::new();
        super::place(
            &odd,
            &mut h.ctx(),
            &mut KeyPath::root(),
            Slot::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
            &mut sink,
        );
        let row = sink
            .as_slice()
            .iter()
            .find(|p| p.id == "/root/box/row")
            .expect("row");
        assert_eq!(row.rect.x, 0.0);
    }

    /// An editor draws each line as a `text` node and puts the caret on the
    /// line that holds it (spec 006): the cursor becomes the same paint
    /// facts a field's does, and a node with none paints no bar.
    #[test]
    fn a_text_node_carries_a_caret_like_a_field() {
        use crate::tree::TextCursor;
        let mut line = ViewNode::new(NodeKind::Text, "line");
        line.props.text = Some("let x = 1;".into());
        assert_eq!(super::paint_content_of(&line).insertion, None);
        line.props.cursor = Some(TextCursor::at(4));
        let content = super::paint_content_of(&line);
        assert_eq!((content.selection, content.insertion), (None, Some(4)));
        line.props.text = Some(String::new());
        assert_eq!(super::paint_content_of(&line).insertion, Some(0));
        let mut stack = ViewNode::new(NodeKind::Stack, "s");
        stack.props.cursor = Some(TextCursor::at(1));
        assert_eq!(super::paint_content_of(&stack).insertion, None);
    }

    #[test]
    fn slots_compose_clip_z_and_opacity() {
        let slot = Slot::new(Rect::new(0.0, 0.0, 100.0, 100.0))
            .clipped_to(Rect::new(10.0, 10.0, 50.0, 50.0))
            .above(5)
            .faded(0.5)
            .faded(0.5);
        assert_eq!(slot.clip, Rect::new(10.0, 10.0, 50.0, 50.0));
        assert_eq!(slot.z, 5);
        assert_eq!(slot.opacity, 0.25);
    }

    #[test]
    fn clipping_only_ever_narrows() {
        let slot = Slot::new(Rect::new(0.0, 0.0, 10.0, 10.0))
            .clipped_to(Rect::new(0.0, 0.0, 1000.0, 1000.0));
        assert_eq!(slot.clip, Rect::new(0.0, 0.0, 10.0, 10.0));
    }

    #[test]
    fn declared_semantics_win_over_the_kind_default() {
        let node = ViewNode::new(NodeKind::Text, "t").interactive(
            Role::Button,
            "Reload",
            &[Interaction::Click],
        );
        let sem = semantics_of(&node, "/t", &LayoutState::default());
        assert_eq!(sem.role, Some(Role::Button));
        assert_eq!(sem.label.as_deref(), Some("Reload"));
        assert_eq!(sem.actions, vec![Interaction::Click]);
    }

    /// The focus flag is a projection of one id, not of "something is
    /// focused": a frame with a focused node must not mark every placement.
    #[test]
    fn only_the_node_the_state_names_is_focused() {
        let node = ViewNode::new(NodeKind::Text, "t");
        let state = LayoutState {
            focused: Some("/panel/t".into()),
            ..LayoutState::default()
        };
        assert!(semantics_of(&node, "/panel/t", &state).focused);
        assert!(!semantics_of(&node, "/panel/other", &state).focused);
        assert!(!semantics_of(&node, "/panel/t", &LayoutState::default()).focused);
        // A prefix of the focused path is a different node.
        assert!(!semantics_of(&node, "/panel", &state).focused);
    }

    #[test]
    fn empty_and_host_defined_kinds_get_no_invented_role() {
        assert_eq!(default_role(NodeKind::Spacer), None);
        assert_eq!(default_role(NodeKind::Custom), None);
        assert_eq!(default_role(NodeKind::Scroll), Some(Role::Scroll));
    }

    /// The dispatcher attaches paint content; containers never have to.
    #[test]
    fn the_dispatcher_pairs_every_placement_with_what_it_draws() {
        use crate::frame::{PlacementList, TransitionActivity, Viewport, petrify};
        use crate::geom::Size;
        use crate::testing::{Harness, validated};
        use crate::token::ThemeMode;
        use crate::tree::Props;

        let tree = ViewNode::new(NodeKind::Stack, "root")
            .child(ViewNode::new(NodeKind::Text, "title").with_props(Props {
                text: Some("Fibers".into()),
                style: Some(TokenName::new("typography.heading").unwrap()),
                ..Props::default()
            }))
            .child(ViewNode::new(NodeKind::Spacer, "gap"));

        let mut h = Harness::new();
        let frame = petrify(
            1,
            validated(&tree),
            &mut h.ctx(),
            Viewport::new(Size::new(200.0, 100.0), ThemeMode::Dark),
            TransitionActivity::default(),
        );

        assert_eq!(frame.placements.len(), frame.content.len());
        let drawn: Vec<(&str, Option<&str>)> = frame
            .drawn()
            .map(|(p, c)| (p.id.as_str(), c.text.as_ref().map(|t| t.text.as_str())))
            .collect();
        assert_eq!(
            drawn,
            [
                ("/root", None),
                ("/root/title", Some("Fibers")),
                ("/root/gap", None),
            ]
        );
        let title = frame.content[1].text.as_ref().unwrap();
        assert_eq!(title.style.as_deref(), Some("typography.heading"));
        assert!(
            frame.content[0].is_empty(),
            "a bare stack draws nothing of its own"
        );

        // The sink is what pairs them, so a hand-driven walk agrees.
        let mut sink = PlacementList::new();
        assert_eq!(sink.len(), 0);
        assert!(sink.is_empty());
        let mut path = crate::tree::KeyPath::root();
        super::place(
            &tree,
            &mut h.ctx(),
            &mut path,
            Slot::new(Rect::new(0.0, 0.0, 200.0, 100.0)),
            &mut sink,
        );
        assert_eq!(sink.content().len(), sink.as_slice().len());
    }

    /// An empty field paints its placeholder; a filled one paints its content.
    #[test]
    fn an_empty_field_draws_its_placeholder() {
        use crate::tree::Props;
        let empty = ViewNode::new(NodeKind::Input, "f").with_props(Props {
            placeholder: Some("Filter…".into()),
            ..Props::default()
        });
        assert_eq!(
            super::paint_content_of(&empty).text.unwrap().text,
            "Filter…"
        );
        let filled = ViewNode::new(NodeKind::Input, "f").with_props(Props {
            text: Some("fiber".into()),
            placeholder: Some("Filter…".into()),
            ..Props::default()
        });
        assert_eq!(super::paint_content_of(&filled).text.unwrap().text, "fiber");
    }

    /// A plain field paints the one clipped line it measured; a textarea's
    /// declared wrap passes through. A long search query once wrapped under
    /// its own well, which kept one line's height.
    #[test]
    fn a_plain_field_paints_one_clipped_line_and_a_textarea_wraps() {
        use crate::tree::{Props, TextWrap};
        let field = ViewNode::new(NodeKind::Input, "f").with_props(Props {
            text: Some("OPEN_LOCATION_COMMAND\\b and a long tail".into()),
            ..Props::default()
        });
        let painted = super::paint_content_of(&field).text.unwrap();
        assert_eq!((painted.wrap, painted.max_lines), (TextWrap::Clip, Some(1)));
        let area = ViewNode::new(NodeKind::Input, "a").with_props(Props {
            text: Some("one\ntwo".into()),
            wrap: Some(TextWrap::Wrap),
            ..Props::default()
        });
        let painted = super::paint_content_of(&area).text.unwrap();
        assert_eq!((painted.wrap, painted.max_lines), (TextWrap::Wrap, None));
        let words = ViewNode::new(NodeKind::Text, "t").with_props(Props {
            text: Some("prose".into()),
            ..Props::default()
        });
        assert_eq!(
            super::paint_content_of(&words).text.unwrap().wrap,
            TextWrap::default(),
            "text keeps its own default"
        );
    }

    /// `keep_in_view` drops the start at a word boundary, as little as the
    /// box needs, so the kept bytes show after one `…`; a line that already
    /// shows them is left alone, and the runs move with the text.
    #[test]
    fn keep_in_view_drops_the_start_at_a_word_so_the_range_shows() {
        use crate::frame::{TransitionActivity, Viewport, petrify};
        use crate::geom::Size;
        use crate::testing::{Harness, validated};
        use crate::token::ThemeMode;
        use crate::tree::{Props, TextRun, TextWrap};
        let shown_in = |line: &str, width: f32| {
            let at = line.find("needle").unwrap();
            let tree = ViewNode::new(NodeKind::Stack, "root").child(
                ViewNode::new(NodeKind::Text, "t")
                    .with_props(Props {
                        text: Some(line.into()),
                        wrap: Some(TextWrap::Ellipsis),
                        keep_in_view: Some(at..at + 6),
                        runs: vec![
                            TextRun {
                                len: at,
                                ..TextRun::default()
                            },
                            TextRun {
                                len: 6,
                                underline: true,
                                ..TextRun::default()
                            },
                            TextRun {
                                len: line.len() - at - 6,
                                ..TextRun::default()
                            },
                        ],
                        ..Props::default()
                    })
                    .with_constraints(crate::tree::Constraints {
                        horizontal: crate::tree::AxisConstraint {
                            min: Some(width),
                            max: Some(width),
                            priority: 0,
                        },
                        ..crate::tree::Constraints::default()
                    }),
            );
            let mut h = Harness::new();
            let frame = petrify(
                1,
                validated(&tree),
                &mut h.ctx(),
                Viewport::new(Size::new(400.0, 100.0), ThemeMode::Dark),
                TransitionActivity::default(),
            );
            let text = frame
                .drawn()
                .find(|(p, _)| p.id.ends_with("/t"))
                .and_then(|(_, c)| c.text.clone())
                .expect("the text paints");
            (
                text.text,
                text.runs
                    .iter()
                    .map(|r| (r.len, r.underline))
                    .collect::<Vec<_>>(),
            )
        };
        let line = "alpha beta gamma delta needle tail";
        let (wide, _) = shown_in(line, 1000.0);
        assert_eq!(wide, line, "a line that shows its range is left alone");
        let char_w = Harness::new().content.char_w;
        // A box exactly the line's width: the tail after the range is
        // narrower than an end `…` would be, and none is drawn.
        let (exact, _) = shown_in(line, line.chars().count() as f32 * char_w);
        assert_eq!(exact, line, "a line that fits whole is left alone");
        // Room for 20 characters: `…` plus "delta needle" is 13, plus
        // "gamma " is 19, plus "beta " would be 24.
        let (narrow, runs) = shown_in(line, 20.0 * char_w);
        assert_eq!(narrow, "…gamma delta needle tail");
        assert_eq!(
            runs.first(),
            Some(&("…".len(), false)),
            "the … takes no underline"
        );
        assert_eq!(
            runs.iter().map(|r| r.0).sum::<usize>(),
            narrow.len(),
            "the runs still tile the shown text"
        );
        assert!(runs.contains(&(6, true)), "the kept run keeps its mark");
        // A dot joins a file name: the cut skips to the next word rather
        // than leaving "…rs".
        let (named, _) = shown_in("open foo.rs then needle", 16.0 * char_w);
        assert_eq!(named, "…then needle");
    }

    /// Token references reach the renderer through the payload, not through
    /// the placement — but they still reach the digest, hashed into
    /// `PaintState::paint_hash` when the payload is attached.
    ///
    /// This comment used to end "the digest hashes the theme revision, not the
    /// names", and stated a defect as though it were a design: the theme
    /// revision is one global number, so rebinding this node's `background`
    /// from `surface.raised` to `status.down` repainted the panel and moved no
    /// digest. `petra/tests/frame_digest_coverage.rs` is where the two
    /// bindings are now proven to differ.
    #[test]
    fn token_references_reach_the_payload() {
        use crate::tree::Props;
        let mut props = Props::default();
        props.tokens.insert(
            "background".into(),
            TokenName::new("surface.raised").unwrap(),
        );
        let node = ViewNode::new(NodeKind::Stack, "panel").with_props(props);
        let content = super::paint_content_of(&node);
        assert_eq!(
            content.tokens.get("background").map(String::as_str),
            Some("surface.raised")
        );
        assert!(!content.is_empty());
        assert_ne!(
            crate::frame::digest::hash_paint_content(&content),
            0,
            "a node that binds a token draws something, so its payload hash \
             must not be the zero a bare container carries"
        );
    }

    /// The scroll context is a stack: the innermost frame answers, the
    /// bracket restores what it found, and a `surface`-style reset restores
    /// too.
    #[test]
    fn the_scroll_context_nests_and_unwinds() {
        use super::{ScrollFrame, ScrollStack};
        use crate::geom::Axis;
        use crate::testing::Harness;
        use crate::tree::props::{DEFAULT_OVERSCAN, ScrollProps};

        let frame = |id: &str, overscan: f32| ScrollFrame {
            id: id.to_owned(),
            props: ScrollProps {
                axis: Axis::Vertical,
                overscan,
                indicators: crate::tree::ScrollIndicators::Automatic,
                cross_scroll: false,
                fill_viewport: false,
                hug_content: false,
            },
            viewport: super::SizeProposal::unspecified(),
            offset: crate::geom::Point::default(),
        };

        let mut h = Harness::new();
        let mut ctx = h.ctx();
        assert_eq!(ctx.scroll, ScrollStack::new());
        assert!(
            ctx.enclosing_scroll().is_none(),
            "the walk starts outside every scroll"
        );

        ctx.within_scroll(frame("/outer", 200.0), |ctx| {
            assert_eq!(
                ctx.enclosing_scroll().map(|f| f.id.as_str()),
                Some("/outer")
            );
            ctx.within_scroll(frame("/outer/inner", DEFAULT_OVERSCAN), |ctx| {
                let inner = ctx.enclosing_scroll().expect("inside two scrolls");
                assert_eq!(inner.id, "/outer/inner", "the innermost frame answers");
                assert_eq!(inner.props.overscan, DEFAULT_OVERSCAN);
                assert_eq!(ctx.scroll.depth(), 2);

                ctx.outside_scroll(|ctx| {
                    assert!(
                        ctx.enclosing_scroll().is_none(),
                        "a surface clears the chain"
                    );
                    assert_eq!(ctx.scroll.depth(), 0);
                });
                assert_eq!(ctx.scroll.depth(), 2, "the chain is restored");
            });
            assert_eq!(
                ctx.enclosing_scroll().map(|f| f.id.as_str()),
                Some("/outer")
            );
        });
        assert_eq!(ctx.scroll.depth(), 0, "every push is popped");
    }

    /// The walk leaves the stack the way it found it, whatever the tree.
    #[test]
    fn placing_a_tree_of_scrolls_leaves_the_context_empty() {
        use crate::frame::PlacementList;
        use crate::testing::Harness;
        use crate::tree::Props;

        let tree = ViewNode::new(NodeKind::Scroll, "outer").child(
            ViewNode::new(NodeKind::Stack, "body")
                .child(ViewNode::new(NodeKind::Scroll, "inner").child(
                    ViewNode::new(NodeKind::Collection, "rows").with_props(Props {
                        total_count: Some(4),
                        source: Some("fibers".into()),
                        ..Props::default()
                    }),
                ))
                .child(ViewNode::new(NodeKind::Text, "footer")),
        );

        let mut h = Harness::new();
        let mut ctx = h.ctx();
        let mut path = crate::tree::KeyPath::root();
        let mut sink = PlacementList::new();
        super::place(
            &tree,
            &mut ctx,
            &mut path,
            Slot::new(Rect::new(0.0, 0.0, 200.0, 100.0)),
            &mut sink,
        );
        assert_eq!(ctx.scroll.depth(), 0);
        assert!(ctx.enclosing_scroll().is_none());
    }

    /// The read every container acquires once `Props`'s styling fields
    /// become token references: a name, resolved against the snapshot the
    /// context carries, at the read site.
    ///
    /// Deliberately shaped like `stack::measure`'s own gap arithmetic —
    /// resolve, then sum the children's measured extents — so the resolved
    /// number has to reach a `Size` for the assertions below to hold. A
    /// lookup whose answer went nowhere would prove nothing.
    fn measure_row_with_token_gap(
        node: &ViewNode,
        ctx: &mut LayoutCtx<'_>,
        token: &TokenName,
    ) -> crate::geom::Size {
        // No fallback arm: `Theme::build` proves every theme complete against
        // its vocabulary, so a declared name resolves at its declared kind or
        // the theme never existed.
        let gap = match ctx.theme.value(token) {
            Some(TokenValue::Spacing(units)) => *units,
            other => panic!("{token} must resolve to a spacing value, found {other:?}"),
        };
        let mut path = crate::tree::KeyPath::root();
        let mut total = gap * node.children.len().saturating_sub(1) as f32;
        let mut tallest = 0.0f32;
        for child in &node.children {
            let got = super::measure(child, ctx, &mut path, SizeProposal::unbounded());
            total += got.w;
            tallest = tallest.max(got.h);
        }
        crate::geom::Size::new(total, tallest)
    }

    /// `light()` with one spacing token reassigned, built through
    /// `Theme::build` like any other theme so the switch under test is a
    /// complete theme, not a patched map.
    fn theme_with_spacing_sm(units: f32) -> crate::token::Theme {
        let mut values = crate::token::light().values().clone();
        values.insert(
            TokenName::new("spacing.sm").expect("well-formed name"),
            TokenValue::Spacing(units),
        );
        crate::token::Theme::build(
            crate::token::ThemeMode::Light,
            &crate::token::standard_vocabulary(),
            values,
        )
        .expect("light()'s own assignments with one spacing value replaced are complete")
    }

    /// `LayoutCtx::theme_rev` can invalidate a cache and nothing else: it
    /// cannot answer "how wide is `spacing.md`". This is the test that the
    /// context reaches a snapshot that can, and that the snapshot it reaches
    /// is the live one — a field wired to some fixed theme would pass the
    /// first assertion and fail the second.
    #[test]
    fn a_container_reads_a_token_during_measure_and_the_value_tracks_a_theme_switch() {
        use crate::testing::Harness;
        use crate::tree::Props;

        let text = |key: &str| {
            ViewNode::new(NodeKind::Text, key).with_props(Props {
                text: Some("ab".to_owned()),
                ..Props::default()
            })
        };
        let row = ViewNode::new(NodeKind::Stack, "row")
            .child(text("a"))
            .child(text("b"))
            .child(text("c"));
        // `spacing.sm`, not `spacing.md`: the eight-step ramp renamed the
        // step that means 8 logical units, and this fixture is about the 8,
        // not about the label.
        let sm = TokenName::new("spacing.sm").expect("well-formed name");

        // `Harness::new` starts on the shipped light theme (plus the fixture
        // gap scale), where `spacing.sm` is 8 logical units.
        let mut h = Harness::new();
        assert_eq!(h.theme.value(&sm), Some(&TokenValue::Spacing(8.0)));
        let narrow = {
            let mut ctx = h.ctx();
            measure_row_with_token_gap(&row, &mut ctx, &sm)
        };

        h.set_theme(crate::token::ThemeSnapshot::new(
            theme_with_spacing_sm(24.0),
            2,
        ));
        let wide = {
            let mut ctx = h.ctx();
            measure_row_with_token_gap(&row, &mut ctx, &sm)
        };

        // Two gaps between three children, each 16 units wider than before.
        assert_eq!(wide.w, narrow.w + 2.0 * (24.0 - 8.0));
        assert_eq!(wide.h, narrow.h, "only the gap moved");
        // The revision the cache keys on moved with the snapshot the
        // containers read, which is what makes the switch invalidate the
        // measurements it changed.
        assert_eq!(h.theme_rev, 2);
        assert_eq!(h.ctx().theme.revision(), 2);
    }

    /// The two helpers a container reads a styling prop through
    /// ([`LayoutCtx::spacing`], [`LayoutCtx::padding`]), against the four
    /// facts their contract states: a named gap resolves, an absent one is
    /// the documented default, a partly named inset insets only the edges it
    /// names, and both answers move with the theme in force.
    #[test]
    fn the_context_helpers_resolve_a_reference_and_read_absence_as_the_default() {
        use crate::testing::Harness;
        use crate::tree::InsetRefs;
        use crate::tree::props::DEFAULT_SPACING;

        let sm = TokenName::new("spacing.sm").expect("well-formed name");
        let lg = TokenName::new("spacing.lg").expect("well-formed name");
        let mut h = Harness::new();

        {
            let ctx = h.ctx();
            assert_eq!(ctx.spacing(&Some(sm.clone())), 8.0);
            assert_eq!(ctx.spacing(&None), DEFAULT_SPACING);
            assert_eq!(
                ctx.padding(&Some(InsetRefs::symmetric(sm.clone(), lg.clone()))),
                crate::geom::Insets::symmetric(8.0, 16.0)
            );
            assert_eq!(
                ctx.padding(&Some(InsetRefs {
                    left: Some(lg.clone()),
                    ..InsetRefs::default()
                })),
                crate::geom::Insets {
                    left: 16.0,
                    ..crate::geom::Insets::NONE
                },
                "an unnamed edge is no inset"
            );
            assert_eq!(ctx.padding(&None), crate::geom::Insets::NONE);
        }

        // The same two declarations under a theme that moved one of them.
        h.set_theme(crate::token::ThemeSnapshot::new(
            theme_with_spacing_sm(40.0),
            2,
        ));
        let ctx = h.ctx();
        assert_eq!(ctx.spacing(&Some(sm.clone())), 40.0);
        assert_eq!(
            ctx.padding(&Some(InsetRefs::symmetric(sm, lg))),
            crate::geom::Insets::symmetric(40.0, 16.0),
            "only the reassigned name moved"
        );
    }

    #[test]
    fn a_missing_or_bad_scroll_offset_reads_as_zero() {
        let mut state = LayoutState::default();
        state.scroll_offsets.insert("/a".into(), -5.0);
        state.scroll_offsets.insert("/b".into(), f32::NAN);
        state.scroll_offsets.insert("/c".into(), 12.0);
        assert_eq!(state.scroll_offset("/a"), 0.0);
        assert_eq!(state.scroll_offset("/b"), 0.0);
        assert_eq!(state.scroll_offset("/c"), 12.0);
        assert_eq!(state.scroll_offset("/missing"), 0.0);
    }

    // -- The harvest walk: what it costs, and what it collects. ------------

    /// A tree that names no anchor runs no harvest walk, and one that names
    /// an anchor harvests exactly the anchors it names — not every node it
    /// passed through on the way (`contracts/anchored-placement.md` §1 steps
    /// 1 and 2).
    ///
    /// Read off the context after the walk rather than inferred from the
    /// placements, because "the anchor map is empty" and "the surface landed
    /// somewhere plausible" are two different claims and only the first one
    /// is about cost.
    #[test]
    fn the_harvest_collects_the_anchor_set_and_nothing_else() {
        use crate::frame::PlacementList;
        use crate::geom::Rect;
        use crate::testing::Harness;
        use crate::tree::{Align, Anchor, Edge, KeyPath, Layer, Props};

        let plain = ViewNode::new(NodeKind::Stack, "root")
            .child(ViewNode::new(NodeKind::Text, "a"))
            .child(ViewNode::new(NodeKind::Text, "b"));
        let anchored = ViewNode::new(NodeKind::Stack, "root")
            .child(ViewNode::new(NodeKind::Text, "a"))
            .child(ViewNode::new(NodeKind::Text, "b"))
            .child(
                ViewNode::new(NodeKind::Surface, "popup")
                    .with_props(Props {
                        layer: Some(Layer::Popup),
                        anchor: Some(Anchor::Node {
                            id: "/root/b".into(),
                            edge: Edge::Bottom,
                            align: Align::Center,
                            offset: None,
                        }),
                        ..Props::default()
                    })
                    .child(ViewNode::new(NodeKind::Text, "body")),
            );

        let harvested = |tree: &ViewNode| {
            let mut h = Harness::new();
            let mut ctx = h.ctx();
            let mut path = KeyPath::root();
            let mut sink = PlacementList::new();
            super::place(
                tree,
                &mut ctx,
                &mut path,
                Slot::new(Rect::new(0.0, 0.0, 400.0, 300.0)),
                &mut sink,
            );
            ctx.anchors.clone()
        };

        let none = harvested(&plain);
        assert!(
            none.is_empty(),
            "a tree with no Anchor::Node harvests nothing at all"
        );

        let some = harvested(&anchored);
        assert_eq!(some.len(), 1, "one anchor named, one rect harvested");
        assert!(
            some.get("/root/b").is_some(),
            "and it is the one the anchor names"
        );

        // A sibling anchor is harvested under the canonical id its key
        // resolves to, not under the bare key: the map has one key space.
        let by_key = ViewNode::new(NodeKind::Stack, "root")
            .child(ViewNode::new(NodeKind::Text, "a"))
            .child(ViewNode::new(NodeKind::Text, "b"))
            .child(
                ViewNode::new(NodeKind::Surface, "popup")
                    .with_props(Props {
                        layer: Some(Layer::Popup),
                        anchor: Some(Anchor::Sibling {
                            key: "b".into(),
                            edge: Edge::Bottom,
                            align: Align::Center,
                            offset: None,
                        }),
                        ..Props::default()
                    })
                    .child(ViewNode::new(NodeKind::Text, "body")),
            );
        let sibling = harvested(&by_key);
        assert_eq!(sibling.len(), 1);
        assert_eq!(
            sibling.get("/root/b"),
            some.get("/root/b"),
            "the same rect, under the same id, whichever spelling named it"
        );
        assert!(sibling.get("b").is_none(), "the bare key is not an id");
        assert!(
            some.get("/root/a").is_none(),
            "a sibling the walk had to measure past is not an anchor"
        );
        assert!(
            some.get("/root").is_none(),
            "nor is an ancestor it had to descend through"
        );
    }

    // -- Per-state token bindings, collapsed once, by the dispatcher. -------

    /// A state-decorated binding reaches the painter as its own key, and the
    /// resolver picks between the candidates from the placement's own flags.
    ///
    /// Driven through a real frame rather than by calling
    /// [`super::paint_content_of`] directly, because the claim under test
    /// spans two passes: petrify must carry every candidate through, and
    /// `resolve_slot` must choose among them from the state petrify resolved.
    /// A test that supplied the flags itself would pass with the projection
    /// wired to nothing.
    ///
    /// The two assertions that matter are the last two. Carbon *names* the
    /// combination — `$layer-selected-hover` is its own token, not hover
    /// composited over selected — so `background@selected-disabled` must win
    /// over both `background@selected` and `background@disabled`, and a
    /// mechanism that layered states could not express it at all.
    #[test]
    fn a_state_decorated_binding_is_resolved_from_the_placements_own_flags() {
        use crate::frame::{TransitionActivity, Viewport, petrify};
        use crate::geom::Size;
        use crate::testing::{Harness, validated};
        use crate::token::{DerivedState, ThemeMode, TokenName, resolve_slot};
        use crate::tree::Props;

        let name = |n: &str| TokenName::new(n).unwrap();

        let build = |disabled: bool, selected: bool| {
            let mut node = ViewNode::new(NodeKind::Text, "t").with_props(Props {
                text: Some("hi".into()),
                tokens: [
                    ("background".to_owned(), name("surface.base")),
                    ("background@disabled".to_owned(), name("surface.layer-one")),
                    ("background@selected".to_owned(), name("surface.layer-two")),
                    (
                        "background@selected-disabled".to_owned(),
                        name("surface.raised"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Props::default()
            });
            node.semantics.disabled = disabled;
            node.semantics.selected = selected;
            ViewNode::new(NodeKind::Stack, "root").child(node)
        };

        let painted = |tree: &ViewNode| {
            let mut h = Harness::new();
            let frame = petrify(
                1,
                validated(tree),
                &mut h.ctx(),
                Viewport::new(Size::new(200.0, 100.0), ThemeMode::Dark),
                TransitionActivity::default(),
            );
            let at = frame
                .placements
                .iter()
                .position(|p| p.id == "/root/t")
                .expect("the node is placed");
            let semantics = &frame.placements[at].semantics;
            // Every candidate must survive petrify: resolving early would put
            // an interaction state into the placement stream.
            assert!(
                frame.content[at].tokens.len() >= 4,
                "petrify must carry every candidate, not the winning one: {:?}",
                frame.content[at].tokens
            );
            resolve_slot(
                &frame.content[at].tokens,
                "background",
                DerivedState::of(semantics),
            )
            .map(str::to_owned)
        };

        assert_eq!(
            painted(&build(false, false)).as_deref(),
            Some("surface.base"),
            "no state, so the undecorated binding stands"
        );
        assert_eq!(
            painted(&build(true, false)).as_deref(),
            Some("surface.layer-one"),
            "a disabled node takes its `@disabled` binding"
        );
        assert_eq!(
            painted(&build(false, true)).as_deref(),
            Some("surface.layer-two"),
            "a selected node takes its `@selected` binding"
        );
        assert_eq!(
            painted(&build(true, true)).as_deref(),
            Some("surface.raised"),
            "selected AND disabled takes the named combination, not either \
             half: Carbon names the pair as its own token rather than \
             layering one over the other"
        );
    }
}
