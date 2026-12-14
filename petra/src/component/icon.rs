//! `icon` — a digest-visible mark a labeled control can carry.
//!
//! # FR-026: a second channel, never the only one
//!
//! An icon MUST sit beside text or shape. It MUST never be the only channel
//! a part communicates through (Constitution VII, the same rule
//! [`crate::token::StatusToken`] already enforces for status). This
//! constructor is the mark itself: non-interactive, no role, no label of
//! its own. The labeled control that contains it owns those — the toggle
//! has the label. Making [`icon`] a `Role::Button` with no extra label
//! would turn the mark into a control the audit cannot name.
//!
//! A swatch is not a check. [`super::swatch`] is a filled rectangle, and a
//! square pretending to be a tick is the thing this file exists to stop.
//! The picture is a [`crate::draw::DrawList`] on a [`NodeKind::Canvas`], so
//! the path reaches the frame digest as the path.
//!
//! # Where the shapes come from
//!
//! Every mark after [`IconMark::Check`] is traced from `@carbon/icons-react`
//! 11.72.0, the same package the IBM Carbon reference app under
//! `ignored/carbon-ref/` renders. Each variant's doc records the source path
//! and its viewBox. Carbon ships a size-specific path for some glyphs at 16
//! and 20 and a 32 master for the rest; a mark drawn at a box Carbon has no
//! path for scales the 32 master, which is what the React component does.
//!
//! [`DrawList::new`] refuses a filled path that is not convex, so a glyph
//! with a notch is either split into convex pieces — a chevron is two
//! parallelograms, an X is two bars — or built from rectangles, or drawn as
//! a stroke along the centre of Carbon's outline. Rectangles snap to the
//! device grid (`Command::Rect { snap: true }`, the one command allowed to):
//! a one-unit bar straddling a half-pixel at 1x would otherwise smear into
//! two grey rows, the same failure the radio's half-pixel inset had
//! (`.agents/notes/proposed/bug-fix/2026-09-04-a-half-pixel-inset-snaps-a-small-mark-off-centre.md`).
//!
//! # Tone
//!
//! The fill is a choice the caller makes, defaulting to `text.on-accent`
//! ([`IconTone::OnAccent`]), which is right on an accent track and invisible
//! on a layer: a selected tag's check measured 1.44:1 against its own pill
//! while that fill was hardcoded. A mark on a layer ground says so with
//! [`IconTone::Primary`] or [`IconTone::Secondary`], Carbon's `$icon-primary`
//! and `$icon-secondary`.

use std::sync::Arc;

mod actions;
mod files;
mod fills;
mod letter;
mod signs;

use fills::Fill;

pub use letter::{BADGE_BOX, letter_badge};

use super::tokens::{
    ACCENT_PRIMARY, ICON_DISABLED, ICON_INVERSE, ICON_ON_COLOR_DISABLED, ICON_PRIMARY,
    ICON_SECONDARY, SUPPORT_ERROR, TEXT_ON_ACCENT, t,
};
use crate::draw::{
    ColorRef, Command, Corners, DrawList, Paint, PathVerb, Stroke, Width, arc_verbs,
};
use crate::geom::{Point, Rect, Size};
use crate::tree::{AxisConstraint, Constraints, Key, NodeKind, Props, ViewNode};

/// Logical extent of the [`IconMark::Check`] node on both axes.
///
/// Matches the Carbon small-toggle handle (`convert.to-rem(10px)`, slice-f)
/// and the status marker. The Carbon tick itself is the 6×5
/// `.cds--toggle__check` path, centred in this box.
const CHECK_BOX: f32 = 10.0;

/// Carbon's glyph box for a control's icon: 16×16 (`convert.to-rem(16px)`
/// on `.cds--accordion__arrow`, `.cds--snippet__icon`,
/// `.cds--search-magnifier-icon`, `.cds--side-nav__submenu-chevron > svg`,
/// the date picker's calendar and the tag's close, each sourced in the
/// slice that owns the component).
const GLYPH_BOX: f32 = 16.0;

/// Carbon's glyph box for a UI shell header action: 20×20. Not in the
/// inventory slices — `HeaderMenuButton.tsx` renders `<Menu size={20} />` /
/// `<Close size={20} />` and the reference app's `HeaderGlobalAction`s
/// render their icons at `size={20}` (`ignored/carbon-ref/src/pages.jsx`).
const HEADER_BOX: f32 = 20.0;

/// The box every [`IconMark::BulletDisc`]-family mark draws in, whichever
/// [`IconBox`] a caller names: 16, which is `list.rs`'s
/// `MARKER_COLUMN_UNORDERED` — Carbon's `$spacing-05` hang
/// (`_list.scss:87`). The mark and the column it hangs in are one number,
/// so a bullet is centred in its own column by construction. The same
/// arrangement, and the same reason, as [`CHECK_BOX`].
const BULLET_BOX: f32 = 16.0;

/// The centre of [`BULLET_BOX`]. Every bullet is symmetric about it and
/// every edge lands on a whole unit, so nothing snaps off centre at 1x
/// (`.agents/notes/proposed/bug-fix/2026-09-04-a-half-pixel-inset-snaps-a-\
/// small-mark-off-centre.md`).
const BULLET_CENTER: Point = Point { x: 8.0, y: 8.0 };

/// Half the extent of a filled bullet: a disc of radius 3 and a 6×6 square
/// both span 5 to 11, which is the mass Carbon's own `\0025AA` renders at
/// `$body-01`.
const BULLET_RADIUS: f32 = 3.0;

/// The stroke [`IconMark::BulletCircle`] rings with, and half the height of
/// [`IconMark::BulletDash`]'s bar. One unit, so the mark reads at 1x without
/// the ring closing up.
const BULLET_BAND: f32 = 1.0;

/// Bézier handle length for a quarter circle of unit radius.
const KAPPA: f32 = 0.552_284_8;

