//! `progress` — Carbon progress bar: a labelled track plus fill, determinate
//! ([`progress`]) or indeterminate ([`progress_indeterminate`]).
//!
//! Anatomy (slice-d, SCSS `_progress-bar.scss`; T070 prefers SCSS):
//! 1. Label (required, `$text-primary`) — a visual `text` child and the
//!    accessible name on [`Role::Progress`].
//! 2. Helper text (optional) — [`progress_with_helper`] only; the three-arg
//!    constructor does not take one.
//! 3. Track — child key `"track"`. Carbon says `$border-subtle`
//!    (slice-d:122); Petra spends [`LAYER_ACCENT`], and that constant's doc
//!    is the argument for why copying the name would have been wrong here.
//! 4. Bar indicator (`$interactive` → [`ACCENT_PRIMARY`]) — child key `"fill"`.
//!
//! Carbon's fill is `transform: scaleX`. Petra keeps weighted [`Grid`]
//! columns so the existing fill-width tests can read placed rects. Tree
//! acceptance refuses a zero [`TrackSize::Weight`], so 0% and 100% still
//! carry [`MIN_WEIGHT`] on the empty side.
//!
//! # Indeterminate
//!
//! Carbon v11 (`_progress-bar.scss`, the non-v12 branch) paints the track's
//! `::after` with `linear-gradient(90deg, $interactive 12.5%, transparent
//! 12.5%)` at `background-size: 200% 100%`, and animates
//! `background-position-x` from `25%` to `-105%` over the first 80% of a
//! `1400ms` `linear` `infinite` cycle, holding for the last 20%. Worked
//! through for a track `W` wide, that is one sharp block `0.25 W` wide whose
//! leading edge travels from `-0.25 W` to `1.05 W`: it enters at the left,
//! crosses, leaves at the right, and the track is empty until the cycle
//! restarts. [`indeterminate_span`] is that arithmetic, and nothing else.
//!
//! The block rides the same weighted grid the determinate fill does, as three
//! columns — lead track, block, trail track — so no part of it needs the
//! track's width before layout. The weights are a pure function of the host
//! clock. A page passes its clock to the constructor; a contributed snapshot
//! is advanced by [`advance_ambient_progress`], the same way
//! `advance_ambient_spinners` turns a contributed spinner. The bar declares
//! `ambient`, so a frame carrying one asks for the next.
//!
//! Carbon declares no `prefers-reduced-motion` rule for this bar, and the
//! motion is the only thing that tells "working" from "stuck at some value",
//! so reduced motion does not stop it — the same call `loading.rs` makes for
//! the spinner.

use super::swatch;
use super::text::text;
use super::tokens::{ACCENT_PRIMARY, LAYER_ACCENT, SPACING_03, TEXT_MUTED, TEXT_PRIMARY, t};
use crate::geom::Align;
use crate::tree::{
    AxisConstraint, Constraints, GridSpan, Key, NodeKind, Props, Role, Semantics, TrackSize,
    ViewNode,
};

/// Carbon **big** (default, `--big` and the unmodified class): 8px track.
/// MEASURED `_progress-bar.scss:46,52`.
const BAR_HEIGHT: f32 = 8.0;

/// Carbon **small** (`--small`): 4px track. MEASURED `_progress-bar.scss:56`.
const BAR_HEIGHT_SM: f32 = 4.0;

/// Carbon minimum track/label width. MEASURED `_progress-bar.scss:34,48`.
const MIN_TRACK_WIDTH: f32 = 48.0;

/// Carbon's indeterminate cycle. MEASURED `_progress-bar.scss`
/// `animation-duration: 1400ms`, `linear`, `infinite`.
const INDETERMINATE_SECONDS: f64 = 1.4;

/// The fraction of the cycle the block travels; the rest is the hold.
/// MEASURED the keyframe's `80%, 100%` stop.
const TRAVEL_FRACTION: f32 = 0.8;

/// The block's width as a fraction of the track: `12.5%` of a `200%`-wide
/// gradient. MEASURED the gradient stop and `background-size`.
const BLOCK_FRACTION: f32 = 0.25;

/// Where the block's leading edge starts and ends, as fractions of the track:
/// `background-position-x` 25% → -105% on an image twice the track's width
/// puts the image's origin at `-0.25 W` and `1.05 W`.
const LEAD_FROM: f32 = -0.25;
const LEAD_TO: f32 = 1.05;

/// The [`Semantics::value`] an indeterminate bar announces: Carbon sets
/// `aria-busy` and no `aria-valuenow`, and "busy" is the word for that.
const BUSY: &str = "busy";

/// Smallest weight either bar track may carry.
///
/// Tree acceptance refuses a `TrackSize::Weight` that is not finite and
/// greater than zero (`Violation::ValueOutOfRange`), so a 0% or 100% bar
/// cannot express its empty side as weight `0.0` — it expresses it as a
/// weight small enough to round away instead.
const MIN_WEIGHT: f32 = 0.001;

/// Track thickness. Two-step Carbon scale, not sm/md/lg.
#[derive(Clone, Copy)]
enum ProgressSize {
    Big,
    Small,
}

impl ProgressSize {
    fn height(self) -> f32 {
        match self {
            Self::Big => BAR_HEIGHT,
            Self::Small => BAR_HEIGHT_SM,
        }
    }
}

/// One cell of the bar: a box that takes its width from the grid track it
/// sits in, coloured when it has something of its own to say.
///
/// [`swatch`] pins both axes to the extents it is handed, which is what a
/// checkbox box or a status dot wants — a fixed square. A progress cell is
/// the opposite case: the whole point of the grid's weighted columns is that
/// the fill is *as wide as the value says*, so the horizontal pin is dropped
/// here and the grid's [`Align::Stretch`] fills the track. The vertical pin
/// stays: the bar's thickness belongs to the component, not to the row it
/// lands in.
///
/// Do not pass `0.0` as a *kept* horizontal max. That was the original bug:
/// both cells declared `min = max = 0.0`, the weights were right, and the
/// placed fill was zero pixels wide.
fn bar_cell(key: &'static str, height: f32, background: Option<&str>) -> ViewNode {
    let mut cell = swatch(key, 0.0, height, background, None, None);
    cell.constraints.horizontal = AxisConstraint::default();
    cell
}

fn normalise(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// A progress bar.
///
/// `value` is normalised into `[0, 1]` once, here, before it drives either
/// the drawn fill (the grid's column weights) or the reported percentage
/// (`Semantics.value`) — so the two can never read as disagreeing with each
/// other the way two independently-rounded copies of the same number could.
/// That normalisation includes the non-finite cases: `f32::clamp` propagates
/// `NaN` while `f32::max` scrubs it, so a `NaN` that reached the two paths
/// separately announced "NaN%" over a bar drawn exactly half full — the one
/// input on which the guarantee above mattered was the one input that broke
/// it.
///
/// A non-finite `value` becomes `0.0` rather than a refusal. This library's
/// posture is that an unrepresentable state should be unrepresentable, and
/// where a constructor can say so it does ([`crate::token::StatusToken::new`]
/// and [`crate::token::TokenName::new`] both return `Result`). `progress`
/// returns a `ViewNode`, so refusal here would have to be a panic, and the
/// usual source of a `NaN` is a caller's `done / total` with `total == 0` —
/// the empty case of a real data source, not a programming error worth
/// taking the frame down for. `0.0` and not `1.0` because it is the reading
/// that claims nothing: a bar that says "0%" over a number nobody could
/// compute is wrong in the direction that does not announce a finished job
/// which never ran.
///
/// Carbon paints the fill with `$interactive`. Petra has no interactive
/// token; [`ACCENT_PRIMARY`] is the shipped interactive hue. The track is
/// [`LAYER_ACCENT`], for the reason that constant's doc gives. Status
/// finishes (`$support-success`
/// / `$support-error`) are not in the component token list and are not
/// invented here.
///
/// When the amount is unknown, use [`progress_indeterminate`].
pub fn progress(key: impl Into<Key>, label: impl Into<String>, value: f32) -> ViewNode {
    progress_sized(key, label, value, ProgressSize::Big, None)
}

/// Carbon **small** progress bar: 4px track. Same anatomy as [`progress`];
/// FR-058 still requires a label argument.
pub fn progress_sm(key: impl Into<Key>, label: impl Into<String>, value: f32) -> ViewNode {
    progress_sized(key, label, value, ProgressSize::Small, None)
}

/// Determinate bar plus Carbon helper text (`$text-secondary` → [`TEXT_MUTED`]).
///
/// The three-arg [`progress`] constructor does not take a helper. Error
/// helper colour (`$text-error`) is not in the token list and is not
/// invented here.
pub fn progress_with_helper(
    key: impl Into<Key>,
    label: impl Into<String>,
    value: f32,
    helper: impl Into<String>,
) -> ViewNode {
    progress_sized(key, label, value, ProgressSize::Big, Some(helper.into()))
}

/// Carbon indeterminate progress bar, big (8px track), at host clock `now`
/// (seconds). The label is required and is the accessible name;
/// [`Semantics::value`] reads `"busy"`, because there is no amount to read.
///
/// Called with the host's clock on every pass, as [`super::loading`] is. A
/// contributed snapshot is advanced by [`advance_ambient_progress`].
pub fn progress_indeterminate(key: impl Into<Key>, label: impl Into<String>, now: f64) -> ViewNode {
    progress_built(
        key,
        label,
        Fill::Indeterminate(indeterminate_phase(now)),
        ProgressSize::Big,
        None,
    )
}

/// Carbon indeterminate progress bar, small (4px track). Same anatomy and
/// motion as [`progress_indeterminate`].
pub fn progress_indeterminate_sm(
    key: impl Into<Key>,
    label: impl Into<String>,
    now: f64,
) -> ViewNode {
    progress_built(
        key,
        label,
        Fill::Indeterminate(indeterminate_phase(now)),
        ProgressSize::Small,
        None,
    )
}

/// Where in Carbon's 1400ms cycle the indeterminate block is at `now`
/// seconds: `[0, 1)`. Public for the same reason
/// [`super::loading::spinner_phase`] is: a test, or a page holding the
/// host's clock, reads the phase the bar drew.
#[must_use]
pub fn indeterminate_phase(now: f64) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    let phase = (now / INDETERMINATE_SECONDS).rem_euclid(1.0) as f32;
    phase
}