/// A named mark [`icon`] can draw.
///
/// The vocabulary is exactly the set of glyphs a shipped component carries.
/// Before 2026-09-04 it was one variant long and every other Carbon icon in
/// this library was spelled as its name in body text, which is most of what
/// made the catalog read as unfinished.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconMark {
    /// Carbon small-toggle on-tick (slice-f `.cds--toggle__check`).
    ///
    /// Source path, viewBox `0 0 6 5`:
    /// `M2.2 2.7L5 0 6 1 2.2 5 0 2.7 1 1.5z`.
    ///
    /// The one mark with its own box: [`CHECK_BOX`] (10), whichever
    /// [`IconBox`] a caller names, because the tick is the toggle handle's
    /// mark and the controls that centre it depend on that number.
    Check,
    /// Carbon `Calendar` (the date picker's field icon).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M26,4h-4V2h-2v2h-8V2h-2v2H6C4.9,4,4,4.9,4,6v20c0,1.1,0.9,2,2,2h20c1.1,0,2-0.9,2-2V6C28,4.9,27.1,4,26,4z
    /// M26,26H6V12h20V26z M26,10H6V6h4v2h2V6h8v2h2V6h4V10z`.
    /// Built from seven snapped rectangles: the frame's four bars, the
    /// header's lower bar, and the two ring stems; the 2-unit corner radius
    /// is half a pixel at 16 and is dropped.
    Calendar,
    /// Carbon `ChevronDown` (a closed dropdown, menu button, accordion
    /// item, expandable table row or side-nav sub-menu).
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M8 11L3 6 3.7 5.3 8 9.6 12.3 5.3 13 6z`; at 32, viewBox `0 0 32 32`:
    /// `M16 22L6 12 7.4 10.6 16 19.2 24.6 10.6 26 12z`. Two parallelograms
    /// split at the vertex.
    ChevronDown,
    /// Carbon `ChevronDown` rotated 180°, which is how Carbon draws every
    /// open state above (`transform: rotate(180deg)` on `.cds--list-box__menu-icon--open`,
    /// `.cds--menu-button__trigger--open svg`, the expanded side-nav
    /// sub-menu; `rotate(-90deg)` from `ChevronRight` on the open accordion
    /// and `rotate(270deg)` on the expanded table row land on the same
    /// glyph). Carbon's own `ChevronUp` is that path mirrored:
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M8 5L13 10 12.3 10.7 8 6.4 3.7 10.7 3 10z`; at 32, viewBox `0 0 32 32`:
    /// `M16 10L26 20 24.6 21.4 16 12.8 7.4 21.4 6 20z`.
    ChevronUp,
    /// Carbon `ChevronLeft` (a calendar's previous-month control).
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M10 13L5 8 10 3 10.7 3.7 6.4 8 10.7 12.3z`; at 32, viewBox
    /// `0 0 32 32`: `M20 26L10 16 20 6 21.4 7.4 12.8 16 21.4 24.6z`. Two
    /// parallelograms split at the vertex, the same anatomy as
    /// [`IconMark::ChevronDown`].
    ChevronLeft,
    /// Carbon `ChevronRight` (a calendar's next-month control, and the
    /// glyph Carbon rotates for the collapsed accordion and table row).
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M6 13L5.3 12.3 9.6 8 5.3 3.7 6 3 11 8z`; at 32, viewBox
    /// `0 0 32 32`: `M12 26L10.6 24.6 19.2 16 10.6 7.4 12 6 22 16z`.
    ChevronRight,
    /// Carbon `Close` (a dismissible tag's remove control, the open UI
    /// shell menu trigger).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M17.4141 16L24 9.4141 22.5859 8 16 14.5859 9.4143 8 8 9.4141 14.5859 16 8 22.5859 9.4143 24 16 17.4141 22.5859 24 24 22.5859 17.4141 16z`.
    /// Two diagonal bars, each a convex quad, crossing at the centre.
    Close,
    /// Carbon `Copy` (the code snippet's copy button).
    ///
    /// Source paths, viewBox `0 0 32 32`:
    /// `M28,10V28H10V10H28m0-2H10a2,2,0,0,0-2,2V28a2,2,0,0,0,2,2H28a2,2,0,0,0,2-2V10a2,2,0,0,0-2-2Z`
    /// and `M4,18H2V4A2,2,0,0,1,4,2H18V4H4Z`. The front square is four
    /// snapped bars and the back sheet's L is two; the 2-unit corner radii
    /// are a pixel at 16 and are dropped.
    Copy,
    /// Carbon `Add` (the number input's increment stepper).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M17 15L17 8 15 8 15 15 8 15 8 17 15 17 15 24 17 24 17 17 24 17 24 15z`.
    /// Two snapped bars crossing at the centre.
    Add,
    /// Carbon `Subtract` (the number input's decrement stepper).
    ///
    /// Source path, viewBox `0 0 32 32`: `M8 15H24V17H8z`. One snapped bar.
    Subtract,
    /// Carbon `Search` (the search field's magnifier, a header action).
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M15,14.3L10.7,10c1.9-2.3,1.6-5.8-0.7-7.7S4.2,0.7,2.3,3S0.7,8.8,3,10.7c2,1.7,5,1.7,7,0l4.3,4.3L15,14.3z
    /// M2,6.5C2,4,4,2,6.5,2S11,4,11,6.5S9,11,6.5,11S2,9,2,6.5z`; at 32,
    /// viewBox `0 0 32 32`:
    /// `M29,27.5859l-7.5521-7.5521a11.0177,11.0177,0,1,0-1.4141,1.4141L27.5859,29ZM4,13a9,9,0,1,1,9,9A9.01,9.01,0,0,1,4,13Z`.
    /// The lens is a ring, drawn as a stroked ellipse down the centre of
    /// Carbon's band; the handle is one filled quad.
    Search,
    /// Carbon `Menu` (the closed UI shell menu trigger, the "hamburger").
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M2 12H14V13H2zM2 9H14V10H2zM2 6H14V7H2zM2 3H14V4H2z`; at 20, viewBox
    /// `0 0 20 20`:
    /// `M2 14.8H18V16H2zM2 11.2H18V12.4H2zM2 7.6H18V8.8H2zM2 4H18V5.2H2z`.
    /// Four snapped bars.
    Menu,
    /// Carbon `Notification` (the UI shell's notifications action).
    ///
    /// Source path at 16, viewBox `0 0 16 16`:
    /// `M14.4,10.1L13,8.8V6.5c0-2.6-1.9-4.7-4.5-5v-1h-1v1C5,1.8,3,3.9,3,6.5v2.3l-1.4,1.3c-0.1,0.1-0.2,0.2-0.1,0.4V12c0,0.3,0.2,0.5,0.4,0.5c0,0,0,0,0.1,0h3.5C5.5,13.9,6.6,15,8,15s2.5-1.1,2.5-2.5H14c0.3,0,0.5-0.2,0.5-0.4c0,0,0,0,0-0.1v-1.5C14.5,10.4,14.4,10.2,14.4,10.1z
    /// M8,14c-0.8,0-1.5-0.7-1.5-1.5h3C9.5,13.3,8.8,14,8,14z
    /// M13.5,11.5h-11v-0.8l1.3-1.4C3.9,9.3,4,9.1,4,9V6.5c0-2.2,1.8-4,4-4s4,1.8,4,4V9c0,0.1,0.1,0.3,0.1,0.4l1.4,1.3V11.5z`;
    /// at 32, viewBox `0 0 32 32`:
    /// `M28.7071,19.293,26,16.5859V13a10.0136,10.0136,0,0,0-9-9.9492V1H15V3.0508A10.0136,10.0136,0,0,0,6,13v3.5859L3.2929,19.293A1,1,0,0,0,3,20v3a1,1,0,0,0,1,1h7v.7768a5.152,5.152,0,0,0,4.5,5.1987A5.0057,5.0057,0,0,0,21,25V24h7a1,1,0,0,0,1-1V20A1,1,0,0,0,28.7071,19.293ZM19,25a3,3,0,0,1-6,0V24h6Zm8-3H5V20.4141L7.707,17.707A1,1,0,0,0,8,17V13a8,8,0,0,1,16,0v4a1,1,0,0,0,.293.707L27,20.4141Z`.
    /// An outline glyph with two holes, so it is drawn as strokes down the
    /// centre of Carbon's band: the bell body as one closed path, the
    /// clapper as one open arc, the knob as a snapped bar.
    Notification,
    /// Carbon `Switcher` (the UI shell's app switcher action).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M14 4H18V8H14zM4 4H8V8H4zM24 4H28V8H24zM14 14H18V18H14zM4 14H8V18H4zM24 14H28V18H24zM14 24H18V28H14zM4 24H8V28H4zM24 24H28V28H24z`.
    /// Nine snapped squares, Carbon's own 4-on-10-pitch numbers scaled for
    /// [`IconBox::Glyph`]. [`IconBox::Header`] does **not** scale that same
    /// path — see `switcher`'s doc for the half-device-pixel column it used
    /// to land on (`ROUND3-DEFECTS.md` row 40, "this 3x3 dot icon is
    /// rendering poorly").
    Switcher,
    /// Carbon `CaretLeft` (pagination's Previous button).
    ///
    /// Source path at 16, viewBox `0 0 16 16`: `M10 12L5 8 10 4z`; at 32,
    /// viewBox `0 0 32 32`: `M20 24L10 16 20 8z`. One filled triangle
    /// pointing left, on whole units at 16 so no vertex lands on a half
    /// pixel.
    CaretLeft,
    /// Carbon `CaretRight` (pagination's Next button).
    ///
    /// Source path at 16, viewBox `0 0 16 16`: `M6 4L11 8 6 12z`; at 32,
    /// viewBox `0 0 32 32`: `M12 8L22 16 12 24z`. [`IconMark::CaretLeft`]
    /// mirrored.
    CaretRight,
    /// Carbon `CheckmarkOutline` (a complete progress-indicator step).
    ///
    /// Source paths, viewBox `0 0 32 32`:
    /// `M16,2A14,14,0,1,0,30,16,14,14,0,0,0,16,2Zm0,26A12,12,0,1,1,28,16,12,12,0,0,1,16,28Z`
    /// and `M14 21.414L9 16.413 10.413 15 14 18.586 21.585 11 23 12.415 14 21.414z`.
    /// The ring, 14 outside and 12 inside, is one stroked ellipse down the
    /// centre of the band; the check is the same thick chevron as
    /// [`IconMark::Check`], split into two convex quads.
    CheckmarkOutline,
    /// Carbon `CircleDash` (a not-started progress-indicator step).
    ///
    /// Source path, viewBox `0 0 32 32`: ten dashes, each an 18° arc of the
    /// band between radius 12 and 14, on a 36° pitch starting at three
    /// o'clock — `M27.4 19.7l1.9.6A15.47 15.47 0 0030 16H28A11.48 11.48 0
    /// 0127.4 19.7z` is the first, and the other nine follow round the
    /// circle. Each dash is one stroked arc down the centre of the band.
    CircleDash,
    /// Carbon `Incomplete` (the current progress-indicator step).
    ///
    /// Source path, viewBox `0 0 32 32`: `M16 30V2a14 14 0 000 28z` is the
    /// solid left half; `M23.7642 6.8593l1.2851-1.5315A13.976 13.976 0
    /// 0020.8672 2.887l-.6836 1.8776A11.9729 11.9729 0 0123.7642 6.8593z`
    /// and three more like it are four 20° dashes of the band on a 40°
    /// pitch, symmetric about three o'clock, so the gap sits at three
    /// o'clock. The half disc is one closed path of two quarter arcs; the
    /// dashes are stroked arcs.
    Incomplete,
    /// Carbon `Checkmark` (the selected option of a list box: dropdown,
    /// select, selectable menu item). Not [`IconMark::Check`], which is the
    /// toggle handle's own 6×5 tick in its 10-unit box; this is the 16-unit
    /// glyph a row carries.
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M13 24L4 15 5.414 13.586 13 21.171 26.586 5.586 28 7z`. A thick
    /// chevron, split at the inner V into two convex quads the same way the
    /// toggle's tick is.
    Checkmark,
    /// Carbon `ErrorFilled`, the notification title's status glyph when
    /// `kind: 'error'`. Slice-c's Notification section leaves "exact
    /// status-icon glyph names" Unverified; the vendored package settles it
    /// — `Notification.tsx`'s `iconTypes` map binds `error` to
    /// `ErrorFilled` (MEASURED
    /// `ignored/carbon-ref/node_modules/@carbon/react/lib/components/
    /// Notification/Notification.js:139`), so [`IconMark::WarningFilled`],
    /// [`IconMark::InformationFilled`] and [`IconMark::CheckmarkFilled`]
    /// below are read from the same map, not guessed.
    ///
    /// Source path, viewBox `0 0 32 32`: the ring is
    /// `M16,2A13.914,13.914,0,0,0,2,16,13.914,13.914,0,0,0,16,30,
    /// 13.914,13.914,0,0,0,30,16,13.914,13.914,0,0,0,16,2Z`; the diagonal
    /// slash cut through it is
    /// `M21.4449,23L9,10.5557,10.5557,9,23,21.4448Z` (both MEASURED
    /// `@carbon/icons-react` 11.72.0's `ErrorFilled.js`, the same vendored
    /// copy this file's header names).
    ///
    /// There is no fill-with-a-hole command in this draw list
    /// (`draw-list.md` §2), so Carbon's solid disc with the slash punched
    /// through it cannot be drawn as Carbon draws it — a single
    /// `currentColor` path relies on the browser's non-zero fill rule to
    /// turn the second subpath into a hole, and `DrawList::new` checks one
    /// subpath's convexity at a time, never two subpaths' interaction.
    /// [`IconMark::ErrorFilled`] and the three below instead draw a ring
    /// ([`STATUS_RING_BAND`], twice [`IconMark::CheckmarkOutline`]'s band,
    /// so a status glyph reads bolder than the progress-step ring it would
    /// otherwise be indistinguishable from) and paint the kind's own mark
    /// solid inside it, rather than leaving it as a hole. The slash is
    /// Carbon's own quad, not re-derived or extended to the rim: its
    /// corners already sit about 5 units short of the ring on each end.
    ErrorFilled,
    /// Carbon `WarningAltFilled`, the form-family **warning** glyph,
    /// paired with [`IconMark::ErrorFilled`] the way Carbon pairs
    /// `WarningAltFilled` (warning) with `WarningFilled` (invalid) across
    /// every form field through `useNormalizedInputProps` (FR-018,
    /// spec 008 T036). The pairing is one shared convention here, not a
    /// per-component choice: [`super::field::warning_helper`] and its
    /// [`super::field::invalid_helper`] sibling draw the two marks, and
    /// every form-family constructor reaches them.
    ///
    /// **The silhouette is the channel, not the hue.** The operator is
    /// red-green colour blind and this mark's partner is a circle-with-
    /// slash; triangle-with-bang against that is a distinction no colour
    /// simulation has to survive (spec 008 T039). Carbon's own pair —
    /// `WarningFilled` against `WarningAltFilled`, two rings' worth of
    /// bang — differs by glyph detail alone, which is the bar and not the
    /// pattern.
    ///
    /// `ignored/carbon-ref/` is not on this machine, so the 32-unit
    /// outline is reconstructed in this file's own ring-and-mark
    /// convention rather than re-read from the package — a triangle band
    /// ([`STATUS_RING_BAND`] wide, the same band the `*Filled` status
    /// glyphs stroke) with the `!` solid inside, the same workaround
    /// [`IconMark::ErrorFilled`]'s doc gives for a punched fill. The
    /// source names come from the in-repo inventory record
    /// (`.agents/research/08-25-2026/Carbon-Component-Inventory/
    /// slice-d.md:41`, `slice-e.md:42`: `WarningAltFilled` is the
    /// warning-state glyph the shared hook pairs with `WarningFilled`),
    /// the citation shape [`crate::component::tokens::BUTTON_DANGER_PRIMARY`]
    /// takes when the package is absent. **Unverified**: the exact
    /// `WarningAltFilled.js` outline; the triangle's corner radii are
    /// dropped like [`IconMark::Calendar`]'s, and the band's corners are
    /// the overlap of two 4-unit bands rather than Carbon's mitre.
    WarningAltFilled,
    /// Carbon `WarningFilled`, `kind: 'warning'` (same source and the same
    /// reasoning as [`IconMark::ErrorFilled`]).
    ///
    /// Source path, viewBox `0 0 32 32`: ring
    /// `M16,2C8.3,2,2,8.3,2,16s6.3,14,14,14s14-6.3,14-14C30,8.3,23.7,2,16,2z`;
    /// the `!`'s stem `M14.9,8H17.1V19H14.9z` and dot, centre `(16, 23.5)`
    /// radius `1.5` (MEASURED `WarningFilled.js`).
    WarningFilled,
    /// Carbon `InformationFilled`, `kind: 'info'` (same source and the same
    /// reasoning as [`IconMark::ErrorFilled`]).
    ///
    /// Source path, viewBox `0 0 32 32`: ring
    /// `M16,2A14,14,0,1,0,30,16,14,14,0,0,0,16,2Z`; the `i`'s dot, centre
    /// `(16, 9.5)` radius `1.5`, over a stem (MEASURED
    /// `InformationFilled.js`). Carbon's stem has a serif foot
    /// (`...H12v-2.25h2.875v-5.75H13v-2.25h4.125v8H20Z`, a two-width step);
    /// this draws one bar, `(14.9, 13)` to `(17.1, 24)`, the same width as
    /// [`IconMark::WarningFilled`]'s stem — the foot is a detail this file
    /// already drops elsewhere (see [`calendar`]'s corner radius).
    InformationFilled,
    /// Carbon `CheckmarkFilled`, `kind: 'success'` (same source and the
    /// same reasoning as [`IconMark::ErrorFilled`]).
    ///
    /// Source path, viewBox `0 0 32 32`: ring
    /// `M16,2A14,14,0,1,0,30,16,14,14,0,0,0,16,2Z`; the tick,
    /// `M14,21.591L9,16.591,10.591,15,14,18.409,21.41,11,23.005,12.585z`
    /// (MEASURED `CheckmarkFilled.js`), the same thick-chevron anatomy as
    /// [`IconMark::Checkmark`] — split at the inner V into two convex
    /// quads — sized to sit inside the ring instead of the whole 32-unit
    /// box.
    CheckmarkFilled,
    /// Carbon `CaretDown` (the tree view's expand control:
    /// `TreeNode.tsx` renders `<CaretDown className={toggleClasses} />` on
    /// every parent row, MEASURED
    /// `ignored/carbon-ref/node_modules/@carbon/react/lib/components/
    /// TreeView/TreeNode.js:303`).
    ///
    /// Source path, viewBox `0 0 32 32`: `M24 12L16 22 8 12z`. Carbon ships
    /// no 16 or 20 path for this glyph — only `glyph` (an `0 0 8 4` box the
    /// React component reaches only at the string `size="glyph"`, which
    /// `TreeNode` never passes) and 32 — so the same rule
    /// [`IconMark::CaretLeft`] documents applies: the 32 master, scaled.
    /// One filled triangle, [`IconMark::CaretLeft`]'s anatomy rotated 90°.
    CaretDown,
    /// Carbon `Edit` (an editable data-table cell's pencil, rows 09 and
    /// 31).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M2 26H30V28H2zM25.4 9c.8-.8.8-2 0-2.8l-3.6-3.6c-.8-.8-2-.8-2.8 0l-15
    /// 15V24h6.4L25.4 9zM20.4 4L24 7.6l-3 3L17.4 7 20.4 4zM6 22v-3.6l10-10
    /// 3.6 3.6-10 10H6z`. Carbon draws the pencil as one outline with two
    /// slightly rounded corners at the tip — `contracts/draw-list.md` §5
    /// refuses filling that directly, and rounding it away for two corners
    /// this small is not worth a bespoke bézier decomposition — and, in the
    /// same `d`, its own two convex sub-shapes: the tip's ferrule (a
    /// rhombus) and the shaft (a pentagon). This draws those two plus the
    /// underline bar and skips the outline. The ferrule and the shaft do
    /// not quite share an edge in Carbon's own numbers — a gap of about two
    /// source units, one logical unit at [`GLYPH_BOX`] — which this file
    /// leaves as Carbon states it rather than closing.
    Edit,
    /// A list's unordered marker, a **filled disc** — CSS
    /// `list-style-type: disc`, Word's first bullet level, and org-mode's
    /// first `org-superstar` glyph.
    ///
    /// **Not a Carbon icon, and deliberately so.** `_list.scss` writes its
    /// two markers as `::before` *text* — `content: '\002013'` (en dash) at
    /// level 1 and `'\0025AA\00FE0E'` (black small square) at level 2,
    /// MEASURED
    /// `ignored/carbon-ref/node_modules/@carbon/styles/scss/components/list/
    /// _list.scss:85,91` — and ships no disc and no ring at all. The
    /// operator asked for the Word / org-mode set on 2026-09-05
    /// (`.agents/carbon-waves/ROUND4-DEFECTS.md` R7); this and its three
    /// siblings are that set, drawn rather than typed for the reason every
    /// other mark in this file is drawn. A marker that is a character in a
    /// string cannot be sized, centred or snapped apart from the label's
    /// font, and `list.rs`'s module doc records what that looked like: the
    /// operator called row 16 "badly formatted markdown", twice.
    ///
    /// Geometry, canvas-local in [`BULLET_BOX`]: a disc of
    /// [`BULLET_RADIUS`] on [`BULLET_CENTER`], edges on whole units at 5
    /// and 11.
    BulletDisc,
    /// A list's unordered marker, a **hollow ring** — CSS
    /// `list-style-type: circle`, Word's and org-mode's second level. Same
    /// source and the same reasoning as [`IconMark::BulletDisc`].
    ///
    /// Geometry: a ring of radius 2.5 on [`BULLET_CENTER`], stroked
    /// [`BULLET_BAND`] wide, so the band's own edges land on 5/6 and 10/11
    /// and the outer extent matches [`IconMark::BulletDisc`]'s 6.
    BulletCircle,
    /// A list's unordered marker, a **filled square** — CSS
    /// `list-style-type: square`, Word's third level, and the drawn form of
    /// Carbon's own nested `'\0025AA\00FE0E'` (`_list.scss:91`). Same
    /// source and the same reasoning as [`IconMark::BulletDisc`].
    ///
    /// Geometry: a snapped 6×6 rectangle from (5, 5) to (11, 11), the same
    /// span as [`IconMark::BulletDisc`]'s diameter.
    BulletSquare,
    /// A list's unordered marker, an **en dash** — the drawn form of
    /// Carbon's own level-1 `content: '\002013'` (`_list.scss:85`), and
    /// org-mode's plain `-`. Same source and the same reasoning as
    /// [`IconMark::BulletDisc`].
    ///
    /// Geometry: a snapped bar from (4, 7) to (12, 9), 8 wide and
    /// [`BULLET_BAND`]×2 tall, which is the proportion an en dash renders at
    /// in `$body-01`.
    BulletDash,
    /// Carbon `Folder` (a closed directory in a file tree).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M11.17,6l3.42,3.41.58.59H28V26H4V6h7.17m0-2H4A2,2,0,0,0,2,6V26a2,2,0,0,0,2,2H28a2,2,0,0,0,2-2V10a2,2,0,0,0-2-2H16L12.59,4.59A2,2,0,0,0,11.17,4Z`.
    /// An outline band 2 wide: the left, top, right and bottom as snapped
    /// bars, and the tab's 45 degree slope as one convex quad. The 2-unit
    /// corner radii are a pixel at 16 and are dropped.
    Folder,
    /// Carbon `FolderOpen` (an open directory in a file tree).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M28,8H20.8284L17.4143,4.5859A2,2,0,0,0,16,4H4A2,2,0,0,0,2,6V26a2,2,0,0,0,2,2H28a2,2,0,0,0,2-2V10A2,2,0,0,0,28,8ZM8,26V14h8v6.17l-2.59-2.58L12,19l5,5,5-5-1.41-1.41L18,20.17V14a2.0025,2.0025,0,0,0-2-2H8a2.0025,2.0025,0,0,0-2,2V26H4V6H16l4,4h8v2H22v2h6V26Z`.
    /// The folder's outline as snapped bars and one slope quad, the inner
    /// frame's left and top bars and stem as snapped bars, and the arrow's
    /// two wings and the notch between them as three convex pieces. The
    /// 2-unit corner radii are dropped.
    FolderOpen,
    /// Carbon `Document` (a file in a file tree).
    ///
    /// Source paths, viewBox `0 0 32 32`:
    /// `M25.7,9.3l-7-7C18.5,2.1,18.3,2,18,2H8C6.9,2,6,2.9,6,4v24c0,1.1,0.9,2,2,2h16c1.1,0,2-0.9,2-2V10C26,9.7,25.9,9.5,25.7,9.3z
    /// M18,4.4l5.6,5.6H18V4.4z M24,28H8V4h8v6c0,1.1,0.9,2,2,2h6V28z`,
    /// `M10 22H22V24H10z` and `M10 16H22V18H10z`. The sheet's frame is
    /// snapped bars, the folded corner is its bars plus one trapezoid for
    /// the diagonal, and the two text lines are snapped bars. The 2-unit
    /// corner radii are dropped.
    Document,
    /// Carbon `launch` (a link that points elsewhere: a symlink inside the
    /// project).
    ///
    /// Source paths, viewBox `0 0 32 32`:
    /// `M26,28H6a2.0027,2.0027,0,0,1-2-2V6A2.0027,2.0027,0,0,1,6,4H16V6H6V26H26V16h2V26A2.0027,2.0027,0,0,1,26,28Z`
    /// and `M20 2 20 4 26.586 4 18 12.586 19.414 14 28 5.414 28 12 30 12 30 2 20 2z`.
    /// The open box and the arrowhead's arms are snapped bars and the shaft
    /// is one convex quad.
    Launch,
    /// [`IconMark::Launch`] with a boundary bar down its left edge, from
    /// (0, 2) to (2, 30): a link that leaves the project. Petra's own; Carbon
    /// has no boundary form.
    LaunchOutside,
    /// Carbon `unlink` (a broken link).
    ///
    /// Source paths, viewBox `0 0 32 32`: four 2 by 4 tick bars at (11, 2),
    /// (2, 11), (26, 19) and (19, 26); two 2 by 4.83 ticks turned by 45
    /// degrees about (6, 6) and (26, 26); and the two link halves, each a
    /// straight side, a half turn between radius 4 and radius 6 about
    /// (10.04, 21.96) or (21.96, 10.04), and a straight side. The ticks are
    /// bars and quads; each half is one stroke down its band's centreline.
    Unlink,
    /// Carbon `locked` (a path the daemon cannot read).
    ///
    /// Source path, viewBox `0 0 32 32`:
    /// `M24,14H22V8A6,6,0,0,0,10,8v6H8a2,2,0,0,0-2,2V28a2,2,0,0,0,2,2H24a2,2,0,0,0,2-2V16A2,2,0,0,0,24,14ZM12,8a4,4,0,0,1,8,0v6H12ZM24,28H8V16H24Z`.
    /// The body and the shackle's legs are snapped bars; the arch is one
    /// stroke at radius 5, the centreline of Carbon's 4-to-6 band.
    Locked,
    /// Carbon `view--off` (a directory nothing watches).
    ///
    /// Source: the eye's two arcs, its radius-4-to-6 pupil, and the slash
    /// from (2, 28.59) to (30, 3.41), viewBox `0 0 32 32`. The lens is a
    /// stroked ellipse with radii (14, 10), the pupil a stroked ring at
    /// radius 5, the slash one quad. Carbon breaks the lens and the pupil
    /// where the slash crosses; one ink cannot cut a gap, so they meet.
    ViewOff,
    /// [`IconMark::Folder`]'s outline cut into dashes, about 4 on and 2.5
    /// off, with a dash at both ends of every side so the corners stay
    /// closed: a folder that is missing. Petra's own; Carbon's
    /// `folder--off` slashes the folder instead, which reads as "off", not
    /// "absent".
    FolderDashed,
    /// Carbon `branch` (a repository boundary).
    ///
    /// Source: rings between radius 2 and 4 about (8, 6), (8, 26) and
    /// (24, 6); the trunk down x 7 to 9; the side branch down x 23 to 25,
    /// turning about (20, 14) into the cross bar y 17 to 19, turning about
    /// (12, 22) onto the trunk. viewBox `0 0 32 32`. Rings and turns are
    /// strokes at the band's centreline; straight runs are bars.
    Branch,
    /// [`IconMark::Branch`] with a second leaf, a ring about (24, 26) hung
    /// from the cross bar: a linked worktree. Petra's own.
    BranchWorktree,
    /// A branch in a box: a submodule. Petra's own. The box is snapped bars
    /// on the 32 box's edge; inside it, three radius-2.5 rings, a trunk and
    /// one diagonal, because Carbon's curved branch does not read at 16
    /// inside a frame.
    BranchBoxed,
    /// Carbon `unknown`: a diamond holding a question mark, the shape of
    /// U+FFFD, the replacement character (a name that is not UTF-8).
    ///
    /// Source paths, viewBox `0 0 32 32`: the diamond from (16, 2) to
    /// (30, 16), the hook
    /// `M17,19h-2v-4h2c1.103,0,2-0.897,2-2s-0.897-2-2-2h-2c-1.103,0-2,0.897-2,2v0.5h-2V13c0-2.206,1.794-4,4-4h2c2.206,0,4,1.794,4,4s-1.794,4-4,4V19z`
    /// and the dot at (16, 22.5) radius 1.5. The diamond is a closed stroke
    /// at Petra's 2-unit band, inset so its outer edge sits where Carbon's
    /// does; the hook is two strokes and a bar.
    Unknown,
    /// [`IconMark::Document`]'s sheet with a cross where its text lines
    /// were: a definition file that does not parse. Petra's own.
    DocumentInvalid,
    /// A circle outline, outer edge 4 to 28 of the 32 box. Petra's own.
    /// The outline form of a three-fill shape: "none of it" (see
    /// [`IconMark::CircleHalf`] and [`IconMark::CircleFilled`]).
    Circle,
    /// [`IconMark::Circle`] with its lower half filled: "part of it". The
    /// lower half, not the left, so it never reads as [`IconMark::Incomplete`].
    CircleHalf,
    /// [`IconMark::Circle`] filled: "all of it".
    CircleFilled,
    /// A square outline with a horizontal bar across its middle, from x 10
    /// to 22. Petra's own.
    SquareBar,
    /// [`IconMark::SquareBar`] with the band below the bar filled.
    SquareBarHalf,
    /// [`IconMark::SquareBar`] filled, the bar left open as a slot: four
    /// snapped bars around it, because one ink cannot cut a hole.
    SquareBarFilled,
    /// A triangle outline holding an exclamation mark. Petra's own, drawn
    /// at the 2-unit band rather than as Carbon's `warning--alt`, which
    /// carries severity in the status vocabulary.
    TriangleAlert,
    /// [`IconMark::TriangleAlert`] with its lower half by area filled (from
    /// y 20) and the exclamation's dot left open in it as a gap.
    TriangleAlertHalf,
    /// [`IconMark::TriangleAlert`] filled, the exclamation left open: the
    /// convex pieces either side of and between its stem and dot.
    TriangleAlertFilled,
    /// Two small square outlines, top left and bottom right, and an arrow
    /// from the first to the second: something moved. Petra's own.
    SquaresArrow,
    /// [`IconMark::SquaresArrow`] with the second square filled.
    SquaresArrowHalf,
    /// [`IconMark::SquaresArrow`] with both squares filled.
    SquaresArrowFilled,
    /// A square outline holding a plus. Petra's own.
    SquarePlus,
    /// [`IconMark::SquarePlus`] with the square cut into dashes, about 4 on
    /// and 3 off, a dash at both ends of every side so the corners stay
    /// closed: something new that is not yet kept.
    SquarePlusDashed,
    /// A square outline inside a square outline. Petra's own.
    SquareInSquare,
    /// An arrow pointing up: a stem and a head of two 45 degree bands.
    /// Petra's own.
    ArrowUp,
    /// [`IconMark::ArrowUp`] mirrored top to bottom.
    ArrowDown,
    /// An up arrow with a question mark to its right: not known. Petra's own.
    ArrowQuestion,
    /// An up arrow with a cross to its right: gone. Petra's own.
    ArrowCross,
    /// [`IconMark::ArrowUp`] with its stem cut into dashes: not linked.
    /// Petra's own.
    ArrowDashed,
    /// Two arrows chasing round a circle, each arc 125 degrees with a
    /// triangular head: something part way through. Petra's own.
    ArrowsLoop,
    /// A square outline holding three dots in a row: more than is shown.
    /// Petra's own.
    SquareEllipsis,
    /// A sieve: a rim bar, a half-circle bowl under it, and five holes.
    /// Petra's own.
    Sieve,
    /// An hourglass: top and bottom bars, an empty upper bulb, a filled lower
    /// bulb. Petra's own.
    Hourglass,
    /// An octagon outline holding a cross: stopped by a fault. Petra's own;
    /// [`IconMark::ErrorFilled`] is Carbon's slashed disc and stays the
    /// status silhouette.
    OctagonCross,
    /// An octagon outline holding a horizontal bar: stopped on purpose.
    /// Petra's own.
    OctagonBar,
    /// Petra's [`IconMark::Folder`] with its bottom edge broken and a crack up
    /// its face. Petra's own.
    FolderCracked,
    /// Petra's [`IconMark::Folder`] with a person badge (a head and a
    /// shoulder arc) at its lower right: in use by someone. Petra's own.
    FolderPerson,
    /// A cloud outline: a flat base and three bumps, one closed stroked path.
    /// Petra's own.
    Cloud,
    /// A circle outline holding an exclamation mark. Petra's own; the
    /// outline keeps it apart from the filled status silhouettes.
    CircleExclamation,
    /// A filled diamond, its corners on the box's midlines. Petra's own.
    DiamondFilled,
    /// A filled disc with a bar under it. Petra's own.
    DiscOnBar,
    /// A bulb: a ring of glass on a neck and two cap bars. Petra's own,
    /// after Carbon `idea`; a code action menu's fix row wears it.
    Lightbulb,
    /// [`IconMark::Lightbulb`] with a four-point spark at its upper right:
    /// the preferred fix. The spark is the shape that tells them apart.
    LightbulbSpark,
    /// Carbon `document--add`: [`IconMark::Document`]'s sheet without its
    /// text lines, a `+` badge at its lower right (a new file).
    DocumentAdd,
    /// Carbon `folder--add`: [`IconMark::Folder`] with a `+` badge at its
    /// lower right (a new folder).
    FolderAdd,
    /// Carbon `folder--move-to`: a folder holding a right-pointing arrow
    /// (move into another folder).
    FolderMoveTo,
    /// Carbon `trash-can`: handle, lid, body and two slats.
    TrashCan,
    /// Carbon `undo`: a left-pointing head on a stem that turns back down a
    /// half circle.
    Undo,
    /// Carbon `collapse-all`: a box with two receding corner brackets behind
    /// it.
    CollapseAll,
    /// An editor's replace: an outlined box, a bent arrow, a filled box.
    Replace,
    /// An editor's replace all: an outlined box, a bent arrow, two filled
    /// boxes.
    ReplaceAll,
    /// Carbon `stop--filled-alt`: one filled square.
    Stop,
    /// Carbon `view`: the eye, open. [`IconMark::ViewOff`] without the
    /// slash: the lens a stroked ellipse with radii (14, 10) and the pupil a
    /// stroked ring at radius 5, viewBox `0 0 32 32`. An editor's "open
    /// preview" action wears it.
    View,
    /// Carbon `pin`: a push-pin tilted 45 degrees, needle down-left. Filled
    /// shapes in the 32-unit viewBox: the needle (a 2-wide band), the tapered
    /// body and the flat cap (a 14-wide band). A pinned document tab wears
    /// it.
    Pin,
    /// An editor's find in selection: three lines of text, the last one
    /// short, held between a selection's two corner brackets.
    Selection,
    /// Carbon `terminal`: a window frame holding a `>` prompt and a cursor
    /// bar. A terminal's row in a panel's list wears it.
    Terminal,
    /// Carbon `split-screen`: a window frame cut in two by an upright bar.
    /// A panel's "split" action wears it.
    SplitScreen,
}