/// The visible part of the block at `phase`, as `(start, end)` fractions of
/// the track, both in `[0, 1]`. `start == end` when the block is off the
/// track: entering, leaving, or in the keyframe's hold.
#[must_use]
pub fn indeterminate_span(phase: f32) -> (f32, f32) {
    let phase = if phase.is_finite() {
        phase.rem_euclid(1.0)
    } else {
        0.0
    };
    let travelled = (phase / TRAVEL_FRACTION).min(1.0);
    let lead = LEAD_FROM + (LEAD_TO - LEAD_FROM) * travelled;
    let start = lead.clamp(0.0, 1.0);
    let end = (lead + BLOCK_FRACTION).clamp(0.0, 1.0);
    (start, end.max(start))
}

/// Rebuild every ambient indeterminate bar under `root` at host clock `now`.
///
/// The mirror of [`super::loading::advance_ambient_spinners`]: a contributed
/// tree is an owned snapshot, and without this walk an indeterminate bar
/// keeps asking for frames while its block stays where it was published.
/// Only the column weights move; the cells, their colours and the bar's
/// semantics are untouched.
pub fn advance_ambient_progress(root: &mut ViewNode, now: f64) {
    let columns = indeterminate_columns(indeterminate_phase(now));
    advance_walk(root, &columns);
}

fn advance_walk(node: &mut ViewNode, columns: &[TrackSize]) {
    if is_indeterminate_bar(node) {
        node.props.columns = columns.to_vec();
    }
    for child in &mut node.children {
        advance_walk(std::sync::Arc::make_mut(child), columns);
    }
}

/// An indeterminate bar as [`progress_built`] makes one: an ambient
/// [`Role::Progress`] grid announcing [`BUSY`] over three track columns.
fn is_indeterminate_bar(node: &ViewNode) -> bool {
    node.ambient
        && node.kind == NodeKind::Grid
        && node.semantics.role == Some(Role::Progress)
        && node.semantics.value.as_deref() == Some(BUSY)
        && node.props.columns.len() == 3
}

/// What the bar's track shows.
#[derive(Clone, Copy)]
enum Fill {
    /// A known amount, normalised into `[0, 1]`.
    Determinate(f32),
    /// No amount; the block at this phase of its cycle.
    Indeterminate(f32),
}

/// The three track columns for an indeterminate block at `phase`: lead
/// track, block, trail track. An empty column is a zero `Fixed` track, not
/// a [`MIN_WEIGHT`] one: at 2x a 0.001 share of a wide track is still two
/// device pixels, and in the keyframe's hold that left a sliver of block at
/// the track's right end while Carbon's track is empty.
fn indeterminate_columns(phase: f32) -> Vec<TrackSize> {
    let (start, end) = indeterminate_span(phase);
    [start, end - start, 1.0 - end]
        .into_iter()
        .map(|weight| {
            if weight < MIN_WEIGHT {
                TrackSize::Fixed { value: 0.0 }
            } else {
                TrackSize::Weight { weight }
            }
        })
        .collect()
}

fn progress_sized(
    key: impl Into<Key>,
    label: impl Into<String>,
    value: f32,
    size: ProgressSize,
    helper: Option<String>,
) -> ViewNode {
    progress_built(
        key,
        label,
        Fill::Determinate(normalise(value)),
        size,
        helper,
    )
}

fn progress_built(
    key: impl Into<Key>,
    label: impl Into<String>,
    fill: Fill,
    size: ProgressSize,
    helper: Option<String>,
) -> ViewNode {
    let key = key.into();
    let label = label.into();
    let height = size.height();

    // Determinate: fill then track. Indeterminate: track, block, track — the
    // block is the accent and both sides of it are the empty trough.
    let (columns, cells, value) = match fill {
        Fill::Determinate(done) => (
            vec![
                TrackSize::Weight {
                    weight: done.max(MIN_WEIGHT),
                },
                TrackSize::Weight {
                    weight: (1.0 - done).max(MIN_WEIGHT),
                },
            ],
            vec![
                bar_cell("fill", height, Some(ACCENT_PRIMARY)),
                bar_cell("track", height, Some(LAYER_ACCENT)),
            ],
            format!("{:.0}%", done * 100.0),
        ),
        Fill::Indeterminate(phase) => (
            indeterminate_columns(phase),
            vec![
                bar_cell("track", height, Some(LAYER_ACCENT)),
                bar_cell("fill", height, Some(ACCENT_PRIMARY)),
                bar_cell("trail", height, Some(LAYER_ACCENT)),
            ],
            BUSY.to_owned(),
        ),
    };
    // Label and helper span every column so they sit above and below the
    // whole track, not in one cell of it.
    let span = GridSpan {
        columns: columns.len(),
        rows: 1,
    };

    let bar_props = Props {
        columns,
        align: Some(Align::Stretch),
        // Label margin-bottom and helper margin-top are both `$spacing-03`
        // (8px). One row gap covers both Carbon numbers.
        row_spacing: Some(t(SPACING_03)),
        ..Props::default()
    };
    // The grid itself does not paint. A rail fill here would sit behind the
    // label (and helper), which Carbon draws on the page, not on the track.
    // Radius without a fill is `Outcome::Silent` in the paint pass, so the
    // grid stays Empty — a position for its children — and the track cells
    // carry the trough tone themselves.

    let mut caption = text("label", label.clone());
    caption
        .props
        .tokens
        .insert("foreground".into(), t(TEXT_PRIMARY));
    caption.props.span = Some(span);

    let mut children = vec![caption];
    children.extend(cells);
    if let Some(helper) = helper {
        let mut helper_node = text("helper", helper);
        helper_node
            .props
            .tokens
            .insert("foreground".into(), t(TEXT_MUTED));
        helper_node.props.span = Some(span);
        children.push(helper_node);
    }

    let mut node = ViewNode::new(NodeKind::Grid, key)
        .with_props(bar_props)
        .with_children(children)
        .with_constraints(Constraints {
            horizontal: AxisConstraint {
                min: Some(MIN_TRACK_WIDTH),
                max: None,
                priority: 0,
            },
            ..Constraints::default()
        })
        .with_ambient(matches!(fill, Fill::Indeterminate(_)));
    node.semantics = Semantics {
        role: Some(Role::Progress),
        label: Some(label),
        value: Some(value),
        ..Semantics::default()
    };
    node
}