/// The box a mark is drawn in: which of Carbon's two glyph sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconBox {
    /// [`GLYPH_BOX`], 16: a control's icon.
    Glyph,
    /// [`HEADER_BOX`], 20: a UI shell header action's icon.
    Header,
}

/// The fill a mark is drawn in.
///
/// Named arms and not a free token string, so a caller cannot invent a tone
/// (gate C1-8) and so the choice reads as what it is: which ground the mark
/// sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconTone {
    /// `text.on-accent`: the mark sits on an accent fill (the toggle's on
    /// track, a checked box). The default, and what every mark drew before
    /// the slot existed.
    OnAccent,
    /// `icon-primary`: the mark sits on a layer and is the control's own
    /// mark (a chevron, a close, a stepper).
    Primary,
    /// `icon-secondary`: the mark sits on a layer and is furniture (the
    /// search field's magnifier, a resting header action).
    Secondary,
    /// `icon-disabled`: the mark is a control's own mark and the control is
    /// unavailable (pagination's Previous on page 1). Carbon's
    /// `$icon-disabled` is `$icon-primary` at 25%, and the caret is the
    /// only thing in an icon button, so a caret drawn at the live tone would
    /// leave a disabled button indistinguishable from a live one.
    Disabled,
    /// `accent.primary`: the mark sits on a layer and **is** the accent —
    /// Carbon's `fill: $interactive` on a complete or current progress step
    /// (`_progress-indicator.scss`, `.cds--progress-step svg`).
    Accent,
    /// `icon-inverse`: the mark sits on the **inverse ground** —
    /// `layer-selected-inverse`, the content switcher's selected tab, whose
    /// label takes `text-inverse` beside it (slice-b content-switcher
    /// anatomy 5: `fill: $icon-secondary` unselected, `$icon-inverse` when
    /// selected). Carbon's `$icon-inverse` is `token::shipped`'s inverse
    /// family (`focus-inverse`, `icon-inverse`, `layer-selected-inverse`),
    /// and the name sat there unre-exported until the icon-only tab needed
    /// it — the [`SUPPORT_ERROR`] story one file over.
    ///
    /// [`SUPPORT_ERROR`]: super::tokens::SUPPORT_ERROR
    Inverse,
    /// `support-error`: the mark sits on a layer and says the control it
    /// leads is destructive. The danger button's own tone —
    /// [`super::button`]'s doc carries the measurements (3.75:1 on the
    /// grey button fill, ΔE\*ab 47.2 protanope / 76.3 deuteranope apart
    /// from it), and this is a name rather than a free token string for the
    /// reason every other arm is a name: gate C1-8 refuses a component that
    /// invents a hue, and `support-error` is a shipped token this enum is
    /// merely pointing at.
    ///
    /// It has no place on an accent or a red *fill*: `support-error` on
    /// `button-danger-primary` measures 1.18:1. Only on a layer.
    Danger,
}

impl IconTone {
    fn token(self) -> &'static str {
        match self {
            Self::OnAccent => TEXT_ON_ACCENT,
            Self::Primary => ICON_PRIMARY,
            Self::Secondary => ICON_SECONDARY,
            Self::Disabled => ICON_DISABLED,
            Self::Accent => ACCENT_PRIMARY,
            Self::Inverse => ICON_INVERSE,
            Self::Danger => SUPPORT_ERROR,
        }
    }

    /// The `@disabled` partner this tone binds when its control is
    /// [`crate::component::disabled`]: the mark's own live tone named as a
    /// slot, swapped by `crate::token::state`'s precedence chain.
    ///
    /// Two fades, chosen by ground, exactly as Carbon's `$icon-disabled`
    /// family is measured in `token/shipped.rs`: a mark on a layer goes to
    /// `$icon-disabled` (`$icon-primary` at 25%, the family test's pairing),
    /// and a mark on a fill goes to `$icon-on-color-disabled`
    /// (`$icon-on-color` at 25% — and [`Self::OnAccent`]'s
    /// `text.on-accent` is the same ink, so that pairing is the measured
    /// value at the same alpha). [`Self::Accent`] and [`Self::Danger`] are
    /// marks on a layer and take the layer fade: the manifest's Button
    /// disabled row says "all of them; greyed", mark included.
    ///
    /// The binding is declared here, on every mark [`icon_in`] builds, so
    /// the pairing has one home; a component that wants a different
    /// disabled mark binds the same key in its own tokens and wins.
    fn disabled_tone(self) -> &'static str {
        match self {
            Self::OnAccent => ICON_ON_COLOR_DISABLED,
            Self::Primary
            | Self::Secondary
            | Self::Disabled
            | Self::Accent
            | Self::Inverse
            | Self::Danger => ICON_DISABLED,
        }
    }
}

impl IconMark {
    /// The logical extent of this mark's node on both axes at `boxed`.
    #[must_use]
    pub fn extent(self, boxed: IconBox) -> f32 {
        match (self, boxed) {
            (Self::Check, _) => CHECK_BOX,
            (Self::BulletDisc | Self::BulletCircle | Self::BulletSquare | Self::BulletDash, _) => {
                BULLET_BOX
            }
            (_, IconBox::Glyph) => GLYPH_BOX,
            (_, IconBox::Header) => HEADER_BOX,
        }
    }
}

/// A non-interactive visual mark, used inside a labeled control.
///
/// `mark` chooses the picture, drawn at [`IconBox::Glyph`] in
/// [`IconTone::OnAccent`]. No role, no interactions: those belong to the
/// control that contains this node. [`icon_toned`] and [`icon_in`] are the
/// same node with the tone and the box chosen.
#[must_use]
pub fn icon(key: impl Into<Key>, mark: IconMark) -> ViewNode {
    icon_in(key, mark, IconBox::Glyph, IconTone::OnAccent)
}

/// [`icon`] at [`IconBox::Glyph`] in `tone`.
#[must_use]
pub fn icon_toned(key: impl Into<Key>, mark: IconMark, tone: IconTone) -> ViewNode {
    icon_in(key, mark, IconBox::Glyph, tone)
}

/// [`icon`] with both the box and the tone chosen.
#[must_use]
pub fn icon_in(key: impl Into<Key>, mark: IconMark, boxed: IconBox, tone: IconTone) -> ViewNode {
    mark_canvas(key, draw_list(mark, boxed, tone), mark.extent(boxed), tone)
}

/// A mark's canvas node: `list` in a `size` square, its ink bound to
/// `tone` at rest and to the tone's `@disabled` ink on a disabled node.
/// Every mark, named or lettered ([`letter_badge`]), is this node.
fn mark_canvas(key: impl Into<Key>, list: DrawList, size: f32, tone: IconTone) -> ViewNode {
    let mut props = Props {
        canvas: Some(Arc::new(list)),
        ..Props::default()
    };
    // The mark's own `@disabled` ink, per [`IconTone::disabled_tone`]: the
    // canvas names its colours as token references, and the executor's
    // `resolve` swaps the name through this binding for a disabled node
    // (spec 008 FR-024's "bind the component's own `@disabled` tokens where
    // Carbon specifies them" — Carbon specifies `$icon-disabled` /
    // `$icon-on-color-disabled` for every disabled mark).
    //
    // The resting half is the identity binding: the mark's own ink names
    // itself at rest, so the `@disabled` binding decorates a slot the node
    // declares.
    let resting = tone.token();
    props.tokens.insert(resting.to_owned(), t(resting));
    props
        .tokens
        .insert(format!("{resting}@disabled"), t(tone.disabled_tone()));
    ViewNode::new(NodeKind::Canvas, key)
        .with_props(props)
        .with_constraints(Constraints {
            horizontal: AxisConstraint {
                min: Some(size),
                max: Some(size),
                priority: 0,
            },
            vertical: AxisConstraint {
                min: Some(size),
                max: Some(size),
                priority: 0,
            },
        })
}

/// The mark's picture.
///
/// # Panics
/// Never in practice: every glyph is a handful of convex quads, snapped
/// rectangles, ellipses and strokes, well inside every draw-list bound. A
/// panic here means an edit broke a glyph's convexity, which is a defect and
/// not a runtime condition to handle.
fn draw_list(mark: IconMark, boxed: IconBox, tone: IconTone) -> DrawList {
    let color = ColorRef::Token(t(tone.token()).as_str().to_owned());
    let size = mark.extent(boxed);
    let commands = match mark {
        IconMark::Check => check_mark(color),
        IconMark::Calendar => calendar(size / 32.0, color),
        IconMark::ChevronDown => chevron_down(boxed, color),
        IconMark::ChevronUp => chevron_up(boxed, color),
        IconMark::ChevronLeft => chevron_left(boxed, color),
        IconMark::ChevronRight => chevron_right(boxed, color),
        IconMark::Close => close(size / 32.0, color),
        IconMark::Copy => copy(size / 32.0, color),
        IconMark::Add => add(size / 32.0, color),
        IconMark::Subtract => subtract(size / 32.0, color),
        IconMark::Search => search(boxed, color),
        IconMark::Menu => menu(boxed, color),
        IconMark::Notification => notification(boxed, color),
        IconMark::Switcher => switcher(boxed, color),
        IconMark::CaretLeft => caret_left(size / 32.0, color),
        IconMark::CaretRight => caret_right(size / 32.0, color),
        IconMark::CheckmarkOutline => checkmark_outline(size / 32.0, color),
        IconMark::CircleDash => circle_dash(size / 32.0, color),
        IconMark::Incomplete => incomplete(size / 32.0, color),
        IconMark::Checkmark => checkmark(size / 32.0, color),
        IconMark::ErrorFilled => error_filled(size / 32.0, color),
        IconMark::WarningAltFilled => warning_alt_filled(size / 32.0, color),
        IconMark::WarningFilled => warning_filled(size / 32.0, color),
        IconMark::InformationFilled => information_filled(size / 32.0, color),
        IconMark::CheckmarkFilled => checkmark_filled(size / 32.0, color),
        IconMark::CaretDown => caret_down(size / 32.0, color),
        IconMark::Edit => edit(size / 32.0, color),
        IconMark::BulletDisc => bullet_disc(color),
        IconMark::BulletCircle => bullet_circle(color),
        IconMark::BulletSquare => bullet_square(color),
        IconMark::BulletDash => bullet_dash(color),
        IconMark::Folder => folder(size / 32.0, color),
        IconMark::FolderOpen => folder_open(size / 32.0, color),
        IconMark::Document => document(size / 32.0, color),
        IconMark::Launch => files::launch(size / 32.0, color),
        IconMark::LaunchOutside => files::launch_outside(size / 32.0, color),
        IconMark::Unlink => files::unlink(size / 32.0, color),
        IconMark::Locked => files::locked(size / 32.0, color),
        IconMark::ViewOff => files::view_off(size / 32.0, color),
        IconMark::FolderDashed => files::folder_dashed(size / 32.0, color),
        IconMark::Branch => files::branch(size / 32.0, color),
        IconMark::BranchWorktree => files::branch_worktree(size / 32.0, color),
        IconMark::BranchBoxed => files::branch_boxed(size / 32.0, color),
        IconMark::Unknown => files::unknown(size / 32.0, color),
        IconMark::DocumentInvalid => files::document_invalid(size / 32.0, color),
        IconMark::Circle => fills::circle(Fill::Outline, size / 32.0, color),
        IconMark::CircleHalf => fills::circle(Fill::Half, size / 32.0, color),
        IconMark::CircleFilled => fills::circle(Fill::Full, size / 32.0, color),
        IconMark::SquareBar => fills::square_bar(Fill::Outline, size / 32.0, color),
        IconMark::SquareBarHalf => fills::square_bar(Fill::Half, size / 32.0, color),
        IconMark::SquareBarFilled => fills::square_bar(Fill::Full, size / 32.0, color),
        IconMark::TriangleAlert => fills::triangle_alert(Fill::Outline, size / 32.0, color),
        IconMark::TriangleAlertHalf => fills::triangle_alert(Fill::Half, size / 32.0, color),
        IconMark::TriangleAlertFilled => fills::triangle_alert(Fill::Full, size / 32.0, color),
        IconMark::SquaresArrow => fills::squares_arrow(Fill::Outline, size / 32.0, color),
        IconMark::SquaresArrowHalf => fills::squares_arrow(Fill::Half, size / 32.0, color),
        IconMark::SquaresArrowFilled => fills::squares_arrow(Fill::Full, size / 32.0, color),
        IconMark::SquarePlus => fills::square_plus(size / 32.0, color),
        IconMark::SquarePlusDashed => fills::square_plus_dashed(size / 32.0, color),
        IconMark::SquareInSquare => fills::square_in_square(size / 32.0, color),
        IconMark::ArrowUp => fills::arrow_up(size / 32.0, color),
        IconMark::ArrowDown => fills::arrow_down(size / 32.0, color),
        IconMark::ArrowQuestion => signs::arrow_question(size / 32.0, color),
        IconMark::ArrowCross => signs::arrow_cross(size / 32.0, color),
        IconMark::ArrowDashed => signs::arrow_dashed(size / 32.0, color),
        IconMark::ArrowsLoop => signs::arrows_loop(size / 32.0, color),
        IconMark::SquareEllipsis => signs::square_ellipsis(size / 32.0, color),
        IconMark::Sieve => signs::sieve(size / 32.0, color),
        IconMark::Hourglass => signs::hourglass(size / 32.0, color),
        IconMark::OctagonCross => signs::octagon_cross(size / 32.0, color),
        IconMark::OctagonBar => signs::octagon_bar(size / 32.0, color),
        IconMark::FolderCracked => signs::folder_cracked(size / 32.0, color),
        IconMark::FolderPerson => signs::folder_person(size / 32.0, color),
        IconMark::Cloud => signs::cloud(size / 32.0, color),
        IconMark::CircleExclamation => signs::circle_exclamation(size / 32.0, color),
        IconMark::DiamondFilled => signs::diamond_filled(size / 32.0, color),
        IconMark::DiscOnBar => signs::disc_on_bar(size / 32.0, color),
        IconMark::Lightbulb => signs::lightbulb(false, size / 32.0, color),
        IconMark::LightbulbSpark => signs::lightbulb(true, size / 32.0, color),
        IconMark::DocumentAdd => actions::document_add(size / 32.0, color),
        IconMark::FolderAdd => actions::folder_add(size / 32.0, color),
        IconMark::FolderMoveTo => actions::folder_move_to(size / 32.0, color),
        IconMark::TrashCan => actions::trash_can(size / 32.0, color),
        IconMark::Undo => actions::undo(size / 32.0, color),
        IconMark::CollapseAll => actions::collapse_all(size / 32.0, color),
        IconMark::Replace => actions::replace(size / 32.0, color),
        IconMark::ReplaceAll => actions::replace_all(size / 32.0, color),
        IconMark::Stop => actions::stop(size / 32.0, color),
        IconMark::View => files::view(size / 32.0, color),
        IconMark::Pin => files::pin(size / 32.0, color),
        IconMark::Selection => actions::selection(size / 32.0, color),
        IconMark::Terminal => actions::terminal(size / 32.0, color),
        IconMark::SplitScreen => actions::split_screen(size / 32.0, color),
    };
    DrawList::new(commands).unwrap_or_else(|err| panic!("{mark:?} draw list refused: {err}"))
}

/// Carbon `.cds--toggle__check` as two convex filled quads.
///
/// The six-vertex outline is a thick chevron, and [`DrawList::new`] refuses
/// a filled non-convex path (`contracts/draw-list.md` §5). Split on the
/// inner-V to bottom-tip diagonal, the same way the cat's ears are two
/// triangles rather than two notches in the head.
///
/// The 6×5 viewBox is centred in the 10×10 node: offset `(2.0, 2.5)`.
fn check_mark(color: ColorRef) -> Vec<Command> {
    let ox = 2.0;
    let oy = 2.5;
    let p = |x: f32, y: f32| Point::new(x + ox, y + oy);
    // Vertex letters follow the Carbon path order:
    // A inner V, B inner top of the long arm, C outer top, D bottom tip,
    // E outer left of the short arm, F inner left.
    let a = p(2.2, 2.7);
    let b = p(5.0, 0.0);
    let c = p(6.0, 1.0);
    let d = p(2.2, 5.0);
    let e = p(0.0, 2.7);
    let f = p(1.0, 1.5);
    let paint = Paint::filled(color);
    vec![
        filled_quad([a, b, c, d], 1.0, paint.clone()),
        filled_quad([a, d, e, f], 1.0, paint),
    ]
}

/// Carbon `Checkmark` as two convex filled quads, split on the inner V to
/// bottom-tip diagonal exactly as [`check_mark`] is. Vertex letters follow
/// the Carbon path order: A bottom tip, B outer left end, C inner left end,
/// D inner V, E inner right end, F outer right end.
fn checkmark(s: f32, color: ColorRef) -> Vec<Command> {
    let a = pt(13.0, 24.0);
    let b = pt(4.0, 15.0);
    let c = pt(5.414, 13.586);
    let d = pt(13.0, 21.171);
    let e = pt(26.586, 5.586);
    let f = pt(28.0, 7.0);
    let paint = Paint::filled(color);
    vec![
        filled_quad([a, b, c, d], s, paint.clone()),
        filled_quad([a, d, e, f], s, paint),
    ]
}