#[cfg(test)]
mod tests {
    use super::{
        BAR_HEIGHT, BAR_HEIGHT_SM, BLOCK_FRACTION, INDETERMINATE_SECONDS, MIN_TRACK_WIDTH,
        MIN_WEIGHT, TRAVEL_FRACTION, advance_ambient_progress, indeterminate_phase,
        indeterminate_span, progress, progress_indeterminate, progress_indeterminate_sm,
        progress_sm, progress_with_helper,
    };
    use crate::component::tests::{assert_fits_parent, petrify_lone};
    use crate::component::tokens::{ACCENT_PRIMARY, LAYER_ACCENT, TEXT_MUTED, TEXT_PRIMARY};

    use crate::token::{ColorValue, Theme, TokenName, TokenValue};
    use crate::tree::{NodeKind, Role, TrackSize, ViewNode};

    fn child<'a>(node: &'a ViewNode, key: &str) -> &'a ViewNode {
        node.children
            .iter()
            .find(|c| c.key.as_str() == key)
            .unwrap_or_else(|| panic!("no direct child keyed `{key}`"))
    }

    fn token<'a>(node: &'a ViewNode, slot: &str) -> Option<&'a str> {
        node.props.tokens.get(slot).map(|name| name.as_str())
    }

    fn fill_weight(node: &ViewNode) -> f32 {
        match node.props.columns.first() {
            Some(TrackSize::Weight { weight }) => *weight,
            other => panic!("fill column must be a Weight, got {other:?}"),
        }
    }

    #[test]
    fn default_track_is_eight_px() {
        let node = progress("p", "Rebuild", 0.62);
        let fill = child(&node, "fill");
        assert_eq!(fill.constraints.vertical.min, Some(BAR_HEIGHT));
        assert_eq!(fill.constraints.vertical.max, Some(BAR_HEIGHT));
        assert_eq!(BAR_HEIGHT, 8.0);
        let track = child(&node, "track");
        assert_eq!(track.constraints.vertical.min, Some(8.0));
        assert_eq!(track.constraints.vertical.max, Some(8.0));
    }

    #[test]
    fn small_track_is_four_px() {
        let node = progress_sm("p", "Rebuild", 0.62);
        let fill = child(&node, "fill");
        assert_eq!(fill.constraints.vertical.min, Some(BAR_HEIGHT_SM));
        assert_eq!(fill.constraints.vertical.max, Some(BAR_HEIGHT_SM));
        assert_eq!(BAR_HEIGHT_SM, 4.0);
        assert_eq!(node.semantics.role, Some(Role::Progress));
    }

    #[test]
    fn fill_and_track_keys_are_present() {
        let node = progress("p", "Rebuild", 0.62);
        assert_eq!(node.kind, NodeKind::Grid);
        let _ = child(&node, "fill");
        let _ = child(&node, "track");
        let _ = child(&node, "label");
    }

    #[test]
    fn role_is_progress_and_the_label_is_inside_the_function() {
        let node = progress("p", "Rebuild", 0.62);
        assert_eq!(node.semantics.role, Some(Role::Progress));
        assert_eq!(node.semantics.label.as_deref(), Some("Rebuild"));
        assert_eq!(child(&node, "label").props.text.as_deref(), Some("Rebuild"));
        assert_eq!(
            token(child(&node, "label"), "foreground"),
            Some(TEXT_PRIMARY)
        );
    }

    #[test]
    fn a_value_of_zero_point_six_two_produces_a_non_zero_fill_weight() {
        let node = progress("p", "Rebuild", 0.62);
        let weight = fill_weight(&node);
        assert!(
            weight > 0.0,
            "a 0.62 bar produced fill weight {weight}, which is zero"
        );
        assert!(
            (weight - 0.62).abs() < f32::EPSILON,
            "fill weight {weight} is not 0.62"
        );
        let fill = child(&node, "fill");
        assert!(
            fill.constraints.horizontal.max != Some(0.0),
            "fill is pinned to zero width; dropping the swatch horizontal pin is the fix"
        );
        assert_eq!(
            fill.constraints.horizontal.min, None,
            "fill must take its width from the weighted column, not a min pin"
        );
    }

    /// The fill is the accent and the track is a *recessed* tone, never the
    /// hairline tone.
    ///
    /// Carbon spends `$border-subtle` on both a 1px line and this 8px rail
    /// (slice-d:122). Petra cannot: its dark layers ramp, so `border.subtle`
    /// is raised to `#9c9c9c` to keep a hairline visible against
    /// `surface.layer-three`, and an 8px rail filled with that reads as a
    /// second bar rather than an empty trough. Binding the track back to
    /// `BORDER_SUBTLE` fails here, which is the point: the name matching
    /// Carbon is exactly what made the defect invisible.
    #[test]
    fn carbon_colours_and_min_width() {
        let node = progress("p", "Rebuild", 0.62);
        assert_eq!(
            token(child(&node, "fill"), "background"),
            Some(ACCENT_PRIMARY)
        );
        assert_eq!(
            token(child(&node, "track"), "background"),
            Some(LAYER_ACCENT)
        );
        assert_eq!(node.constraints.horizontal.min, Some(MIN_TRACK_WIDTH));
        assert_eq!(MIN_TRACK_WIDTH, 48.0);
        assert!(!node.props.tokens.contains_key("background"));
        assert!(!node.props.tokens.contains_key("border"));
    }

    #[test]
    fn nan_and_out_of_range_normalise_once() {
        assert_eq!(
            progress("p", "Rebuild", f32::NAN)
                .semantics
                .value
                .as_deref(),
            Some("0%")
        );
        assert_eq!(
            progress("p", "Rebuild", f32::INFINITY)
                .semantics
                .value
                .as_deref(),
            Some("0%")
        );
        assert_eq!(
            progress("p", "Rebuild", -0.5).semantics.value.as_deref(),
            Some("0%")
        );
        assert_eq!(
            progress("p", "Rebuild", 1.5).semantics.value.as_deref(),
            Some("100%")
        );
        assert_eq!(fill_weight(&progress("p", "Rebuild", 0.0)), MIN_WEIGHT);
        let full = fill_weight(&progress("p", "Rebuild", 1.0));
        assert!(full >= 1.0 - MIN_WEIGHT);
    }

    #[test]
    fn helper_is_optional_and_does_not_change_the_three_arg_signature() {
        let node = progress_with_helper("p", "Rebuild", 0.5, "About a minute left");
        assert_eq!(node.semantics.role, Some(Role::Progress));
        let helper = child(&node, "helper");
        assert_eq!(helper.props.text.as_deref(), Some("About a minute left"));
        assert_eq!(token(helper, "foreground"), Some(TEXT_MUTED));
        let _ = child(&node, "fill");
        let _ = child(&node, "track");
    }

    fn color(theme: &Theme, name: &str) -> ColorValue {
        match theme.value(&TokenName::new(name).unwrap()).unwrap() {
            TokenValue::Color(c) => *c,
            other => panic!("{name} is not a colour: {other:?}"),
        }
    }

    /// Class 2's exact suspect: `fill` and `track` are childless swatches
    /// (`bar_cell`'s own doc), the same shape as the Accordion divider that
    /// petrified 0px wide. This module's own fix predates this audit (see
    /// `a_value_of_zero_point_six_two_produces_a_non_zero_fill_weight`
    /// above), but that test reads the *weight* prop, never a placed rect —
    /// this is the frame-level check the audit plan requires, at 0%, a mid
    /// value, and 100%, where the empty side's weight is
    /// [`MIN_WEIGHT`] (0.001), the case most likely to round away to a
    /// zero-pixel placement.
    #[test]
    fn fill_and_track_place_with_a_real_nonzero_rect_at_every_value() {
        for (label, value) in [("0%", 0.0), ("62%", 0.62), ("100%", 1.0)] {
            let frame = petrify_lone(progress("p", "Rebuild", value));
            assert!(!frame.placements.is_empty(), "{label}: nothing placed");
            let fill = frame
                .placements
                .iter()
                .find(|p| p.id.ends_with("/fill"))
                .unwrap_or_else(|| panic!("{label}: no placement ending /fill"));
            let track = frame
                .placements
                .iter()
                .find(|p| p.id.ends_with("/track"))
                .unwrap_or_else(|| panic!("{label}: no placement ending /track"));
            assert!(
                fill.rect.w > 0.0 && fill.rect.h > 0.0,
                "{label}: fill placed with a degenerate rect {:?}",
                fill.rect
            );
            assert!(
                track.rect.w > 0.0 && track.rect.h > 0.0,
                "{label}: track placed with a degenerate rect {:?}",
                track.rect
            );
            for p in &frame.placements {
                assert!(
                    !p.paint.overflowed,
                    "{label}: {} drew content larger than its own rect",
                    p.id
                );
                if let Some(parent_idx) = p.parent {
                    assert_fits_parent(label, p, &frame.placements[parent_idx]);
                }
            }
        }
    }

    /// Check E: the label and helper text against the page ground the bar
    /// sits on (the bar itself binds no `background` — its own doc says the
    /// grid stays `Empty`), in both themes.
    #[test]
    fn label_and_helper_text_clear_aa_contrast_on_the_page_ground() {
        const MIN_TEXT_CONTRAST: f32 = 4.5;
        use super::super::tokens::SURFACE_BASE;
        for theme in [crate::token::light(), crate::token::dark()] {
            let bg = color(&theme, SURFACE_BASE);
            let node = progress_with_helper("p", "Rebuild", 0.5, "About a minute left");
            for label_key in ["label", "helper"] {
                let label = child(&node, label_key);
                let fg_name = label
                    .props
                    .tokens
                    .get("foreground")
                    .expect("label text binds a foreground");
                let opacity = label.props.opacity.unwrap_or(1.0);
                let fg = color(&theme, fg_name.as_str()).faded(opacity).over(bg);
                let ratio = fg.contrast_ratio(bg);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label_key} at {ratio:.2}:1 against page ground fails AA {MIN_TEXT_CONTRAST}:1"
                );
            }
        }
    }

    fn weights(node: &ViewNode) -> Vec<f32> {
        node.props
            .columns
            .iter()
            .map(|c| match c {
                TrackSize::Weight { weight } => *weight,
                TrackSize::Fixed { value } if *value == 0.0 => 0.0,
                other => panic!("a bar column must be a Weight or empty, got {other:?}"),
            })
            .collect()
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    /// Carbon's keyframe, worked through: the block is off the track at the
    /// start of the cycle, fully on it once its leading edge reaches zero,
    /// crossing in the middle, gone by the end of the travel, and gone for
    /// the whole hold.
    #[test]
    fn the_block_crosses_the_track_on_carbons_keyframe() {
        assert_eq!(indeterminate_span(0.0), (0.0, 0.0), "enters from the left");
        // Leading edge at 0: a quarter of a track width into a 1.3-wide trip.
        let entered = TRAVEL_FRACTION * (BLOCK_FRACTION / 1.3);
        let (a, b) = indeterminate_span(entered);
        assert!(close(a, 0.0) && close(b, BLOCK_FRACTION), "({a}, {b})");
        // Leading edge at 0.4.
        let mid = TRAVEL_FRACTION * ((0.4 + BLOCK_FRACTION) / 1.3);
        let (a, b) = indeterminate_span(mid);
        assert!(close(a, 0.4) && close(b, 0.65), "({a}, {b})");
        // Leading edge past the right end, and the hold after it.
        for phase in [TRAVEL_FRACTION * (1.25 / 1.3) + 0.001, 0.8, 0.9, 0.999] {
            let (a, b) = indeterminate_span(phase);
            assert!(close(a, b), "phase {phase}: the block shows ({a}, {b})");
        }
        assert_eq!(INDETERMINATE_SECONDS, 1.4, "Carbon's 1400ms");
        assert!(close(indeterminate_phase(0.7), 0.5));
        assert!(
            close(indeterminate_phase(1.4 + 0.35), 0.25),
            "the cycle repeats"
        );
        assert_eq!(indeterminate_span(f32::NAN), (0.0, 0.0));
    }

    /// The indeterminate bar is the determinate bar's anatomy with a block in
    /// the middle of the trough: lead track, accent block, trail track, the
    /// label across all three, `busy` for a value, and an ambient declaration
    /// so a frame carrying it asks for the next.
    #[test]
    fn the_indeterminate_bar_is_an_ambient_busy_progress_with_a_block() {
        for (node, height) in [
            (progress_indeterminate("p", "Indexing", 0.5), BAR_HEIGHT),
            (
                progress_indeterminate_sm("p", "Indexing", 0.5),
                BAR_HEIGHT_SM,
            ),
        ] {
            assert_eq!(node.semantics.role, Some(Role::Progress));
            assert_eq!(node.semantics.label.as_deref(), Some("Indexing"));
            assert_eq!(node.semantics.value.as_deref(), Some("busy"));
            assert!(
                node.ambient,
                "the block moves on its own, so it is declared"
            );
            assert_eq!(node.props.columns.len(), 3);
            for (key, colour) in [
                ("track", LAYER_ACCENT),
                ("fill", ACCENT_PRIMARY),
                ("trail", LAYER_ACCENT),
            ] {
                let cell = child(&node, key);
                assert_eq!(token(cell, "background"), Some(colour), "{key}");
                assert_eq!(cell.constraints.vertical.max, Some(height), "{key}");
            }
            assert_eq!(
                child(&node, "label").props.span.map(|s| s.columns),
                Some(3),
                "the label spans the whole track"
            );
        }
        assert!(
            !progress("p", "Rebuild", 0.5).ambient,
            "a determinate bar is still and must not keep the window awake"
        );
    }

    /// The placed block is where the keyframe says, in pixels: a quarter of
    /// the bar wide at mid-travel, and nothing during the hold.
    #[test]
    fn the_placed_block_is_a_quarter_of_the_track_mid_travel_and_gone_in_the_hold() {
        let mid = INDETERMINATE_SECONDS * f64::from(TRAVEL_FRACTION * (0.65 / 1.3));
        let frame = petrify_lone(progress_indeterminate("p", "Indexing", mid));
        let rect = |tail: &str| {
            frame
                .placements
                .iter()
                .find(|p| p.id.ends_with(tail))
                .unwrap_or_else(|| panic!("no placement ending {tail}"))
                .rect
        };
        let (lead, block, trail) = (rect("/track"), rect("/fill"), rect("/trail"));
        let width = lead.w + block.w + trail.w;
        assert!(
            (block.w / width - BLOCK_FRACTION).abs() < 0.02,
            "block {} of {width}",
            block.w
        );
        assert!(
            (lead.w / width - 0.4).abs() < 0.02,
            "lead {} of {width}",
            lead.w
        );
        assert!(
            block.x >= lead.x + lead.w - 0.5,
            "the block sits after the lead"
        );

        let hold = INDETERMINATE_SECONDS * 0.9;
        let frame = petrify_lone(progress_indeterminate("p", "Indexing", hold));
        let block = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/fill"))
            .expect("the block cell is still placed")
            .rect;
        assert_eq!(block.w, 0.0, "the hold shows no block, not even a sliver");

        // Entering: the block starts flush with the track's left end.
        let frame = petrify_lone(progress_indeterminate("p", "Indexing", 0.0));
        let lead = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/track"))
            .expect("the lead cell is still placed")
            .rect;
        assert_eq!(lead.w, 0.0, "no lead track left of an entering block");
    }

    /// A contributed snapshot is published once and advanced by the host:
    /// the walk moves an indeterminate bar's block and leaves a determinate
    /// bar, which is not ambient, exactly as it was.
    #[test]
    fn the_host_walk_moves_a_published_block_and_leaves_a_determinate_bar_alone() {
        let mut root = ViewNode::new(NodeKind::Stack, "root")
            .child(progress_indeterminate("busy", "Indexing", 0.0))
            .child(progress("known", "Rebuild", 0.3));
        let before_busy = weights(&root.children[0]);
        let before_known = weights(&root.children[1]);
        advance_ambient_progress(&mut root, INDETERMINATE_SECONDS * 0.4);
        let after = weights(&root.children[0]);
        assert_ne!(before_busy, after, "the walk did not move the block");
        assert_eq!(
            after,
            weights(&progress_indeterminate(
                "x",
                "y",
                INDETERMINATE_SECONDS * 0.4
            )),
            "the walk draws exactly what the constructor draws at that clock"
        );
        assert_eq!(weights(&root.children[1]), before_known);
        assert!(after.iter().all(|w| *w == 0.0 || *w >= MIN_WEIGHT));
    }
}