fn calendar(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    [
        // Frame: top, left, right, bottom bars.
        (4.0, 4.0, 28.0, 6.0),
        (4.0, 4.0, 6.0, 28.0),
        (26.0, 4.0, 28.0, 28.0),
        (4.0, 26.0, 28.0, 28.0),
        // The bar under the header band, between the two holes.
        (4.0, 10.0, 28.0, 12.0),
        // Ring stems: above the frame, through the top bar, into the band.
        (10.0, 2.0, 12.0, 8.0),
        (20.0, 2.0, 22.0, 8.0),
    ]
    .into_iter()
    .map(|(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, s, paint.clone()))
    .collect()
}

fn chevron_down(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    match boxed {
        IconBox::Glyph => vec![
            filled_quad(
                [pt(3.0, 6.0), pt(3.7, 5.3), pt(8.0, 9.6), pt(8.0, 11.0)],
                1.0,
                paint.clone(),
            ),
            filled_quad(
                [pt(8.0, 11.0), pt(8.0, 9.6), pt(12.3, 5.3), pt(13.0, 6.0)],
                1.0,
                paint,
            ),
        ],
        IconBox::Header => {
            let s = HEADER_BOX / 32.0;
            vec![
                filled_quad(
                    [pt(6.0, 12.0), pt(7.4, 10.6), pt(16.0, 19.2), pt(16.0, 22.0)],
                    s,
                    paint.clone(),
                ),
                filled_quad(
                    [
                        pt(16.0, 22.0),
                        pt(16.0, 19.2),
                        pt(24.6, 10.6),
                        pt(26.0, 12.0),
                    ],
                    s,
                    paint,
                ),
            ]
        }
    }
}

/// Carbon `ChevronLeft`, split at its vertex the way [`chevron_down`] is.
fn chevron_left(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    match boxed {
        IconBox::Glyph => vec![
            filled_quad(
                [pt(10.0, 3.0), pt(10.7, 3.7), pt(6.4, 8.0), pt(5.0, 8.0)],
                1.0,
                paint.clone(),
            ),
            filled_quad(
                [pt(5.0, 8.0), pt(6.4, 8.0), pt(10.7, 12.3), pt(10.0, 13.0)],
                1.0,
                paint,
            ),
        ],
        IconBox::Header => {
            let s = HEADER_BOX / 32.0;
            vec![
                filled_quad(
                    [pt(20.0, 6.0), pt(21.4, 7.4), pt(12.8, 16.0), pt(10.0, 16.0)],
                    s,
                    paint.clone(),
                ),
                filled_quad(
                    [
                        pt(10.0, 16.0),
                        pt(12.8, 16.0),
                        pt(21.4, 24.6),
                        pt(20.0, 26.0),
                    ],
                    s,
                    paint,
                ),
            ]
        }
    }
}

/// Carbon `ChevronRight`, split at its vertex the way [`chevron_down`] is.
fn chevron_right(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    match boxed {
        IconBox::Glyph => vec![
            filled_quad(
                [pt(6.0, 3.0), pt(11.0, 8.0), pt(9.6, 8.0), pt(5.3, 3.7)],
                1.0,
                paint.clone(),
            ),
            filled_quad(
                [pt(11.0, 8.0), pt(6.0, 13.0), pt(5.3, 12.3), pt(9.6, 8.0)],
                1.0,
                paint,
            ),
        ],
        IconBox::Header => {
            let s = HEADER_BOX / 32.0;
            vec![
                filled_quad(
                    [pt(12.0, 6.0), pt(22.0, 16.0), pt(19.2, 16.0), pt(10.6, 7.4)],
                    s,
                    paint.clone(),
                ),
                filled_quad(
                    [
                        pt(22.0, 16.0),
                        pt(12.0, 26.0),
                        pt(10.6, 24.6),
                        pt(19.2, 16.0),
                    ],
                    s,
                    paint,
                ),
            ]
        }
    }
}

fn chevron_up(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    match boxed {
        IconBox::Glyph => vec![
            filled_quad(
                [pt(8.0, 5.0), pt(13.0, 10.0), pt(12.3, 10.7), pt(8.0, 6.4)],
                1.0,
                paint.clone(),
            ),
            filled_quad(
                [pt(8.0, 6.4), pt(3.7, 10.7), pt(3.0, 10.0), pt(8.0, 5.0)],
                1.0,
                paint,
            ),
        ],
        IconBox::Header => {
            let s = HEADER_BOX / 32.0;
            vec![
                filled_quad(
                    [
                        pt(16.0, 10.0),
                        pt(26.0, 20.0),
                        pt(24.6, 21.4),
                        pt(16.0, 12.8),
                    ],
                    s,
                    paint.clone(),
                ),
                filled_quad(
                    [pt(16.0, 12.8), pt(7.4, 21.4), pt(6.0, 20.0), pt(16.0, 10.0)],
                    s,
                    paint,
                ),
            ]
        }
    }
}

fn close(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    vec![
        // The bar from top-left to bottom-right.
        filled_quad(
            [
                pt(9.4143, 8.0),
                pt(24.0, 22.5859),
                pt(22.5859, 24.0),
                pt(8.0, 9.4141),
            ],
            s,
            paint.clone(),
        ),
        // The bar from top-right to bottom-left.
        filled_quad(
            [
                pt(22.5859, 8.0),
                pt(24.0, 9.4141),
                pt(9.4143, 24.0),
                pt(8.0, 22.5859),
            ],
            s,
            paint,
        ),
    ]
}

fn copy(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    [
        // The front sheet's outline, 8..30 outside and 10..28 inside.
        (8.0, 8.0, 30.0, 10.0),
        (8.0, 28.0, 30.0, 30.0),
        (8.0, 10.0, 10.0, 28.0),
        (28.0, 10.0, 30.0, 28.0),
        // The back sheet's L.
        (2.0, 2.0, 18.0, 4.0),
        (2.0, 4.0, 4.0, 18.0),
    ]
    .into_iter()
    .map(|(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, s, paint.clone()))
    .collect()
}

fn add(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    vec![
        snapped_bar(15.0, 8.0, 17.0, 24.0, s, paint.clone()),
        snapped_bar(8.0, 15.0, 24.0, 17.0, s, paint),
    ]
}

fn subtract(s: f32, color: ColorRef) -> Vec<Command> {
    vec![snapped_bar(8.0, 15.0, 24.0, 17.0, s, Paint::filled(color))]
}

fn search(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    // The lens ring's centre, radius down the middle of Carbon's band, band
    // width, and the handle's four corners, in the source viewBox.
    let (s, center, radius, band, handle) = match boxed {
        IconBox::Glyph => (
            1.0,
            pt(6.5, 6.5),
            5.0,
            1.0,
            [
                pt(10.7, 10.0),
                pt(15.0, 14.3),
                pt(14.3, 15.0),
                pt(10.0, 10.7),
            ],
        ),
        IconBox::Header => (
            HEADER_BOX / 32.0,
            pt(13.0, 13.0),
            10.0,
            2.0,
            [
                pt(21.4479, 20.0338),
                pt(29.0, 27.5859),
                pt(27.5859, 29.0),
                pt(20.0338, 21.4479),
            ],
        ),
    };
    vec![
        Command::Ellipse {
            center: scaled(center, s),
            radii: Size::new(radius * s, radius * s),
            paint: Paint::stroked(Stroke {
                width: Width::Logical(band * s),
                color: color.clone(),
            }),
        },
        filled_quad(handle, s, Paint::filled(color)),
    ]
}

fn menu(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let bars: [(f32, f32, f32, f32); 4] = match boxed {
        IconBox::Glyph => [
            (2.0, 3.0, 14.0, 4.0),
            (2.0, 6.0, 14.0, 7.0),
            (2.0, 9.0, 14.0, 10.0),
            (2.0, 12.0, 14.0, 13.0),
        ],
        IconBox::Header => [
            (2.0, 4.0, 18.0, 5.2),
            (2.0, 7.6, 18.0, 8.8),
            (2.0, 11.2, 18.0, 12.4),
            (2.0, 14.8, 18.0, 16.0),
        ],
    };
    bars.into_iter()
        .map(|(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, 1.0, paint.clone()))
        .collect()
}

fn notification(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    // Everything in the source viewBox, on the centreline of Carbon's band:
    // the dome's centre and radius, the skirt's corners from the dome's
    // right shoulder round to its left, the clapper's centre and radius, the
    // knob's bar, and the band width.
    let (s, dome, dome_r, skirt, clapper, clapper_r, knob, band) = match boxed {
        IconBox::Glyph => (
            1.0,
            pt(8.0, 6.5),
            4.5,
            [
                pt(12.5, 8.9),
                pt(14.0, 10.4),
                pt(14.0, 12.0),
                pt(2.0, 12.0),
                pt(2.0, 10.4),
                pt(3.5, 8.9),
            ],
            pt(8.0, 12.5),
            2.0,
            (7.5, 0.5, 8.5, 2.0),
            1.0,
        ),
        IconBox::Header => (
            HEADER_BOX / 32.0,
            pt(16.0, 13.0),
            9.0,
            [
                pt(25.0, 16.8),
                pt(28.0, 19.8),
                pt(28.0, 23.0),
                pt(4.0, 23.0),
                pt(4.0, 19.8),
                pt(7.0, 16.8),
            ],
            pt(16.0, 24.0),
            4.0,
            (15.0, 1.0, 17.0, 4.0),
            2.0,
        ),
    };
    let stroke = |closed: bool, verbs: Vec<PathVerb>| Command::Path {
        verbs,
        closed,
        paint: Paint::stroked(Stroke {
            width: Width::Logical(band * s),
            color: color.clone(),
        }),
    };
    let k = KAPPA * dome_r;
    let mut body = vec![
        PathVerb::MoveTo(scaled(pt(dome.x - dome_r, dome.y), s)),
        // Up and over the dome: two quarter arcs, left shoulder to crown to
        // right shoulder.
        PathVerb::CubicTo {
            c1: scaled(pt(dome.x - dome_r, dome.y - k), s),
            c2: scaled(pt(dome.x - k, dome.y - dome_r), s),
            to: scaled(pt(dome.x, dome.y - dome_r), s),
        },
        PathVerb::CubicTo {
            c1: scaled(pt(dome.x + k, dome.y - dome_r), s),
            c2: scaled(pt(dome.x + dome_r, dome.y - k), s),
            to: scaled(pt(dome.x + dome_r, dome.y), s),
        },
    ];
    body.extend(skirt.into_iter().map(|p| PathVerb::LineTo(scaled(p, s))));
    let k = KAPPA * clapper_r;
    let tongue = vec![
        PathVerb::MoveTo(scaled(pt(clapper.x - clapper_r, clapper.y), s)),
        PathVerb::CubicTo {
            c1: scaled(pt(clapper.x - clapper_r, clapper.y + k), s),
            c2: scaled(pt(clapper.x - k, clapper.y + clapper_r), s),
            to: scaled(pt(clapper.x, clapper.y + clapper_r), s),
        },
        PathVerb::CubicTo {
            c1: scaled(pt(clapper.x + k, clapper.y + clapper_r), s),
            c2: scaled(pt(clapper.x + clapper_r, clapper.y + k), s),
            to: scaled(pt(clapper.x + clapper_r, clapper.y), s),
        },
    ];
    let (x0, y0, x1, y1) = knob;
    vec![
        stroke(true, body),
        stroke(false, tongue),
        snapped_bar(x0, y0, x1, y1, s, Paint::filled(color)),
    ]
}

/// Carbon's nine squares scale cleanly onto [`GLYPH_BOX`] (16/32 = 0.5:
/// every one of 4, 14, 24 lands on a whole device pixel) but not onto
/// [`HEADER_BOX`] (20/32 = 0.625: the middle column's start, `14 * 0.625 =
/// 8.75` logical units, is 17.5 device pixels at the snapshotter's 2x — a
/// value [`crate::frame::rounding::round_coord`] always rounds *up* under
/// its documented half-away-from-zero rule, landing the middle column one
/// whole device pixel closer to the right column than the left column sits
/// to it. Nine isolated squares make a one-pixel gap asymmetry obvious in a
/// way a single bar or stroke would not — this was the operator's "this 3x3
/// dot icon is rendering poorly, it is in a few places" (round 3, row 40,
/// `ui_shell_header`'s notifications/switcher pair).
///
/// `round_coord` is correct by its own contract (`frame/rounding.rs:44`)
/// and is not this file's to change, so the fix moves the numbers instead
/// of the caller's scale: [`IconBox::Header`] gets its own grid — start at
/// 3 rather than a scaled 4, pitch 6 rather than a scaled 6.25, the dot
/// held at 2 units rather than continuing to shrink from Carbon's 4 — whose
/// six column/row edges are all whole units at 2x. [`IconBox::Glyph`] keeps
/// exactly the numbers it always painted correctly.
fn switcher(boxed: IconBox, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let (starts, size): ([f32; 3], f32) = match boxed {
        IconBox::Glyph => ([2.0, 7.0, 12.0], 2.0),
        IconBox::Header => ([3.0, 9.0, 15.0], 2.0),
    };
    starts
        .into_iter()
        .flat_map(|y| starts.into_iter().map(move |x| (x, y)))
        .map(|(x, y)| snapped_bar(x, y, x + size, y + size, 1.0, paint.clone()))
        .collect()
}

fn caret_left(s: f32, color: ColorRef) -> Vec<Command> {
    vec![filled_tri(
        [pt(20.0, 24.0), pt(10.0, 16.0), pt(20.0, 8.0)],
        s,
        Paint::filled(color),
    )]
}

fn caret_right(s: f32, color: ColorRef) -> Vec<Command> {
    vec![filled_tri(
        [pt(12.0, 8.0), pt(22.0, 16.0), pt(12.0, 24.0)],
        s,
        Paint::filled(color),
    )]
}

/// Carbon `CaretDown`, [`IconMark::CaretLeft`]'s anatomy rotated 90°.
fn caret_down(s: f32, color: ColorRef) -> Vec<Command> {
    vec![filled_tri(
        [pt(24.0, 12.0), pt(16.0, 22.0), pt(8.0, 12.0)],
        s,
        Paint::filled(color),
    )]
}

/// The three step glyphs share one circle: Carbon's band runs from radius
/// 12 to 14 in the 32 viewBox, so its centreline is 13 and it is 2 wide.
const STEP_RING_RADIUS: f32 = 13.0;
const STEP_RING_BAND: f32 = 2.0;
/// Where the step glyphs' circle sits: the viewBox centre.
const STEP_CENTER: Point = Point { x: 16.0, y: 16.0 };

/// One dash of a step ring: the band's centreline from `from` degrees
/// through `sweep` degrees, clockwise on screen from three o'clock.
fn ring_dash(from: f32, sweep: f32, s: f32, color: ColorRef) -> Command {
    Command::Path {
        verbs: arc_verbs(
            scaled(STEP_CENTER, s),
            STEP_RING_RADIUS * s,
            from.to_radians(),
            sweep.to_radians(),
        ),
        closed: false,
        paint: Paint::stroked(Stroke {
            width: Width::Logical(STEP_RING_BAND * s),
            color,
        }),
    }
}

fn checkmark_outline(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color.clone());
    // Vertex letters as in `check_mark`: A inner V, B inner top of the
    // long arm, C outer top, D bottom tip, E outer left of the short arm,
    // F inner left.
    let a = pt(14.0, 18.586);
    let b = pt(21.585, 11.0);
    let c = pt(23.0, 12.415);
    let d = pt(14.0, 21.414);
    let e = pt(9.0, 16.413);
    let f = pt(10.413, 15.0);
    vec![
        Command::Ellipse {
            center: scaled(STEP_CENTER, s),
            radii: Size::new(STEP_RING_RADIUS * s, STEP_RING_RADIUS * s),
            paint: Paint::stroked(Stroke {
                width: Width::Logical(STEP_RING_BAND * s),
                color,
            }),
        },
        filled_quad([a, b, c, d], s, paint.clone()),
        filled_quad([a, d, e, f], s, paint),
    ]
}

/// The band [`IconMark::ErrorFilled`], [`IconMark::WarningFilled`],
/// [`IconMark::InformationFilled`] and [`IconMark::CheckmarkFilled`] stroke
/// their ring with: twice [`STEP_RING_BAND`], so a solid status glyph does
/// not read as the much thinner progress-step ring above.
const STATUS_RING_BAND: f32 = 4.0;

/// The ring every `*Filled` notification-status glyph shares, at its own
/// `radius` (Carbon's own circle differs by a few hundredths between
/// `ErrorFilled` and the other three — see each variant's doc).
fn status_ring(radius: f32, s: f32, color: ColorRef) -> Command {
    Command::Ellipse {
        center: scaled(STEP_CENTER, s),
        radii: Size::new(radius * s, radius * s),
        paint: Paint::stroked(Stroke {
            width: Width::Logical(STATUS_RING_BAND * s),
            color,
        }),
    }
}

fn error_filled(s: f32, color: ColorRef) -> Vec<Command> {
    let ring = status_ring(13.914, s, color.clone());
    let slash = filled_quad(
        [
            pt(21.4449, 23.0),
            pt(9.0, 10.5557),
            pt(10.5557, 9.0),
            pt(23.0, 21.4448),
        ],
        s,
        Paint::filled(color),
    );
    vec![ring, slash]
}

/// [`IconMark::WarningAltFilled`]'s triangle, drawn the way the `*Filled`
/// glyphs draw their outlines: a [`STATUS_RING_BAND`]-wide band down the
/// centreline of Carbon's shape — three filled quads, one per edge, each
/// extended past its two vertices so the corners are the overlap of two
/// bands (a mitre the source rounds, dropped here the way
/// [`IconMark::Calendar`]'s corner radii are) — with the `!` solid inside.
/// The centreline triangle is apex `(16, 3)` to `(3, 27)` and `(29, 27)`;
/// the `!` is [`warning_filled`]'s stem and dot, moved down and shortened
/// until both clear the band's inner edge on every side.
///
/// The band corners are computed, not rounded literals: the width is the
/// one thing about this shape that must be exact (the same
/// [`STATUS_RING_BAND`] the `*Filled` rings stroke with, and what
/// `warning_alt_filled_is_a_banded_triangle_with_a_solid_bang` measures),
/// and 3-decimal corner literals made it 4.0011 wide.
fn warning_alt_filled(s: f32, color: ColorRef) -> Vec<Command> {
    /// A `STATUS_RING_BAND`-wide band down the centreline segment `a`→`b`,
    /// extended `extend` past both ends, as four corners wound
    /// end-a-side → end-a-side → end-b-side → end-b-side (convex either
    /// winding; a bow-tie is what `filled_quad` rejects).
    fn edge_band(a: Point, b: Point, half: f32, extend: f32) -> [Point; 4] {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / len, dy / len);
        let (nx, ny) = (-uy * half, ux * half);
        let (a_x, a_y) = (a.x - extend * ux, a.y - extend * uy);
        let (b_x, b_y) = (b.x + extend * ux, b.y + extend * uy);
        [
            pt(a_x + nx, a_y + ny),
            pt(a_x - nx, a_y - ny),
            pt(b_x - nx, b_y - ny),
            pt(b_x + nx, b_y + ny),
        ]
    }

    let paint = Paint::filled(color.clone());
    let apex = pt(16.0, 3.0);
    let left_band = filled_quad(
        edge_band(pt(3.0, 27.0), apex, STATUS_RING_BAND / 2.0, 1.0),
        s,
        paint.clone(),
    );
    let right_band = filled_quad(
        edge_band(pt(29.0, 27.0), apex, STATUS_RING_BAND / 2.0, 1.0),
        s,
        paint.clone(),
    );
    let bottom_band = snapped_bar(1.0, 25.0, 31.0, 29.0, s, paint.clone());
    let stem = snapped_bar(14.9, 10.0, 17.1, 20.0, s, paint);
    let dot = Command::Ellipse {
        center: scaled(pt(16.0, 23.0), s),
        radii: Size::new(1.5 * s, 1.5 * s),
        paint: Paint::filled(color),
    };
    vec![left_band, right_band, bottom_band, stem, dot]
}

fn warning_filled(s: f32, color: ColorRef) -> Vec<Command> {
    let ring = status_ring(14.0, s, color.clone());
    let stem = snapped_bar(14.9, 8.0, 17.1, 19.0, s, Paint::filled(color.clone()));
    let dot = Command::Ellipse {
        center: scaled(pt(16.0, 23.5), s),
        radii: Size::new(1.5 * s, 1.5 * s),
        paint: Paint::filled(color),
    };
    vec![ring, stem, dot]
}

fn information_filled(s: f32, color: ColorRef) -> Vec<Command> {
    let ring = status_ring(14.0, s, color.clone());
    let dot = Command::Ellipse {
        center: scaled(pt(16.0, 9.5), s),
        radii: Size::new(1.5 * s, 1.5 * s),
        paint: Paint::filled(color.clone()),
    };
    let stem = snapped_bar(14.9, 13.0, 17.1, 24.0, s, Paint::filled(color));
    vec![ring, dot, stem]
}

/// Carbon `CheckmarkFilled`'s tick, [`IconMark::Checkmark`]'s anatomy sized
/// to sit inside [`status_ring`] rather than the whole 32-unit box. Vertex
/// letters as in `checkmark`: A bottom tip, B outer left end, C inner left
/// end, D inner V, E inner right end, F outer right end.
fn checkmark_filled(s: f32, color: ColorRef) -> Vec<Command> {
    let ring = status_ring(14.0, s, color.clone());
    let paint = Paint::filled(color);
    let a = pt(14.0, 21.591);
    let b = pt(9.0, 16.591);
    let c = pt(10.591, 15.0);
    let d = pt(14.0, 18.409);
    let e = pt(21.41, 11.0);
    let f = pt(23.005, 12.585);
    vec![
        ring,
        filled_quad([a, b, c, d], s, paint.clone()),
        filled_quad([a, d, e, f], s, paint),
    ]
}

fn circle_dash(s: f32, color: ColorRef) -> Vec<Command> {
    // Ten 18° dashes on a 36° pitch, the first starting at three o'clock.
    (0..10)
        .map(|k| ring_dash(36.0 * k as f32, 18.0, s, color.clone()))
        .collect()
}

fn incomplete(s: f32, color: ColorRef) -> Vec<Command> {
    // The solid left half: from twelve o'clock, anticlockwise on screen
    // through nine o'clock to six o'clock, closed on the vertical chord.
    // `arc_verbs`' control points sit 1.14 r out, so at r = 14 the box edge
    // at 16 is cleared by 0.02 of a viewBox unit.
    let half = Command::Path {
        verbs: arc_verbs(
            scaled(STEP_CENTER, s),
            14.0 * s,
            (-90.0_f32).to_radians(),
            (-180.0_f32).to_radians(),
        ),
        closed: true,
        paint: Paint::filled(color.clone()),
    };
    // Four 20° dashes on a 40° pitch, symmetric about three o'clock: the
    // gap straddles three o'clock, as Carbon's does.
    let mut commands = vec![half];
    commands.extend(
        [10.0, 50.0, -30.0, -70.0]
            .into_iter()
            .map(|from| ring_dash(from, 20.0, s, color.clone())),
    );
    commands
}

/// Carbon `Edit`'s underline, ferrule and shaft — the pencil's own two
/// convex sub-shapes plus the bar beneath it. See [`IconMark::Edit`] for
/// why the outline itself is not drawn, and for the seam this leaves.
fn edit(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    vec![
        snapped_bar(2.0, 26.0, 30.0, 28.0, s, paint.clone()),
        filled_quad(
            [pt(20.4, 4.0), pt(24.0, 7.6), pt(21.0, 10.6), pt(17.4, 7.0)],
            s,
            paint.clone(),
        ),
        filled_poly(
            &[
                pt(6.0, 22.0),
                pt(6.0, 18.4),
                pt(16.0, 8.4),
                pt(19.6, 12.0),
                pt(9.6, 22.0),
            ],
            s,
            paint,
        ),
    ]
}

/// [`IconMark::BulletDisc`]: one filled disc.
fn bullet_disc(color: ColorRef) -> Vec<Command> {
    vec![Command::Ellipse {
        center: BULLET_CENTER,
        radii: Size::new(BULLET_RADIUS, BULLET_RADIUS),
        paint: Paint::filled(color),
    }]
}

/// [`IconMark::BulletCircle`]: one stroked ring at the same outer extent as
/// [`bullet_disc`], so a level of nesting changes the mark's *shape* and not
/// its size.
fn bullet_circle(color: ColorRef) -> Vec<Command> {
    let radius = BULLET_RADIUS - BULLET_BAND / 2.0;
    vec![Command::Ellipse {
        center: BULLET_CENTER,
        radii: Size::new(radius, radius),
        paint: Paint::stroked(Stroke {
            width: Width::Logical(BULLET_BAND),
            color,
        }),
    }]
}

/// [`IconMark::BulletSquare`]: one snapped square, Carbon's `\0025AA` drawn.
fn bullet_square(color: ColorRef) -> Vec<Command> {
    let (lo, hi) = (
        BULLET_CENTER.x - BULLET_RADIUS,
        BULLET_CENTER.x + BULLET_RADIUS,
    );
    vec![snapped_bar(lo, lo, hi, hi, 1.0, Paint::filled(color))]
}

/// [`IconMark::BulletDash`]: one snapped bar, Carbon's `\002013` drawn.
fn bullet_dash(color: ColorRef) -> Vec<Command> {
    vec![snapped_bar(
        BULLET_CENTER.x - 4.0,
        BULLET_CENTER.y - BULLET_BAND,
        BULLET_CENTER.x + 4.0,
        BULLET_CENTER.y + BULLET_BAND,
        1.0,
        Paint::filled(color),
    )]
}

fn pt(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

fn scaled(p: Point, s: f32) -> Point {
    Point::new(p.x * s, p.y * s)
}

/// A closed, filled, convex four-vertex path, its corners scaled by `s`.
fn filled_quad(corners: [Point; 4], s: f32, paint: Paint) -> Command {
    let [p0, p1, p2, p3] = corners.map(|p| scaled(p, s));
    Command::Path {
        verbs: vec![
            PathVerb::MoveTo(p0),
            PathVerb::LineTo(p1),
            PathVerb::LineTo(p2),
            PathVerb::LineTo(p3),
        ],
        closed: true,
        paint,
    }
}

/// One filled triangle, the convex figure every Carbon caret is.
fn filled_tri(corners: [Point; 3], s: f32, paint: Paint) -> Command {
    let [p0, p1, p2] = corners.map(|p| scaled(p, s));
    Command::Path {
        verbs: vec![
            PathVerb::MoveTo(p0),
            PathVerb::LineTo(p1),
            PathVerb::LineTo(p2),
        ],
        closed: true,
        paint,
    }
}

/// A closed, filled, convex path of any vertex count, corners scaled by `s`.
/// Generalises [`filled_quad`]/[`filled_tri`], which keep fixed arity
/// because every other mark in this file is a triangle or a quad and the
/// compiler-checked array length is worth it where it costs nothing; `edit`'s
/// pencil shaft is a pentagon and is the one shape here that needs it.
fn filled_poly(corners: &[Point], s: f32, paint: Paint) -> Command {
    let mut verbs = Vec::with_capacity(corners.len());
    for (index, corner) in corners.iter().enumerate() {
        let scaled_point = scaled(*corner, s);
        verbs.push(if index == 0 {
            PathVerb::MoveTo(scaled_point)
        } else {
            PathVerb::LineTo(scaled_point)
        });
    }
    Command::Path {
        verbs,
        closed: true,
        paint,
    }
}

/// An axis-aligned bar from `(x0, y0)` to `(x1, y1)` in the source viewBox,
/// scaled by `s`, snapped to the device grid at paint time.
fn snapped_bar(x0: f32, y0: f32, x1: f32, y1: f32, s: f32, paint: Paint) -> Command {
    Command::Rect {
        rect: Rect::new(x0 * s, y0 * s, (x1 - x0) * s, (y1 - y0) * s),
        radius: Corners::default(),
        snap: true,
        paint,
    }
}

/// [`IconMark::Folder`]'s pieces, in the 32 box.
fn folder(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out: Vec<Command> = [
        // Left, top-left, top-right, right and bottom of the outline.
        (2.0, 4.0, 4.0, 28.0),
        (4.0, 4.0, 11.17, 6.0),
        (15.17, 8.0, 30.0, 10.0),
        (28.0, 10.0, 30.0, 28.0),
        (4.0, 26.0, 28.0, 28.0),
    ]
    .into_iter()
    .map(|(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, s, paint.clone()))
    .collect();
    // The tab's slope.
    out.push(filled_quad(
        [
            pt(11.17, 4.0),
            pt(16.0, 8.0),
            pt(15.17, 10.0),
            pt(11.17, 6.0),
        ],
        s,
        paint,
    ));
    out
}

/// [`IconMark::FolderOpen`]'s pieces, in the 32 box.
fn folder_open(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out: Vec<Command> = [
        // The folder: left, top-left, top-right, right, bottom.
        (2.0, 4.0, 4.0, 28.0),
        (4.0, 4.0, 16.0, 6.0),
        (20.0, 8.0, 30.0, 10.0),
        (28.0, 10.0, 30.0, 28.0),
        (4.0, 26.0, 28.0, 28.0),
        // The short bar on the right at y 12..14.
        (22.0, 12.0, 28.0, 14.0),
        // The inner frame: left, top and the arrow's stem.
        (6.0, 12.0, 8.0, 26.0),
        (6.0, 12.0, 18.0, 14.0),
        (16.0, 14.0, 18.0, 20.17),
    ]
    .into_iter()
    .map(|(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, s, paint.clone()))
    .collect();
    // The tab's slope.
    out.push(filled_quad(
        [pt(16.0, 4.0), pt(20.83, 8.0), pt(20.0, 10.0), pt(16.0, 6.0)],
        s,
        paint.clone(),
    ));
    // The arrow head: two wings, and the notch where they meet the stem.
    out.push(filled_quad(
        [
            pt(13.41, 17.59),
            pt(12.0, 19.0),
            pt(17.0, 24.0),
            pt(17.0, 21.17),
        ],
        s,
        paint.clone(),
    ));
    out.push(filled_quad(
        [
            pt(20.59, 17.59),
            pt(17.0, 21.17),
            pt(17.0, 24.0),
            pt(22.0, 19.0),
        ],
        s,
        paint.clone(),
    ));
    out.push(Command::Path {
        verbs: vec![
            PathVerb::MoveTo(scaled(pt(16.0, 20.17), s)),
            PathVerb::LineTo(scaled(pt(18.0, 20.17), s)),
            PathVerb::LineTo(scaled(pt(17.0, 21.17), s)),
        ],
        closed: true,
        paint,
    });
    out
}

/// [`IconMark::Document`]'s pieces, in the 32 box.
fn document(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out: Vec<Command> = [
        // Left, top, right and bottom of the sheet.
        (6.0, 2.0, 8.0, 30.0),
        (8.0, 2.0, 18.0, 4.0),
        (24.0, 10.0, 26.0, 30.0),
        (8.0, 28.0, 24.0, 30.0),
        // The fold: its left side and its lower edge.
        (16.0, 4.0, 18.0, 12.0),
        (18.0, 10.0, 24.0, 12.0),
        // The two text lines.
        (10.0, 22.0, 22.0, 24.0),
        (10.0, 16.0, 22.0, 18.0),
    ]
    .into_iter()
    .map(|(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, s, paint.clone()))
    .collect();
    // The folded corner's diagonal.
    out.push(filled_quad(
        [pt(18.0, 2.0), pt(26.0, 10.0), pt(23.6, 10.0), pt(18.0, 4.4)],
        s,
        paint,
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::{
        BULLET_BOX, CHECK_BOX, GLYPH_BOX, HEADER_BOX, IconBox, IconMark, IconTone,
        STATUS_RING_BAND, icon, icon_in,
    };
    use crate::component::tokens::{
        ACCENT_PRIMARY, ICON_DISABLED, ICON_PRIMARY, ICON_SECONDARY, TEXT_ON_ACCENT,
    };
    use crate::draw::{ColorRef, Command, DrawList};
    use crate::tree::NodeKind;

    const EVERY_MARK: [IconMark; 93] = [
        IconMark::CaretLeft,
        IconMark::CaretRight,
        IconMark::CaretDown,
        IconMark::CheckmarkOutline,
        IconMark::CircleDash,
        IconMark::Incomplete,
        IconMark::Check,
        IconMark::Checkmark,
        IconMark::Calendar,
        IconMark::ChevronDown,
        IconMark::ChevronUp,
        IconMark::ChevronLeft,
        IconMark::ChevronRight,
        IconMark::Close,
        IconMark::Copy,
        IconMark::Add,
        IconMark::Subtract,
        IconMark::Search,
        IconMark::Menu,
        IconMark::Notification,
        IconMark::Switcher,
        IconMark::ErrorFilled,
        IconMark::WarningAltFilled,
        IconMark::WarningFilled,
        IconMark::InformationFilled,
        IconMark::CheckmarkFilled,
        IconMark::Edit,
        IconMark::BulletDisc,
        IconMark::BulletCircle,
        IconMark::BulletSquare,
        IconMark::BulletDash,
        IconMark::Folder,
        IconMark::FolderOpen,
        IconMark::Document,
        IconMark::Launch,
        IconMark::LaunchOutside,
        IconMark::Unlink,
        IconMark::Locked,
        IconMark::ViewOff,
        IconMark::FolderDashed,
        IconMark::Branch,
        IconMark::BranchWorktree,
        IconMark::BranchBoxed,
        IconMark::Unknown,
        IconMark::DocumentInvalid,
        IconMark::Circle,
        IconMark::CircleHalf,
        IconMark::CircleFilled,
        IconMark::SquareBar,
        IconMark::SquareBarHalf,
        IconMark::SquareBarFilled,
        IconMark::TriangleAlert,
        IconMark::TriangleAlertHalf,
        IconMark::TriangleAlertFilled,
        IconMark::SquaresArrow,
        IconMark::SquaresArrowHalf,
        IconMark::SquaresArrowFilled,
        IconMark::SquarePlus,
        IconMark::SquarePlusDashed,
        IconMark::SquareInSquare,
        IconMark::ArrowUp,
        IconMark::ArrowDown,
        IconMark::ArrowQuestion,
        IconMark::ArrowCross,
        IconMark::ArrowDashed,
        IconMark::ArrowsLoop,
        IconMark::SquareEllipsis,
        IconMark::Sieve,
        IconMark::Hourglass,
        IconMark::OctagonCross,
        IconMark::OctagonBar,
        IconMark::FolderCracked,
        IconMark::FolderPerson,
        IconMark::Cloud,
        IconMark::CircleExclamation,
        IconMark::DiamondFilled,
        IconMark::DiscOnBar,
        IconMark::Lightbulb,
        IconMark::LightbulbSpark,
        IconMark::DocumentAdd,
        IconMark::FolderAdd,
        IconMark::FolderMoveTo,
        IconMark::TrashCan,
        IconMark::Undo,
        IconMark::CollapseAll,
        IconMark::Replace,
        IconMark::ReplaceAll,
        IconMark::Stop,
        IconMark::View,
        IconMark::Pin,
        IconMark::Selection,
        IconMark::Terminal,
        IconMark::SplitScreen,
    ];

    fn list(node: &crate::tree::ViewNode) -> &DrawList {
        node.props
            .canvas
            .as_ref()
            .expect("an icon is a canvas with a draw list")
    }

    /// Every colour a list paints with, fills and strokes alike.
    fn colours(list: &DrawList) -> Vec<String> {
        let mut out = Vec::new();
        for command in list.commands() {
            let paint = match command {
                Command::Rect { paint, .. }
                | Command::Ellipse { paint, .. }
                | Command::Path { paint, .. } => paint,
                _ => continue,
            };
            for reference in paint
                .fill
                .iter()
                .chain(paint.stroke.as_ref().map(|s| &s.color))
            {
                match reference {
                    ColorRef::Token(name) => out.push(name.clone()),
                    ColorRef::Rgba(_) => panic!("an icon binds a token, never a literal"),
                }
            }
        }
        out
    }

    #[test]
    fn icon_produces_a_node_with_the_given_key() {
        let node = icon("tick", IconMark::Check);
        assert_eq!(node.key.as_str(), "tick");
    }

    #[test]
    fn icon_is_not_interactive() {
        let node = icon("tick", IconMark::Check);
        assert!(
            !node.is_interactive(),
            "an icon is a visual part, not a control"
        );
        assert!(node.interactions.is_empty());
        assert!(
            node.semantics.role.is_none(),
            "FR-026: the labeled control owns the role; icon() does not take a label"
        );
        assert!(node.semantics.label.is_none());
    }

    #[test]
    fn check_mark_has_a_non_empty_canvas_draw_list() {
        let node = icon("tick", IconMark::Check);
        assert_eq!(node.kind, NodeKind::Canvas);
        assert_eq!(node.constraints.horizontal.min, Some(CHECK_BOX));
        assert_eq!(node.constraints.horizontal.max, Some(CHECK_BOX));
        assert_eq!(node.constraints.vertical.min, Some(CHECK_BOX));
        assert_eq!(node.constraints.vertical.max, Some(CHECK_BOX));
        let list = list(&node);
        assert!(
            !list.is_empty(),
            "a swatch pretending to be a tick is empty of paths"
        );
        assert!(
            list.path_verbs() > 0,
            "Check is a path, not a filled rectangle"
        );
        let mut saw_fill = false;
        for command in list.commands() {
            let Command::Path { paint, verbs, .. } = command else {
                continue;
            };
            assert!(!verbs.is_empty());
            match paint.fill.as_ref() {
                Some(ColorRef::Token(name)) => {
                    assert_eq!(name, TEXT_ON_ACCENT);
                    saw_fill = true;
                }
                other => panic!("Check fill must be token {TEXT_ON_ACCENT}, got {other:?}"),
            }
        }
        assert!(saw_fill, "Check paints with TEXT_ON_ACCENT");
    }

    /// Every mark constructs at both boxes — which is the convexity proof,
    /// since [`DrawList::new`] refuses a non-convex fill at construction —
    /// paints something, and sits in the box Carbon gives it.
    #[test]
    fn every_mark_constructs_at_both_boxes_and_paints_something() {
        for mark in EVERY_MARK {
            for boxed in [IconBox::Glyph, IconBox::Header] {
                let node = icon_in("m", mark, boxed, IconTone::Primary);
                assert_eq!(node.kind, NodeKind::Canvas, "{mark:?}");
                let expected = match (mark, boxed) {
                    (IconMark::Check, _) => CHECK_BOX,
                    // A bullet ignores the box a caller names, so its mark
                    // and `list.rs`'s marker column stay one number.
                    (
                        IconMark::BulletDisc
                        | IconMark::BulletCircle
                        | IconMark::BulletSquare
                        | IconMark::BulletDash,
                        _,
                    ) => BULLET_BOX,
                    (_, IconBox::Glyph) => GLYPH_BOX,
                    (_, IconBox::Header) => HEADER_BOX,
                };
                assert_eq!(node.constraints.horizontal.min, Some(expected), "{mark:?}");
                assert_eq!(node.constraints.horizontal.max, Some(expected), "{mark:?}");
                assert_eq!(node.constraints.vertical.min, Some(expected), "{mark:?}");
                assert_eq!(node.constraints.vertical.max, Some(expected), "{mark:?}");
                let list = list(&node);
                assert!(!list.is_empty(), "{mark:?} at {boxed:?} draws nothing");
                assert!(
                    !colours(list).is_empty(),
                    "{mark:?} at {boxed:?} has no paint"
                );
            }
        }
    }

    /// Every shape of every mark stays inside its box: a glyph that leaks
    /// past its own node is clipped by the parent or overdraws a neighbour.
    #[test]
    fn every_mark_stays_inside_its_box() {
        for mark in EVERY_MARK {
            for boxed in [IconBox::Glyph, IconBox::Header] {
                let node = icon_in("m", mark, boxed, IconTone::Primary);
                let size = mark.extent(boxed);
                let inside = |x: f32, y: f32| {
                    assert!(
                        (-0.001..=size + 0.001).contains(&x)
                            && (-0.001..=size + 0.001).contains(&y),
                        "{mark:?} at {boxed:?}: ({x}, {y}) is outside a {size} box"
                    );
                };
                for command in list(&node).commands() {
                    match command {
                        Command::Rect { rect, .. } => {
                            inside(rect.x, rect.y);
                            inside(rect.right(), rect.bottom());
                        }
                        Command::Ellipse { center, radii, .. } => {
                            inside(center.x - radii.w, center.y - radii.h);
                            inside(center.x + radii.w, center.y + radii.h);
                        }
                        Command::Path { verbs, .. } => {
                            for verb in verbs {
                                for p in verb.points() {
                                    inside(p.x, p.y);
                                }
                            }
                        }
                        other => panic!("{mark:?} uses an unexpected command {other:?}"),
                    }
                }
            }
        }
    }

    /// The tone slot: the default is the accent ink, and each named tone
    /// binds exactly its Carbon token on every shape of every mark.
    #[test]
    fn the_tone_binds_one_token_on_every_shape() {
        for mark in EVERY_MARK {
            let default = icon("m", mark);
            for name in colours(list(&default)) {
                assert_eq!(name, TEXT_ON_ACCENT, "{mark:?} default tone");
            }
            for (tone, token) in [
                (IconTone::OnAccent, TEXT_ON_ACCENT),
                (IconTone::Primary, ICON_PRIMARY),
                (IconTone::Secondary, ICON_SECONDARY),
                (IconTone::Disabled, ICON_DISABLED),
                (IconTone::Accent, ACCENT_PRIMARY),
            ] {
                let node = icon_in("m", mark, IconBox::Glyph, tone);
                let seen = colours(list(&node));
                assert!(!seen.is_empty(), "{mark:?} in {tone:?} paints nothing");
                for name in seen {
                    assert_eq!(name, token, "{mark:?} in {tone:?}");
                }
            }
        }
    }

    /// The marks that are built from bars snap, so a one-unit bar never
    /// straddles a half-pixel at 1x; the marks that are paths do not, since
    /// only `Rect` may (`contracts/draw-list.md` §3).
    #[test]
    fn bar_built_marks_snap_and_nothing_else_does() {
        for mark in EVERY_MARK {
            let node = icon("m", mark);
            for command in list(&node).commands() {
                if let Command::Rect { snap, .. } = command {
                    assert!(*snap, "{mark:?} draws an unsnapped bar");
                }
            }
        }
    }

    /// A glyph centred by its parent lands on a whole pixel: every box is an
    /// even number, so `(row - box) / 2` is whole for every even row height
    /// in the library (24, 32, 40, 48).
    #[test]
    fn every_box_is_even() {
        for size in [CHECK_BOX, GLYPH_BOX, HEADER_BOX] {
            assert_eq!(
                size % 2.0,
                0.0,
                "{size} would put a centred mark on a half-pixel"
            );
        }
    }

    /// Round 3, row 40, `ui_shell_header`: "this 3x3 dot icon is rendering
    /// poorly". Confirmed by cropping the snapshotter's own PNG — the
    /// middle column sat one device pixel closer to the right column than
    /// the left column sat to it (an 8px/7px gap where Carbon's even pitch
    /// asks for two equal gaps) — and traced to
    /// `IconBox::Header`'s `14 * (20.0 / 32.0) = 8.75` logical units, `17.5`
    /// device pixels at the snapshotter's 2x, a value
    /// `crate::frame::rounding::round_coord` always rounds up under its
    /// documented half-away-from-zero rule. This is the algebraic form of
    /// that same fact: it fails on the pre-fix numbers exactly where the
    /// pixels did (`8.75 * 2 = 17.5`, not a whole device pixel) and passes
    /// on `switcher`'s current, hand-picked grid.
    #[test]
    fn switcher_grid_lands_every_edge_on_a_device_pixel() {
        for boxed in [IconBox::Glyph, IconBox::Header] {
            let node = icon_in("m", IconMark::Switcher, boxed, IconTone::Primary);
            for command in list(&node).commands() {
                let Command::Rect { rect, .. } = command else {
                    panic!("{boxed:?}: switcher draws only rects");
                };
                for (label, edge) in [
                    ("left", rect.x),
                    ("top", rect.y),
                    ("right", rect.right()),
                    ("bottom", rect.bottom()),
                ] {
                    let device = edge * 2.0;
                    assert!(
                        (device - device.round()).abs() < 0.001,
                        "{boxed:?}: {label} edge {edge} is {device} device pixels at 2x, \
                         not a whole one"
                    );
                }
            }
        }
    }

    /// FR-026 / the operator's own colourblindness: the four notification
    /// status glyphs exist so a reader who cannot use hue still has a shape
    /// to tell `error` from `success` by. That claim is false the moment
    /// two of them draw the same inner mark — a copy-paste that left, say,
    /// `WarningFilled` painting `ErrorFilled`'s slash would still pass
    /// `every_mark_constructs_at_both_boxes_and_paints_something`, since
    /// that test never compares one mark against another.
    ///
    /// Falsify by making any one of the four call another's helper in
    /// `draw_list`; the ring the four share is filtered out first so this
    /// compares only the part that has to differ.
    #[test]
    fn the_four_filled_status_glyphs_draw_four_different_inner_shapes() {
        fn inner_shape_signature(mark: IconMark) -> Vec<String> {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            list(&node)
                .commands()
                .iter()
                .filter(|command| !matches!(command, Command::Ellipse { .. }))
                .map(|command| format!("{command:?}"))
                .collect()
        }
        let marks = [
            IconMark::ErrorFilled,
            IconMark::WarningFilled,
            IconMark::InformationFilled,
            IconMark::CheckmarkFilled,
        ];
        let signatures: Vec<Vec<String>> =
            marks.iter().copied().map(inner_shape_signature).collect();
        for (i, sig_a) in signatures.iter().enumerate() {
            assert!(!sig_a.is_empty(), "{:?} draws no inner mark", marks[i]);
            for (j, sig_b) in signatures.iter().enumerate().skip(i + 1) {
                assert_ne!(
                    sig_a, sig_b,
                    "{:?} and {:?} draw the same inner shape -- a colourblind reader has no \
                     channel left to tell them apart",
                    marks[i], marks[j]
                );
            }
        }
    }

    /// `WarningFilled`'s `!` and `InformationFilled`'s `i` are both a ring
    /// plus a dot plus a stem; the dot is the easiest of the three pieces to
    /// drop by accident (it is the one `Command::Ellipse` besides the
    /// shared ring), so it gets its own count rather than relying only on
    /// the shape-signature test above.
    #[test]
    fn warning_and_information_filled_each_draw_a_ring_and_a_dot() {
        for mark in [IconMark::WarningFilled, IconMark::InformationFilled] {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            let ellipses = list(&node)
                .commands()
                .iter()
                .filter(|command| matches!(command, Command::Ellipse { .. }))
                .count();
            assert_eq!(
                ellipses, 2,
                "{mark:?}: expected the ring and the `!`/`i` dot"
            );
        }
    }

    /// `CaretDown` is `CaretLeft` rotated 90°, not `CaretLeft` or
    /// `CaretRight` redrawn under a new name — falsify by pointing
    /// `caret_down` at either of their vertex lists.
    #[test]
    fn caret_down_points_a_different_way_than_caret_left_and_caret_right() {
        fn first_triangle_vertices(mark: IconMark) -> Vec<(i32, i32)> {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            let commands = list(&node).commands();
            assert_eq!(commands.len(), 1, "{mark:?} draws one triangle");
            let Command::Path { verbs, .. } = &commands[0] else {
                panic!("{mark:?} is a filled path");
            };
            verbs
                .iter()
                .flat_map(|verb| verb.points())
                .map(|p| ((p.x * 1000.0).round() as i32, (p.y * 1000.0).round() as i32))
                .collect()
        }
        let down = first_triangle_vertices(IconMark::CaretDown);
        assert_ne!(down, first_triangle_vertices(IconMark::CaretLeft));
        assert_ne!(down, first_triangle_vertices(IconMark::CaretRight));
    }

    /// A mark that is in the enum but rasterises to nothing is exactly the
    /// failure `every_mark_constructs_at_both_boxes_and_paints_something`
    /// exists to catch at the generic level; this pins down `Edit`'s actual
    /// structure (one rect, two closed non-empty paths) so a future edit
    /// that quietly drops the shaft or the ferrule — leaving the underline
    /// bar as the only visible stroke — fails here by shape, not just by
    /// "paints something".
    #[test]
    fn edit_draws_an_underline_and_two_convex_polygons() {
        let node = icon_in("m", IconMark::Edit, IconBox::Glyph, IconTone::Primary);
        let mut rects = 0;
        let mut paths = 0;
        for command in list(&node).commands() {
            match command {
                Command::Rect { .. } => rects += 1,
                Command::Path { verbs, closed, .. } => {
                    assert!(*closed, "edit's polygons must be closed to fill");
                    assert!(!verbs.is_empty(), "edit draws an empty path");
                    paths += 1;
                }
                other => panic!("edit draws an unexpected command {other:?}"),
            }
        }
        assert_eq!(rects, 1, "edit's underline bar");
        assert_eq!(paths, 2, "edit's ferrule and shaft");
    }

    /// T036: `WarningAltFilled`'s silhouette, pinned by shape rather than
    /// by "paints something": a triangle banded at `STATUS_RING_BAND` like
    /// `ErrorFilled`'s ring — two closed filled side-band quads plus the
    /// snapped bottom band — with a solid `!` inside (snapped stem rect +
    /// dot ellipse). Falsify by pointing `warning_alt_filled` at
    /// `warning_filled`'s helper (ring returns) or by dropping the dot.
    #[test]
    fn warning_alt_filled_is_a_banded_triangle_with_a_solid_bang() {
        let node = icon_in(
            "m",
            IconMark::WarningAltFilled,
            IconBox::Glyph,
            IconTone::Primary,
        );
        let mut bands = Vec::new();
        let mut rects = 0;
        let mut ellipses = 0;
        for command in list(&node).commands() {
            match command {
                Command::Path {
                    verbs,
                    closed,
                    paint,
                } => {
                    assert!(*closed, "a band is a closed shape to fill");
                    assert!(paint.fill.is_some(), "a band is filled, not stroked");
                    let points: Vec<(f32, f32)> = verbs
                        .iter()
                        .flat_map(|verb| verb.points())
                        .map(|p| (p.x, p.y))
                        .collect();
                    bands.push(points);
                }
                Command::Rect { snap, .. } => {
                    assert!(*snap, "the `!`'s bars snap to the device grid");
                    rects += 1;
                }
                Command::Ellipse { .. } => ellipses += 1,
                other => panic!("a warning triangle draws no {other:?}"),
            }
        }
        assert_eq!(bands.len(), 2, "the two sloped edges' bands");
        assert_eq!(rects, 2, "the bottom band and the `!` stem");
        assert_eq!(
            ellipses, 1,
            "the `!` dot (no ring: a triangle is not a ring)"
        );
        // Band width = the cross-band edge, the first two vertices, in the
        // same units `status_ring` draws `STATUS_RING_BAND` at.
        let s = GLYPH_BOX / 32.0;
        for (index, points) in bands.iter().enumerate() {
            assert_eq!(points.len(), 4, "band {index} is a quad");
            let (ax, ay) = points[0];
            let (bx, by) = points[1];
            let width = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
            assert!(
                (width - STATUS_RING_BAND * s).abs() < 1e-4,
                "band {index} is {width} wide, the ring band at this size is {}",
                STATUS_RING_BAND * s
            );
        }
    }

    /// T039 at the glyph layer: warning and error must differ WITHOUT
    /// colour, and the channel that carries that is shape. Carbon's own
    /// pair differs by glyph alone in greyscale (its warning text stays
    /// `$text-primary` while error text gets `$text-error`); this pins the
    /// glyph part of that. Falsify by drawing `WarningAltFilled` with
    /// `error_filled`'s helper.
    #[test]
    fn warning_alt_and_error_draw_different_shapes_for_the_colourblind_reader() {
        fn silhouette(mark: IconMark) -> Vec<String> {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            list(&node)
                .commands()
                .iter()
                .map(|command| format!("{command:?}"))
                .collect()
        }
        let warning = silhouette(IconMark::WarningAltFilled);
        let error = silhouette(IconMark::ErrorFilled);
        assert_ne!(
            warning, error,
            "warning and error draw the same shapes -- hue is not a channel a \
             colourblind reader has, so the glyph is the whole difference"
        );
        // The error glyph is a ring plus one slash quad: two draws. The
        // warning triangle is five (two bands, the bottom band, stem, dot).
        assert_eq!(error.len(), 2, "error: ring and slash");
        assert_eq!(
            warning.len(),
            5,
            "warning: two side bands, bottom band, stem, dot"
        );
    }

    /// The file marks a tree hangs on a row: a reader without hue tells
    /// them apart by shape alone, so no two may draw the same picture.
    const FILE_MARKS: [IconMark; 12] = [
        IconMark::Incomplete,
        IconMark::Launch,
        IconMark::LaunchOutside,
        IconMark::Unlink,
        IconMark::Locked,
        IconMark::ViewOff,
        IconMark::FolderDashed,
        IconMark::Branch,
        IconMark::BranchWorktree,
        IconMark::BranchBoxed,
        IconMark::Unknown,
        IconMark::DocumentInvalid,
    ];

    #[test]
    fn every_file_mark_draws_a_different_picture() {
        let picture = |mark: IconMark| {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            format!("{:?}", list(&node).commands())
        };
        for (i, a) in FILE_MARKS.iter().enumerate() {
            for b in &FILE_MARKS[i + 1..] {
                assert_ne!(picture(*a), picture(*b), "{a:?} and {b:?} draw the same");
            }
        }
    }

    #[test]
    fn a_derived_file_mark_is_its_base_plus_its_own_parts() {
        let commands = |mark: IconMark| {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            list(&node).commands().to_vec()
        };
        for (base, derived, extra) in [
            (IconMark::Launch, IconMark::LaunchOutside, 1),
            (IconMark::Branch, IconMark::BranchWorktree, 1),
        ] {
            let (base, derived) = (commands(base), commands(derived));
            assert_eq!(derived.len(), base.len() + extra);
            assert_eq!(
                derived[..base.len()],
                base[..],
                "the base is drawn unchanged"
            );
        }
    }

    #[test]
    fn a_dashed_folder_has_more_pieces_than_a_folder_and_the_same_tab() {
        let commands = |mark: IconMark| {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            list(&node).commands().to_vec()
        };
        let (solid, dashed) = (commands(IconMark::Folder), commands(IconMark::FolderDashed));
        assert!(
            dashed.len() > solid.len() + 5,
            "each side is several dashes"
        );
        assert_eq!(
            solid.last(),
            dashed.last(),
            "the tab's slope is the folder's"
        );
    }

    /// The three-fill shapes, outline, half and filled in that order.
    const FILL_SETS: [[IconMark; 3]; 4] = [
        [
            IconMark::Circle,
            IconMark::CircleHalf,
            IconMark::CircleFilled,
        ],
        [
            IconMark::SquareBar,
            IconMark::SquareBarHalf,
            IconMark::SquareBarFilled,
        ],
        [
            IconMark::TriangleAlert,
            IconMark::TriangleAlertHalf,
            IconMark::TriangleAlertFilled,
        ],
        [
            IconMark::SquaresArrow,
            IconMark::SquaresArrowHalf,
            IconMark::SquaresArrowFilled,
        ],
    ];

    /// Every shape mark a row may hang beside the file marks: no two may
    /// draw the same picture, and none may draw a file mark's picture.
    #[test]
    fn every_fill_and_arrow_mark_draws_a_different_picture() {
        let picture = |mark: IconMark| {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            format!("{:?}", list(&node).commands())
        };
        let mut marks: Vec<IconMark> = FILL_SETS.iter().flatten().copied().collect();
        marks.extend([
            IconMark::SquarePlus,
            IconMark::SquarePlusDashed,
            IconMark::SquareInSquare,
            IconMark::ArrowUp,
            IconMark::ArrowDown,
            IconMark::BulletDisc,
            IconMark::ArrowQuestion,
            IconMark::ArrowCross,
            IconMark::ArrowDashed,
            IconMark::ArrowsLoop,
            IconMark::SquareEllipsis,
            IconMark::Sieve,
            IconMark::Hourglass,
            IconMark::OctagonCross,
            IconMark::OctagonBar,
            IconMark::FolderCracked,
            IconMark::FolderPerson,
            IconMark::Cloud,
            IconMark::CircleExclamation,
            IconMark::DiamondFilled,
            IconMark::DiscOnBar,
            IconMark::Lightbulb,
            IconMark::LightbulbSpark,
            IconMark::ErrorFilled,
            IconMark::Folder,
            IconMark::Terminal,
            IconMark::SplitScreen,
        ]);
        marks.extend(FILE_MARKS);
        // `PETRA_MARK_DUMP=1` prints each draw list as JSON, one line per
        // mark, for a CPU rasteriser to draw without a GPU.
        if std::env::var_os("PETRA_MARK_DUMP").is_some() {
            for mark in &marks {
                let node = icon_in("m", *mark, IconBox::Glyph, IconTone::Primary);
                let json = serde_json::to_string(list(&node).commands()).expect("json");
                println!("DUMP {mark:?} {json}");
            }
        }
        for (i, a) in marks.iter().enumerate() {
            for b in &marks[i + 1..] {
                assert_ne!(picture(*a), picture(*b), "{a:?} and {b:?} draw the same");
            }
        }
    }

    /// Fill is the channel: the outline form strokes and fills least, the
    /// filled form strokes nothing at the shape's edge, and the half form
    /// sits between, so the three differ by how much ink is solid.
    #[test]
    fn the_three_fill_forms_grow_in_solid_ink() {
        let solid = |mark: IconMark| {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            list(&node)
                .commands()
                .iter()
                .filter(|c| match c {
                    Command::Rect { paint, .. }
                    | Command::Ellipse { paint, .. }
                    | Command::Path { paint, .. } => paint.fill.is_some(),
                    _ => false,
                })
                .count()
        };
        let stroked = |mark: IconMark| {
            let node = icon_in("m", mark, IconBox::Glyph, IconTone::Primary);
            list(&node)
                .commands()
                .iter()
                .filter(|c| match c {
                    Command::Rect { paint, .. }
                    | Command::Ellipse { paint, .. }
                    | Command::Path { paint, .. } => paint.stroke.is_some(),
                    _ => false,
                })
                .count()
        };
        for [outline, half, full] in FILL_SETS {
            assert!(
                solid(half) > solid(outline),
                "{half:?} adds solid ink to {outline:?}"
            );
            assert!(
                stroked(outline) > 0 && stroked(half) > 0,
                "{outline:?} and {half:?} keep the edge"
            );
            assert_eq!(stroked(full), 0, "{full:?} is solid, with no outline band");
        }
    }
}
