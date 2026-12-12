//! `tab` and `tab_bar` — Carbon Tabs (slice-e).
//!
//! Line is the default ([`tab`], [`tab_bar`]). Contained and Vertical are
//! extra constructors. Callers wrap a tab with [`super::disabled`] to make
//! it unavailable.
//!
//! A Line/Contained strip whose tabs overflow its width is Carbon's
//! scrollable state (see [`scrollable_row`]): it clips and is reachable by
//! wheel or Tab, never squeezes a tab under its own label, and shows the
//! two overflow-nav buttons (Carbon's `ChevronLeft`/`ChevronRight` at a
//! `$spacing-08` target) at whichever end has tabs past it. The scroll
//! places them at layout time, the only point at which overflow is known
//! ([`crate::tree::ScrollIndicators::Buttons`]). Still missing: the
//! buttons' CSS-gradient edge fade (this library has no gradient
//! primitive) and dismissible chrome (a close affordance per tab).

use super::icon::{IconMark, IconTone, icon_toned};
use super::text::text;
use super::tokens::{
    ACCENT_PRIMARY, BORDER_SUBTLE, BUTTON_DISABLED, CHROME_GROUND, CHROME_HOVER, CHROME_RULE,
    CHROME_SELECTED, CHROME_SIDE, ICON_DISABLED, LAYER_HOVER, SIZE_LG, SIZE_MD, SIZE_XL,
    SPACING_01, SPACING_03, SPACING_05, SURFACE_BASE, SURFACE_RAISED, TEXT_FAINT, TEXT_MUTED,
    TEXT_PRIMARY, TYPOGRAPHY_BODY_COMPACT, TYPOGRAPHY_HEADING_SM, TYPOGRAPHY_LABEL, t,
};
use super::{pad, stack};
use crate::geom::{Align, Axis};
use crate::tree::{
    AxisConstraint, Behaviour, Constraints, FocusFigure, Intent, Interaction, Key, NodeKind, Phase,
    Props, Role, Semantics, TrackSize, ViewNode,
};

/// Carbon line/contained tab height (`2.5rem`). [`SIZE_MD`] is that number.
const LINE_INDICATOR: f32 = 2.0;
/// Carbon selected vertical indicator (`border-left: 3px`).
const VERTICAL_INDICATOR: f32 = 3.0;
/// A selected tab's label style: Carbon's `$heading-compact-01` — 14px
/// Medium, the *same size* as the unselected `$body-compact-01` label, with
/// only the weight stepping up (slice-e.md T101, MEASURED from SCSS: "14px
/// SemiBold selected vs 14px Regular unselected").
///
/// This is `"typography.heading-sm"` in [`super::tokens::TYPOGRAPHY_RAMP`]'s
/// own mapping table (`heading-sm` → Carbon's `heading-compact-01`), not
/// [`super::tokens::TYPOGRAPHY_HEADING`] — that constant is Carbon's
/// `heading-03` (20px), a page-heading role three sizes up from a tab label.
/// Binding it here is what made a selected tab's own label overflow its own
/// budget: nothing shrank, the label just grew 14px → 20px, six units taller
/// than the 40px tab has room for and wide enough to blow past its column.
/// No shipped component binds `heading-sm` yet, so `component::tokens` does
/// not export a constant for it; this file does not own that module, so the
/// name is declared locally, at the exact string `component::tokens` would
/// use if it did.

#[derive(Clone, Copy)]
enum Variant {
    Line,
    Contained,
    Vertical,
}

/// One Line tab. `selected` is declared in `Semantics` and shown as a 2px
/// underline keyed `"indicator"` — never colour alone.
///
/// Height is [`SIZE_MD`] (40) — the ladder's md step, and the only one
/// Carbon documents for a line tab (slice-e "Sizes": "Line/Contained tabs
/// are 40px"). Padding is `$spacing-05` inline / `$spacing-03`
/// block. Unselected label is [`TEXT_MUTED`]; selected is [`TEXT_PRIMARY`]
/// plus [`TYPOGRAPHY_HEADING_SM`]. Fill stays [`SURFACE_BASE`] so
/// [`super::on_layer`] can seat an unselected tab flush with its ground.
///
/// Wrap with [`super::disabled`] for the unavailable state. The label already
/// binds `foreground@disabled`.
pub fn tab(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    tab_variant(key, label, selected, Variant::Line, SIZE_MD)
}

/// One Contained tab: filled strip, 2px *top* indicator, md (40) tall.
///
/// Unselected fill is [`SURFACE_RAISED`]; selected is [`SURFACE_BASE`] (the
/// panel the tab sits on). Hover is [`LAYER_HOVER`].
pub fn contained_tab(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    tab_variant(key, label, selected, Variant::Contained, SIZE_MD)
}

/// [`contained_tab`] at the ladder's lg step (48).
///
/// Carbon's "tall" contained strip is `layout.use('size', $min:'lg',
/// $max:'xl', $default:'xl')` (slice-e "Sizes") — a clamp over the lg–xl
/// range, so 48 is its floor and [`contained_tab_xl`] its default. This
/// file carries the clamp's two endpoints as the two named steps rather
/// than a fluid height the engine has no layout-size axis for.
#[must_use]
pub fn contained_tab_lg(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    tab_variant(key, label, selected, Variant::Contained, SIZE_LG)
}

/// [`contained_tab`] at the ladder's xl step (64) — Carbon's tall
/// contained default, and the same `4rem` the vertical strip pins.
#[must_use]
pub fn contained_tab_xl(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    tab_variant(key, label, selected, Variant::Contained, SIZE_XL)
}

/// One Vertical tab: 64px tall (Carbon `4rem` — the same number as
/// [`SIZE_XL`], the ladder's xl step), 3px *left* indicator.
pub fn vertical_tab(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    tab_variant(key, label, selected, Variant::Vertical, SIZE_XL)
}

/// Carbon's `--icon` modifier (register row #466): a Line tab whose label
/// is followed by a caller-supplied 16×16 glyph — Carbon pins no glyph of
/// its own to a tab label (slice-e, `Icons`), so the mark is the caller's,
/// and its ink is the label's own at the same state.
///
/// The padding is Carbon's exactly (slice-e "Key numbers"): the body's
/// `$spacing-05` inline padding is the label's 16, the 8 between label and
/// mark is the icon's `padding-left`, and the same body padding is its
/// `padding-right` 16.
#[must_use]
pub fn tab_with_icon(
    key: impl Into<Key>,
    label: impl Into<String>,
    selected: bool,
    mark: IconMark,
) -> ViewNode {
    tab_variant_full(
        key,
        label,
        None,
        Some(mark),
        selected,
        Variant::Line,
        SIZE_MD,
    )
}

/// Carbon's `--secondary-label` (register row #467): a Contained tab
/// carrying the optional second, smaller line under its label — 12px
/// Regular at every state (slice-e, MEASURED: "secondary label 12px
/// Regular always").
///
/// The item is a *floor* at the md step, not a pin: two lines plus the
/// body's `$spacing-03` block padding do not fit a 40-unit item, and
/// Carbon's two-line tab item grows to its content (`min-height`, not
/// `height`). Pinned at md the crush falls on the second line — it
/// renders as a 4-unit sliver — so this form hugs and keeps 40 as its
/// minimum.
///
/// Carbon pairs this modifier with the grid-aware width alignment (row
/// #470, not built): the two are documented together, but the label
/// itself is an anatomy part (Contained item B), not a width behaviour,
/// and is complete at auto-width. The residual is the equal-column
/// alignment, not the label.
#[must_use]
pub fn contained_tab_with_secondary(
    key: impl Into<Key>,
    label: impl Into<String>,
    secondary: impl Into<String>,
    selected: bool,
) -> ViewNode {
    let mut node = tab_variant_full(
        key,
        label,
        Some(secondary.into()),
        None,
        selected,
        Variant::Contained,
        SIZE_MD,
    );
    // min stays the md step (Carbon's `min-height: 40px`); max opens so
    // the item can grow to its two lines. See the doc comment.
    node.constraints.vertical.max = None;
    node
}

/// The Line strip: already-built [`tab`] children under `Role::TabList`.
///
/// Carries no label and no interactions of its own. FR-058's role-and-label
/// obligation is about actionable nodes; each [`tab`] inside already carries
/// its own. Inter-tab gap is [`SPACING_01`] — Carbon's 1px margin has no
/// matching token, and this is the smallest shipped step rather than an
/// invented name.
pub fn tab_bar(key: impl Into<Key>, tabs: Vec<ViewNode>) -> ViewNode {
    tab_list(key, Axis::Horizontal, Some(SPACING_01), None, tabs)
}

/// Contained strip: flush tabs, [`SURFACE_RAISED`] fill, `Role::TabList`.
pub fn contained_tab_bar(key: impl Into<Key>, tabs: Vec<ViewNode>) -> ViewNode {
    tab_list(key, Axis::Horizontal, None, Some(SURFACE_RAISED), tabs)
}

/// Vertical strip: [`Axis::Vertical`], `Role::TabList`, no interactions.
pub fn vertical_tab_bar(key: impl Into<Key>, tabs: Vec<ViewNode>) -> ViewNode {
    tab_list(key, Axis::Vertical, None, Some(SURFACE_RAISED), tabs)
}

fn tab_variant(
    key: impl Into<Key>,
    label: impl Into<String>,
    selected: bool,
    variant: Variant,
    height: f32,
) -> ViewNode {
    tab_variant_full(key, label, None, None, selected, variant, height)
}

/// The whole of one tab. `secondary` is [`contained_tab_with_secondary`]'s
/// second line; `mark` is [`tab_with_icon`]'s trailing glyph — at most one
/// of the two, since Carbon documents the icon as trailing the *label*
/// and the secondary as sitting under it, and a tab carrying both would be
/// two modifiers' worth of claim with one modifier's evidence.
fn tab_variant_full(
    key: impl Into<Key>,
    label: impl Into<String>,
    secondary: Option<String>,
    mark: Option<IconMark>,
    selected: bool,
    variant: Variant,
    height: f32,
) -> ViewNode {
    assert!(
        secondary.is_none() || mark.is_none(),
        "a tab carries either the secondary-label modifier or the icon \
         modifier, not both"
    );
    let key = key.into();
    let label = label.into();

    let mut label_node = text("label", label.clone());
    label_node.props.style = Some(t(if selected {
        TYPOGRAPHY_HEADING_SM
    } else {
        // `body-compact` (14/18), the line height `heading-sm` has. `body`
        // (14/20) centred the resting label one unit above the selected one
        // in every tab strip (shell audit, 2026-11-08).
        TYPOGRAPHY_BODY_COMPACT
    }));
    label_node.props.tokens.insert(
        "foreground".into(),
        t(if selected { TEXT_PRIMARY } else { TEXT_MUTED }),
    );
    // Carbon (slice-e:137): "disabled label `$text-disabled`, border-bottom
    // `$border-disabled`". The label takes the crate's disabled-label ink,
    // not `$text-disabled`'s 25% fade (spec 008 FR-023; the measurement
    // lives in `component::text`'s `DISABLED_TEXT`).
    // A contained or vertical tab's ground swaps to `button-disabled`, where
    // the faint label ink fails the floor, so those keep the on-fill ink.
    let disabled_ink = match variant {
        Variant::Line => super::text::DISABLED_TEXT,
        Variant::Contained | Variant::Vertical => super::text::DISABLED_TEXT_ON_FILL,
    };
    label_node
        .props
        .tokens
        .insert("foreground@disabled".into(), t(disabled_ink));

    // Carbon's own padding maths (slice-e, "Key numbers"): the body's
    // `$spacing-05` inline padding *is* the label's 16px inset; the 8
    // between label and icon is the icon's own `padding-left`; the body
    // padding again is its `padding-right`. At most one of the two
    // modifiers exists (asserted above).
    let mut children: Vec<ViewNode> = Vec::new();
    let mut vertical_labels = false;
    if let Some(secondary) = secondary {
        children.push(label_node);
        // Carbon `label-01` — 12px Regular *always* (slice-e, MEASURED:
        // "secondary label 12px Regular always") — under the label's own
        // 14px step, in the label's ink.
        let mut sec = text("secondary", secondary);
        sec.props.style = Some(t(TYPOGRAPHY_LABEL));
        sec.props.tokens.insert(
            "foreground".into(),
            t(if selected { TEXT_PRIMARY } else { TEXT_MUTED }),
        );
        sec.props
            .tokens
            .insert("foreground@disabled".into(), t(disabled_ink));
        children.push(sec);
        vertical_labels = true;
    } else {
        children.push(label_node);
    }
    if let Some(icon) = mark {
        // Carbon's `--icon`: the glyph trails the label in the label's own
        // ink — `icon-primary` on the selected tab's `$text-primary`, the
        // furniture tone under the unselected `$text-muted` label.
        let mut glyph = icon_toned(
            "icon",
            icon,
            if selected {
                IconTone::Primary
            } else {
                IconTone::Secondary
            },
        );
        glyph
            .props
            .tokens
            .insert("foreground@disabled".into(), t(ICON_DISABLED));
        children.push(glyph);
    }
    let two_children = children.len() == 2;
    let mut body = stack(
        "body",
        if vertical_labels {
            Axis::Vertical
        } else {
            Axis::Horizontal
        },
        None,
        children,
    );
    body.props.align = Some(Align::Center);
    body.props.spacing = match (vertical_labels, two_children) {
        (true, _) => Some(t(SPACING_01)),
        (false, true) => Some(t(SPACING_03)),
        (false, false) => None,
    };
    body.props.padding = Some(pad(SPACING_05, SPACING_03));

    let (along, thickness) = match variant {
        Variant::Vertical => (Axis::Vertical, VERTICAL_INDICATOR),
        Variant::Line | Variant::Contained => (Axis::Horizontal, LINE_INDICATOR),
    };
    let fill = match (variant, selected) {
        (_, true) => Some(ACCENT_PRIMARY),
        (Variant::Line, false) => Some(BORDER_SUBTLE),
        (Variant::Contained | Variant::Vertical, false) => None,
    };
    let mut mark = indicator_bar(along, thickness, fill);
    // Carbon's `$border-disabled` on the disabled tab's indicator
    // (slice-e:137). Petra's vocabulary has no `border-disabled` name; the
    // crate's disabled-edge tone is `icon-disabled` — the same substitution
    // `controls::empty_mark` documents for a checkbox's outline. Only a
    // mark that draws one: an indicator with no fill is silent, and a
    // `@disabled` binding on it would draw a bar that is not there at rest.
    if fill.is_some() {
        mark.props
            .tokens
            .insert("background@disabled".into(), t(ICON_DISABLED));
    }

    // The item height is the ladder step the constructor took (slice-e
    // "Sizes"); the variant only decides which edge the indicator pins to.
    let (columns, rows, children) = match variant {
        Variant::Line => (
            vec![TrackSize::FitContent],
            vec![
                TrackSize::Weight { weight: 1.0 },
                TrackSize::Fixed {
                    value: LINE_INDICATOR,
                },
            ],
            vec![body, mark],
        ),
        Variant::Contained => (
            vec![TrackSize::FitContent],
            vec![
                TrackSize::Fixed {
                    value: LINE_INDICATOR,
                },
                TrackSize::Weight { weight: 1.0 },
            ],
            vec![mark, body],
        ),
        Variant::Vertical => (
            vec![
                TrackSize::Fixed {
                    value: VERTICAL_INDICATOR,
                },
                TrackSize::Weight { weight: 1.0 },
            ],
            vec![TrackSize::Weight { weight: 1.0 }],
            vec![mark, body],
        ),
    };

    let mut props = Props {
        columns,
        rows,
        align: Some(Align::Stretch),
        ..Props::default()
    };
    match variant {
        Variant::Line => {
            props.tokens.insert("background".into(), t(SURFACE_BASE));
        }
        Variant::Contained | Variant::Vertical => {
            props.tokens.insert("background".into(), t(SURFACE_RAISED));
            props
                .tokens
                .insert("background@hover".into(), t(LAYER_HOVER));
            // Carbon (slice-e:137): a contained tab's disabled background
            // "becomes `$button-disabled` (a button token reused here,
            // MEASURED via the SCSS `@use '../button/tokens' as button`)".
            props
                .tokens
                .insert("background@disabled".into(), t(BUTTON_DISABLED));
            props
                .tokens
                .insert("background@selected".into(), t(SURFACE_BASE));
            props
                .tokens
                .insert("background@selected-hover".into(), t(SURFACE_BASE));
        }
    }

    let intents: &[Interaction] = match variant {
        Variant::Line => &[Interaction::Focus, Interaction::Click],
        Variant::Contained | Variant::Vertical => {
            &[Interaction::Focus, Interaction::Click, Interaction::Hover]
        }
    };

    let mut node = ViewNode::new(NodeKind::Grid, key)
        .with_props(props)
        .with_children(children)
        .with_constraints(Constraints {
            vertical: AxisConstraint {
                min: Some(height),
                max: Some(height),
                priority: 0,
            },
            ..Constraints::default()
        })
        .interactive(Role::Tab, label, intents)
        // Spec 010: exclusive among siblings in the strip.
        .with_behaviour(Behaviour {
            intent: Intent::Select,
            phase: Phase::OnRelease,
        })
        .owning_its_text();
    node.semantics.selected = selected;
    // Carbon focuses a tab with the ring: `.cds--tabs__nav-link:focus` is
    // `@include focus-outline('outline')` — `outline: 2px solid $focus;
    // outline-offset: -2px`, a 2-unit stroke inside the tab's own edge
    // (`components/tabs/_tabs.scss:497-499`, and the same mixin again at
    // `:140`, `:421-423`, `:727-728` for the close button, the scroll
    // buttons and the panel).
    //
    // `mark` is a different rule. It is pinned to one of the tab's own
    // edges — 2 units at the bottom (Line), 2 at the top (Contained), 3 at
    // the left (Vertical) — from `.cds--tabs__nav-item--selected`'s
    // `border-block-end: 2px solid $border-interactive` under `// Item
    // Selected` (`_tabs.scss:593-596`). It says *which tab is current*, not
    // *where the keyboard is*.
    //
    // The two coexist even though `$focus` and `$border-interactive` are the
    // same value in the light themes (`#0f62fe`, `@carbon/themes` generated
    // `_themes.scss` `$white` and `$g10`), because a ring has four edges and
    // an indicator has one. Wherever the ring's bottom band lands on a Line
    // tab's indicator, its top, left and right bands are on pixels the
    // indicator never touches.
    // `a_tabs_ring_marks_edges_its_indicator_does_not` measures that.
    //
    // Which variant gets the ring is decided per variant, not once for the
    // strip, under the operator's rule of 2026-09-05 that a box is only for
    // where a bar will not fit:
    //
    // The operator's call of 2026-09-06 is no boxes on this row. What is
    // left is decided by geometry rather than taste: the selection indicator
    // already owns one edge of each variant, and the focus figure may not
    // share it, or the two accent marks read as one.
    //
    // * **Line** — the indicator is on the tab's own *bottom* edge, so a
    //   `BarInside` stripe would sit exactly on it and a selected tab would
    //   show no focus at all. `Sides` was the answer until 2026-09-06 and
    //   the operator photographed it clipping: the strip clips its own
    //   height, so bars standing `hug_gap` outside a tab are cut off at top
    //   and bottom. Their instruction is that an element already carrying a
    //   blue line on its bottom edge takes the bar *below* it, which is the
    //   one figure that neither collides nor clips: `BarUnder`.
    //
    //   It does put two accent lines two units apart on a selected tab.
    //   That was reported against this strip once, in the other direction —
    //   R6 wanted them further apart, not merged — and the shadow under the
    //   bar is what separates them now.
    // * **Contained** — the indicator is on the *top* edge, so the bottom
    //   edge is free. But a contained strip heads its panel flush (Carbon
    //   joins the selected tab to the panel by fill), so there is no run
    //   below a tab: a `BarUnder` hung five units into the panel's first
    //   row, over whatever the panel draws there (an editor's line-number
    //   gutter, seen in the shell on 2026-11-22). `BarInside` keeps the
    //   stripe on the tab's own bottom edge, clear of the top indicator.
    // * **Vertical** — the indicator is on the *left*, so `Sides` would
    //   collide the way a bar collides on Line. The tabs also stack, and the
    //   measured gap between `tab-vert-0` and `tab-vert-1` is smaller than
    //   the five units `BarUnder` needs. Both outset figures are out, and
    //   the bottom edge is free: `BarInside`, which needs no run at all.
    node.semantics.focus_figure = match variant {
        Variant::Line => FocusFigure::BarUnder,
        Variant::Vertical => FocusFigure::BarInside,
        Variant::Contained => FocusFigure::BarInside,
    };
    node
}

/// A workbench document tab's height: the reference editors' 35.
pub const DOCUMENT_TAB_HEIGHT: f32 = 35.0;
/// The selected document tab's top indicator. One unit: a workbench frame
/// marks the current document quietly, and the fill change says it too.
const DOCUMENT_INDICATOR: f32 = 1.0;

/// One tab of a workbench's document strip: the file an editor shows.
///
/// [`DOCUMENT_TAB_HEIGHT`] (35) tall, `$spacing-03` across each side of
/// the label, one weight in both states (the reference editors do not
/// embolden the current tab, so the strip does not reflow when the
/// selection moves). At rest the tab is on the frame (`chrome.side`) with
/// a `text.faint` label; selected it takes the working surface's fill
/// (`chrome.ground`), so it joins the document under it, a `text.primary`
/// label, and a one-unit accent bar on its top edge. The fill and the bar
/// are two channels, neither a hue a red-green colour-blind reader loses.
/// A one-unit `chrome.rule` on the trailing edge parts it from the next tab.
pub fn document_tab(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    let key = key.into();
    let label = label.into();
    let mut label_node = text("label", label.clone());
    label_node.props.style = Some(t(TYPOGRAPHY_BODY_COMPACT));
    label_node.props.tokens.insert(
        "foreground".into(),
        t(if selected { TEXT_PRIMARY } else { TEXT_FAINT }),
    );
    super::text::disabled_label_ink(&mut label_node.props);
    let mut body = stack("body", Axis::Horizontal, None, vec![label_node]);
    body.props.align = Some(Align::Center);
    body.props.padding = Some(pad(SPACING_03, SPACING_01));
    let mark = indicator_bar(
        Axis::Horizontal,
        DOCUMENT_INDICATOR,
        selected.then_some(ACCENT_PRIMARY),
    );
    let mut edge = stack("edge", Axis::Vertical, None, vec![]);
    edge.props
        .tokens
        .insert("background".into(), t(CHROME_RULE));
    let mut props = Props {
        columns: vec![TrackSize::FitContent, TrackSize::Fixed { value: 1.0 }],
        rows: vec![
            TrackSize::Fixed {
                value: DOCUMENT_INDICATOR,
            },
            TrackSize::Weight { weight: 1.0 },
        ],
        align: Some(Align::Stretch),
        ..Props::default()
    };
    props.tokens.insert("background".into(), t(CHROME_SIDE));
    props
        .tokens
        .insert("background@hover".into(), t(CHROME_HOVER));
    props
        .tokens
        .insert("background@selected".into(), t(CHROME_GROUND));
    props
        .tokens
        .insert("background@selected-hover".into(), t(CHROME_GROUND));
    props
        .tokens
        .insert("background@disabled".into(), t(CHROME_SELECTED));
    // The strip's hairline runs under every tab but the selected one, so the
    // selected tab opens into the working surface below it, as an editor's
    // active tab does.
    if !selected {
        props.tokens.insert("border-bottom".into(), t(CHROME_RULE));
    }
    // Grid order is row by row: the indicator over the label, and the rule
    // spanning both rows down the trailing edge.
    let mut rule_top = edge.clone();
    rule_top.key = Key::new("edge-top");
    let mut node = ViewNode::new(NodeKind::Grid, key)
        .with_props(props)
        .with_children(vec![mark, rule_top, body, edge])
        .with_constraints(Constraints {
            vertical: AxisConstraint {
                min: Some(DOCUMENT_TAB_HEIGHT),
                max: Some(DOCUMENT_TAB_HEIGHT),
                priority: 0,
            },
            ..Constraints::default()
        })
        .interactive(
            Role::Tab,
            label,
            &[Interaction::Focus, Interaction::Click, Interaction::Hover],
        )
        .with_behaviour(Behaviour {
            intent: Intent::Select,
            phase: Phase::OnRelease,
        })
        .owning_its_text();
    node.semantics.selected = selected;
    // The indicator owns the top edge, so focus takes the bottom one, as on
    // a contained tab.
    node.semantics.focus_figure = FocusFigure::BarInside;
    // A pressed or dragged tab shows only its selection marks; the bar
    // appears when a key moves focus here. The reference editors draw no
    // focus mark on a clicked tab (operator decision 2026-12-11).
    node.semantics.focus_quiet_on_press = true;
    node
}

/// The diameter of a document tab's unsaved mark.
pub const DIRTY_MARK: f32 = 8.0;

/// [`document_tab`] for a document with unsaved edits (spec 006 FR-018): a
/// filled round dot after the label, in the label's ink, as the reference
/// editors draw it where the close mark sits. The dot is a shape, so it
/// reads without colour; the accessible name says "unsaved" too.
pub fn document_tab_dirty(
    key: impl Into<Key>,
    label: impl Into<String>,
    selected: bool,
) -> ViewNode {
    let label = label.into();
    let mut node = document_tab(key, label.clone(), selected);
    let ink = if selected { TEXT_PRIMARY } else { TEXT_FAINT };
    let dot = super::swatch(
        "dirty",
        DIRTY_MARK,
        DIRTY_MARK,
        Some(ink),
        None,
        Some(crate::token::corner_for(
            crate::token::CornerRole::Pill,
            DIRTY_MARK,
        )),
    );
    if let Some(body) = node
        .children
        .iter_mut()
        .find(|child| child.key.as_str() == "body")
    {
        let body = std::sync::Arc::make_mut(body);
        body.props.spacing = Some(t(SPACING_03));
        body.children.push(std::sync::Arc::new(dot));
    }
    node.semantics.label = Some(format!("{label}, unsaved"));
    node
}

/// The square a [`document_tab_closable`]'s trailing slot takes: a 16-unit
/// glyph with two on each side, the reference editors' tab close box.
pub const DOCUMENT_TAB_SLOT: f32 = 20.0;

/// The key of a [`document_tab_closable`]'s close control. A press on the
/// node keyed this, under a tab, asks to close that tab.
pub const DOCUMENT_TAB_CLOSE: &str = "close";

/// The key of a pinned tab's pin control. A press on the node keyed this,
/// under a tab, asks to unpin that tab.
pub const DOCUMENT_TAB_UNPIN: &str = "unpin";

/// What a document tab shows besides its label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentTabState {
    /// The tab is the current document.
    pub selected: bool,
    /// The document has unsaved edits.
    pub dirty: bool,
    /// The close control shows (the active tab, or the tab under the pointer).
    pub show_close: bool,
    /// The tab is a preview: its label is italic.
    pub preview: bool,
    /// The tab is pinned: it shows a pin where the close control sits.
    pub pinned: bool,
    /// A tab dragged over the strip lands on this side of this tab: a bar
    /// in the accent stands at that edge. [`None`] draws no bar.
    pub drop: Option<DropSide>,
}

/// The side of a tab a dragged tab lands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DropSide {
    /// Before the tab: the bar stands at its leading edge.
    Before,
    /// After the tab: the bar stands at its trailing edge.
    After,
}

/// The width of the bar that marks where a dragged tab lands.
pub const DOCUMENT_TAB_DROP_BAR: f32 = 2.0;

/// The width of the caps at both ends of the drop bar: an I-beam, so the
/// mark is a shape and not a coloured line alone.
pub const DOCUMENT_TAB_DROP_CAP: f32 = 6.0;

/// [`document_tab`] with the reference editors' trailing slot, which the
/// unsaved mark and the close control share. It is [`document_tab_marked`]
/// with no preview and no pin.
///
/// The slot is [`DOCUMENT_TAB_SLOT`] square and always there, so a tab does
/// not change width when what it holds changes. It holds, first match wins:
///
/// 1. `show_close`: the close control, keyed [`DOCUMENT_TAB_CLOSE`], a
///    `Close` glyph in `icon-secondary` with `chrome.hover` under the
///    pointer. It is a button for the pointer only (click and hover, no
///    focus), so the strip's Tab order is one stop per tab, as before.
/// 2. `dirty`: [`document_tab_dirty`]'s round dot, in the label's ink.
/// 3. nothing.
///
/// The caller decides `show_close` (an editor shows it on the active tab
/// and on the tab under the pointer), because hover is the host's to
/// follow. A dirty tab's accessible name ends ", unsaved" whatever the slot
/// shows, so the state is never the dot alone. The tab takes the secondary
/// press, for a tab menu, and the hover, for the close control.
pub fn document_tab_closable(
    key: impl Into<Key>,
    label: impl Into<String>,
    selected: bool,
    dirty: bool,
    show_close: bool,
) -> ViewNode {
    document_tab_marked(
        key,
        label,
        DocumentTabState {
            selected,
            dirty,
            show_close,
            preview: false,
            pinned: false,
            drop: None,
        },
    )
}

/// A pointer-only glyph button in the trailing slot: `glyph` in
/// `icon-secondary`, `chrome.hover` under the pointer, a press on release.
fn slot_button(key: &str, mark: IconMark, name: String) -> ViewNode {
    let glyph = icon_toned("glyph", mark, IconTone::Secondary);
    let mut button = stack(key, Axis::Horizontal, None, vec![glyph]);
    button.props.align = Some(Align::Center);
    button.props.justify = Some(crate::tree::Justify::Center);
    button
        .props
        .tokens
        .insert("background@hover".into(), t(CHROME_HOVER));
    button
        .interactive(
            Role::Button,
            name,
            &[Interaction::Click, Interaction::Hover],
        )
        .with_behaviour(Behaviour {
            intent: Intent::Activate,
            phase: Phase::OnRelease,
        })
}

/// [`document_tab_closable`] with a preview and a pinned state.
///
/// The trailing slot holds, first match wins:
///
/// 1. pinned, dirty and not `show_close`: the round dot.
/// 2. pinned: a `Pin` glyph, a pointer-only button keyed
///    [`DOCUMENT_TAB_UNPIN`] labelled "Unpin {label}". A press on it asks to
///    unpin.
/// 3. `show_close`: the close control, keyed [`DOCUMENT_TAB_CLOSE`].
/// 4. dirty: the round dot.
/// 5. nothing.
///
/// A preview tab's label is one italic run, so the state is a shape, not a
/// colour. The accessible name takes the suffixes ", pinned", ", preview"
/// and ", unsaved", in that order, for the states that hold.
pub fn document_tab_marked(
    key: impl Into<Key>,
    label: impl Into<String>,
    state: DocumentTabState,
) -> ViewNode {
    let DocumentTabState {
        selected,
        dirty,
        show_close,
        preview,
        pinned,
        drop,
    } = state;
    let label = label.into();
    let mut node = document_tab(key, label.clone(), selected);
    let ink = if selected { TEXT_PRIMARY } else { TEXT_FAINT };
    let dot = || {
        let dot = super::swatch(
            "dirty",
            DIRTY_MARK,
            DIRTY_MARK,
            Some(ink),
            None,
            Some(crate::token::corner_for(
                crate::token::CornerRole::Pill,
                DIRTY_MARK,
            )),
        );
        let mut slot = stack("slot-mark", Axis::Horizontal, None, vec![dot]);
        slot.props.align = Some(Align::Center);
        slot.props.justify = Some(crate::tree::Justify::Center);
        slot
    };
    let held = if pinned && dirty && !show_close {
        dot()
    } else if pinned {
        slot_button(DOCUMENT_TAB_UNPIN, IconMark::Pin, format!("Unpin {label}"))
    } else if show_close {
        slot_button(
            DOCUMENT_TAB_CLOSE,
            IconMark::Close,
            format!("Close {label}"),
        )
    } else if dirty {
        dot()
    } else {
        stack("slot-empty", Axis::Horizontal, None, vec![])
    };
    let held = held.with_constraints(Constraints {
        horizontal: AxisConstraint {
            min: Some(DOCUMENT_TAB_SLOT),
            max: Some(DOCUMENT_TAB_SLOT),
            priority: 0,
        },
        vertical: AxisConstraint {
            min: Some(DOCUMENT_TAB_SLOT),
            max: Some(DOCUMENT_TAB_SLOT),
            priority: 0,
        },
    });
    if let Some(body) = node
        .children
        .iter_mut()
        .find(|child| child.key.as_str() == "body")
    {
        let body = std::sync::Arc::make_mut(body);
        body.props.spacing = Some(t(SPACING_01));
        // The slot carries its own inset, so the trailing pad halves.
        body.props.padding = Some(crate::tree::InsetRefs {
            left: Some(t(SPACING_03)),
            right: Some(t(SPACING_01)),
            top: Some(t(SPACING_01)),
            bottom: Some(t(SPACING_01)),
        });
        if preview
            && let Some(text) = body
                .children
                .iter_mut()
                .find(|child| child.key.as_str() == "label")
        {
            std::sync::Arc::make_mut(text).props.runs = vec![crate::tree::TextRun {
                len: label.len(),
                italic: true,
                ..crate::tree::TextRun::default()
            }];
        }
        body.children.push(std::sync::Arc::new(held));
        if let Some(side) = drop {
            let bar = std::sync::Arc::new(drop_bar());
            match side {
                DropSide::Before => body.children.insert(0, bar),
                DropSide::After => body.children.push(bar),
            }
        }
    }
    let mut name = label;
    for (on, suffix) in [
        (pinned, ", pinned"),
        (preview, ", preview"),
        (dirty, ", unsaved"),
    ] {
        if on {
            name.push_str(suffix);
        }
    }
    if pinned || preview || dirty {
        node.semantics.label = Some(name);
    }
    // The tab takes the secondary press too, so an editor can open a tab
    // menu on it, and the hover, so it can show the close control under the
    // pointer; a node that does not declare an interaction is unreachable
    // by it. The middle press routes as a click already.
    for wanted in [Interaction::SecondaryClick, Interaction::Hover] {
        if !node.interactions.contains(&wanted) {
            node.interactions.push(wanted);
        }
    }
    node
}

/// [`document_tab_bar`] with a run of actions at the strip's trailing end:
/// the reference editors' editor actions (open preview, split, more).
///
/// The tabs scroll in the leading track and the actions sit outside the
/// scroll, centred on the strip's midline in a fitted trailing track, so a
/// strip full of tabs never pushes them off. The hairline under the strip
/// runs under the actions too. With no actions this is [`document_tab_bar`].
pub fn document_tab_bar_with(
    key: impl Into<Key>,
    tabs: Vec<ViewNode>,
    actions: Vec<ViewNode>,
) -> ViewNode {
    let mut bar = document_tab_bar(key, tabs);
    if actions.is_empty() {
        return bar;
    }
    let viewport = std::mem::take(&mut bar.children);
    let mut cluster = stack("actions", Axis::Horizontal, None, actions);
    cluster.props.align = Some(Align::Center);
    cluster.props.padding = Some(pad(SPACING_01, SPACING_01));
    let mut grid = ViewNode::new(NodeKind::Grid, "strip").with_props(Props {
        columns: vec![TrackSize::Weight { weight: 1.0 }, TrackSize::FitContent],
        // As tall as the tabs: a weighted row would take every unit the
        // tile offers and push the document below half the tile.
        rows: vec![TrackSize::FitContent],
        align: Some(Align::Stretch),
        ..Props::default()
    });
    grid.children = viewport;
    grid.children.push(std::sync::Arc::new(cluster));
    bar.children = vec![std::sync::Arc::new(grid)];
    bar
}

/// [`document_tab_bar_with`] while a dragged tab is over it: the strip takes
/// a soft fill (`chrome.hover`), as the reference editors light the group a
/// tab would drop into. The tab it lands beside carries the I-beam bar
/// ([`DocumentTabState::drop`]), so the target is a fill and a shape, never
/// a hue alone.
pub fn document_tab_bar_target(
    key: impl Into<Key>,
    tabs: Vec<ViewNode>,
    actions: Vec<ViewNode>,
) -> ViewNode {
    // The tabs at rest take the fill too, so the whole strip reads as the
    // target; the selected tab keeps its own (`background@selected`).
    let tabs = tabs
        .into_iter()
        .map(|mut tab| {
            if tab.props.tokens.contains_key("background") {
                tab.props
                    .tokens
                    .insert("background".into(), t(CHROME_HOVER));
            }
            tab
        })
        .collect();
    let mut bar = document_tab_bar_with(key, tabs, actions);
    bar.props
        .tokens
        .insert("background".into(), t(CHROME_HOVER));
    bar
}

/// The I-beam that marks where a dragged tab lands: a stem
/// [`DOCUMENT_TAB_DROP_BAR`] wide with a cap [`DOCUMENT_TAB_DROP_CAP`] wide
/// at each end, all in the accent.
fn drop_bar() -> ViewNode {
    let cap = |key: &str| {
        super::swatch(
            key,
            DOCUMENT_TAB_DROP_CAP,
            DOCUMENT_TAB_DROP_BAR,
            Some(ACCENT_PRIMARY),
            None,
            None,
        )
    };
    let stem = super::swatch(
        "stem",
        DOCUMENT_TAB_DROP_BAR,
        DOCUMENT_TAB_SLOT - 2.0 * DOCUMENT_TAB_DROP_BAR,
        Some(ACCENT_PRIMARY),
        None,
        None,
    );
    let mut bar = stack(
        "drop",
        Axis::Vertical,
        None,
        vec![cap("cap-top"), stem, cap("cap-bottom")],
    );
    bar.props.align = Some(Align::Center);
    bar.constraints.horizontal.min = Some(DOCUMENT_TAB_DROP_CAP);
    bar.constraints.horizontal.max = Some(DOCUMENT_TAB_DROP_CAP);
    bar
}

/// The width of a [`chrome_icon_tab`]: a 16-unit glyph with eight on each
/// side, the reference editors' side bar view switcher pitch.
pub const CHROME_ICON_TAB_WIDTH: f32 = 32.0;

/// One glyph tab of a workbench's view switcher (Explorer, Search, Source
/// control at the top of a side bar). `label` is the accessible name.
///
/// [`DOCUMENT_TAB_HEIGHT`] tall, so a switcher row lines up with the
/// document strip beside it. At rest the glyph is `icon-secondary` on the
/// frame; selected it is `icon-primary` on `chrome.selected` with a
/// two-unit accent bar on the bottom edge. The bar is the shape channel,
/// the fill and the brighter glyph are lightness: none of the three is a
/// hue alone.
pub fn chrome_icon_tab(
    key: impl Into<Key>,
    mark: IconMark,
    label: impl Into<String>,
    selected: bool,
) -> ViewNode {
    let key = key.into();
    let label = label.into();
    let glyph = icon_toned(
        "glyph",
        mark,
        if selected {
            IconTone::Primary
        } else {
            IconTone::Secondary
        },
    );
    let mut body = stack("body", Axis::Horizontal, None, vec![glyph]);
    body.props.align = Some(Align::Center);
    body.props.justify = Some(crate::tree::Justify::Center);
    let mark = indicator_bar(
        Axis::Horizontal,
        LINE_INDICATOR,
        selected.then_some(ACCENT_PRIMARY),
    );
    let mut props = Props {
        columns: vec![TrackSize::Weight { weight: 1.0 }],
        rows: vec![
            TrackSize::Weight { weight: 1.0 },
            TrackSize::Fixed {
                value: LINE_INDICATOR,
            },
        ],
        align: Some(Align::Stretch),
        ..Props::default()
    };
    props.tokens.insert("background".into(), t(CHROME_SIDE));
    props
        .tokens
        .insert("background@hover".into(), t(CHROME_HOVER));
    props
        .tokens
        .insert("background@selected".into(), t(CHROME_SELECTED));
    props
        .tokens
        .insert("background@selected-hover".into(), t(CHROME_SELECTED));
    let fixed = |px: f32| AxisConstraint {
        min: Some(px),
        max: Some(px),
        priority: 0,
    };
    let mut node = ViewNode::new(NodeKind::Grid, key)
        .with_props(props)
        .with_children(vec![body, mark])
        .with_constraints(Constraints {
            horizontal: fixed(CHROME_ICON_TAB_WIDTH),
            vertical: fixed(DOCUMENT_TAB_HEIGHT),
        })
        .interactive(
            Role::Tab,
            label,
            &[Interaction::Focus, Interaction::Click, Interaction::Hover],
        )
        .with_behaviour(Behaviour {
            intent: Intent::Select,
            phase: Phase::OnRelease,
        });
    node.semantics.selected = selected;
    // The bar owns the bottom edge: the focus figure takes the sides.
    node.semantics.focus_figure = FocusFigure::Sides;
    node
}

/// A workbench's view switcher row: flush [`chrome_icon_tab`]s on the
/// frame, `Role::TabList`.
pub fn chrome_icon_tab_bar(key: impl Into<Key>, tabs: Vec<ViewNode>) -> ViewNode {
    tab_list(key, Axis::Horizontal, None, Some(CHROME_SIDE), tabs)
}

/// A workbench's document strip: flush [`document_tab`]s on the frame's
/// `chrome.side`, `Role::TabList`, scrolling when they overflow as a
/// contained strip does.
pub fn document_tab_bar(key: impl Into<Key>, tabs: Vec<ViewNode>) -> ViewNode {
    let mut bar = tab_list(key, Axis::Horizontal, None, Some(CHROME_SIDE), tabs);
    // The hairline runs on past the last tab to the strip's end; the
    // selected tab paints its own fill over it.
    bar.props
        .tokens
        .insert("border-bottom".into(), t(CHROME_RULE));
    bar
}

fn tab_list(
    key: impl Into<Key>,
    axis: Axis,
    spacing: Option<&str>,
    fill: Option<&str>,
    tabs: Vec<ViewNode>,
) -> ViewNode {
    let row = stack("row", axis, spacing, tabs);
    let content = match axis {
        // Carbon's scrollable state (slice-e.md, Tabs anatomy item D): see
        // `scrollable_row`'s own doc for the mechanism.
        Axis::Horizontal => scrollable_row(row),
        // Vertical tabs overflow on the other axis and are not this fix's
        // scope (`.agents/notes/proposed/bug-fix/2026-09-03-tab-strip-
        // compresses-tabs-below-their-labels.md`, Risks: "Vertical tabs
        // scroll on the other axis ... Doing only the horizontal case
        // leaves `vertical_tab_bar` with the same defect."). Left exactly
        // as it was before this fix.
        Axis::Vertical => row,
    };
    let mut node = ViewNode::new(NodeKind::Stack, key)
        .with_props(Props {
            axis: Some(axis),
            ..Props::default()
        })
        .child(content);
    if let Some(name) = fill {
        node.props.tokens.insert("background".into(), t(name));
    }
    node.semantics = Semantics {
        role: Some(Role::TabList),
        ..Semantics::default()
    };
    node
}

/// Carbon's scrollable state for a Line/Contained strip (slice-e.md, Tabs
/// anatomy item D): a real fix for the defect this module used to carry,
/// where `TrackSize::FitContent` on a tab's own column was a *preference*
/// the surrounding `Stack` could squeeze, not a floor
/// (`.agents/notes/proposed/bug-fix/2026-09-03-tab-strip-compresses-tabs-
/// below-their-labels.md`).
///
/// [`crate::layout::scroll::measure`] and `::place` always probe their
/// child with `Proposal::Unbounded` on the scrolling axis (that module's
/// own doc: "the scrolling axis always probes the content's maximum useful
/// extent, regardless of what this container was itself offered"), so
/// nothing downstream of this wrapper ever negotiates `row`'s width down to
/// what the strip has left — every tab answers its own natural
/// `FitContent` width, unconditionally. What does not fit is clipped by
/// the `Scroll`'s own placed rect (never placed outside it — `layout::
/// scroll::place`'s child is offset and clipped, not shrunk) and reachable
/// by the mouse wheel (`Host::apply_scroll`) or by Tab stepping past the
/// visible set (`FocusTree::reachable`, `Host::step_focus`) — both wired
/// by f5fd4a4, of which this is the first component-layer caller.
///
/// This is a different mechanism than the Agent Note's literal proposal
/// (a per-tab `Constraints` floor): that shape cannot work here because no
/// tab's natural width is knowable at tree-construction time — it depends
/// on font metrics `layout::measure` only has mid-pass. Wrapping in
/// `Scroll` gets the same floor as an emergent property of an `Unbounded`
/// proposal instead, and gets the "never placed outside its parent" half
/// of the Note's proposal for free from the same wrapper, since clipping
/// (not squeezing) is what a `Scroll` does to overflow by construction.
///
/// `Interaction::Scroll` is declared explicitly: a `Scroll` node gets no
/// interactions merely from its `NodeKind` (`ViewNode::new` always starts
/// `interactions: Vec::new()`), and without it `input::hit_test` finds no
/// placement at the pointer that accepts a wheel event — the same gap
/// `gallery/catalog.rs`'s `index`/`main-scroll` nodes already comment on.
///
/// An overflowing strip shows Carbon's overflow nav
/// ([`crate::tree::ScrollIndicators::Buttons`]): a chevron button at each
/// end with tabs past it, and no thumb, which sat on the selected tab's
/// underline and gave no sign that a clipped label had more past it.
fn scrollable_row(row: ViewNode) -> ViewNode {
    ViewNode::new(NodeKind::Scroll, "viewport")
        .with_props(Props {
            axis: Some(Axis::Horizontal),
            indicators: Some(crate::tree::ScrollIndicators::Buttons),
            ..Props::default()
        })
        .child(row)
        .interactive(Role::Scroll, "Tab strip", &[Interaction::Scroll])
}

/// Selected (or Line-unselected) indicator. An empty stack, not a spacer:
/// a spacer answers Unbounded with 65535 and would blow a `FitContent`
/// column to viewport-width. An empty stack measures zero and Stretch
/// fills the cell, so the bar is as wide as the label and as thick as
/// `thickness`.
pub(super) fn indicator_bar(along: Axis, thickness: f32, fill: Option<&str>) -> ViewNode {
    let mut node = stack("indicator", along, None, vec![]);
    if let Some(name) = fill {
        node.props.tokens.insert("background".into(), t(name));
    }
    match along {
        Axis::Horizontal => {
            node.constraints.vertical = AxisConstraint {
                min: Some(thickness),
                max: Some(thickness),
                priority: 0,
            };
        }
        Axis::Vertical => {
            node.constraints.horizontal = AxisConstraint {
                min: Some(thickness),
                max: Some(thickness),
                priority: 0,
            };
        }
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot_of(tab: &ViewNode) -> &ViewNode {
        let body = tab
            .children
            .iter()
            .find(|c| c.key.as_str() == "body")
            .expect("a body");
        body.children.last().expect("the slot")
    }

    /// The slot is one square whatever it holds, and holds the close control
    /// first, the dot second, nothing third.
    #[test]
    fn the_close_control_and_the_dirty_dot_share_one_square_slot() {
        use super::{DOCUMENT_TAB_CLOSE, DOCUMENT_TAB_SLOT, document_tab_closable};
        let close = document_tab_closable("t", "a.rs", true, true, true);
        let dot = document_tab_closable("t", "a.rs", false, true, false);
        let none = document_tab_closable("t", "a.rs", false, false, false);
        assert!(
            none.interactions
                .contains(&crate::tree::Interaction::SecondaryClick),
            "a tab takes the secondary press, for its menu"
        );
        assert!(
            none.interactions.contains(&crate::tree::Interaction::Hover),
            "and the hover, for its close control"
        );
        assert_eq!(slot_of(&close).key.as_str(), DOCUMENT_TAB_CLOSE);
        assert_eq!(
            slot_of(&close).semantics.role,
            Some(crate::tree::Role::Button)
        );
        assert!(
            !slot_of(&close)
                .interactions
                .contains(&crate::tree::Interaction::Focus),
            "the close control is not a Tab stop"
        );
        assert_eq!(slot_of(&dot).key.as_str(), "slot-mark");
        assert_eq!(slot_of(&none).key.as_str(), "slot-empty");
        for tab in [&close, &dot, &none] {
            let slot = slot_of(tab);
            assert_eq!(slot.constraints.horizontal.min, Some(DOCUMENT_TAB_SLOT));
            assert_eq!(slot.constraints.horizontal.max, Some(DOCUMENT_TAB_SLOT));
        }
        assert_eq!(close.semantics.label.as_deref(), Some("a.rs, unsaved"));
        assert_eq!(none.semantics.label.as_deref(), Some("a.rs"));
    }

    fn marked(state: super::DocumentTabState) -> ViewNode {
        super::document_tab_marked("t", "a.rs", state)
    }

    /// The trailing slot: first match wins, and it is one square slot always.
    #[test]
    fn the_marked_tab_slot_follows_its_precedence() {
        use super::{DOCUMENT_TAB_CLOSE, DOCUMENT_TAB_SLOT, DOCUMENT_TAB_UNPIN, DocumentTabState};
        let s = |pinned, dirty, show_close| DocumentTabState {
            pinned,
            dirty,
            show_close,
            ..DocumentTabState::default()
        };
        let cases = [
            (s(true, true, false), "slot-mark"),
            (s(true, true, true), DOCUMENT_TAB_UNPIN),
            (s(true, false, false), DOCUMENT_TAB_UNPIN),
            (s(true, false, true), DOCUMENT_TAB_UNPIN),
            (s(false, true, true), DOCUMENT_TAB_CLOSE),
            (s(false, false, true), DOCUMENT_TAB_CLOSE),
            (s(false, true, false), "slot-mark"),
            (s(false, false, false), "slot-empty"),
        ];
        for (state, key) in cases {
            let tab = marked(state);
            let slot = slot_of(&tab);
            assert_eq!(slot.key.as_str(), key, "{state:?}");
            assert_eq!(slot.constraints.horizontal.min, Some(DOCUMENT_TAB_SLOT));
            assert_eq!(slot.constraints.vertical.max, Some(DOCUMENT_TAB_SLOT));
        }
        let tab = marked(s(true, false, false));
        let pin = slot_of(&tab);
        assert_eq!(pin.semantics.role, Some(crate::tree::Role::Button));
        assert_eq!(pin.semantics.label.as_deref(), Some("Unpin a.rs"));
        assert!(pin.interactions.contains(&crate::tree::Interaction::Click));
        assert!(pin.interactions.contains(&crate::tree::Interaction::Hover));
        assert!(!pin.interactions.contains(&crate::tree::Interaction::Focus));
        let want = icon_toned("glyph", IconMark::Pin, IconTone::Secondary);
        assert_eq!(
            pin.children[0].props.canvas, want.props.canvas,
            "the pin control wears the Pin glyph"
        );
    }

    /// A preview label is one italic run over the whole label.
    #[test]
    fn a_preview_tab_sets_its_label_in_one_italic_run() {
        let label_of = |tab: &ViewNode| {
            let body = tab.children.iter().find(|c| c.key.as_str() == "body");
            body.and_then(|b| b.children.iter().find(|c| c.key.as_str() == "label"))
                .expect("a label")
                .clone()
        };
        let preview = marked(super::DocumentTabState {
            preview: true,
            ..Default::default()
        });
        let runs = &label_of(&preview).props.runs;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].len, "a.rs".len());
        assert!(runs[0].italic);
        assert!(label_of(&marked(Default::default())).props.runs.is_empty());
    }

    /// A drop side puts the accent bar at that edge of the body.
    #[test]
    fn a_drop_side_puts_the_bar_at_that_edge() {
        let keys = |drop| {
            let tab = marked(super::DocumentTabState {
                drop,
                ..Default::default()
            });
            let body = tab
                .children
                .iter()
                .find(|c| c.key.as_str() == "body")
                .expect("a body")
                .clone();
            body.children
                .iter()
                .map(|c| c.key.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        let tab = marked(super::DocumentTabState {
            drop: Some(super::DropSide::After),
            ..Default::default()
        });
        let bar = named(&tab, "drop");
        let parts: Vec<&str> = bar.children.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(parts, ["cap-top", "stem", "cap-bottom"], "an I-beam");
        assert_eq!(
            bar.constraints.horizontal.min,
            Some(super::DOCUMENT_TAB_DROP_CAP)
        );
        let before = keys(Some(super::DropSide::Before));
        assert_eq!(before.first().map(String::as_str), Some("drop"));
        let after = keys(Some(super::DropSide::After));
        assert_eq!(after.last().map(String::as_str), Some("drop"));
        assert!(!keys(None).iter().any(|k| k == "drop"));
    }

    /// A target strip and its resting tabs take the soft fill; the selected
    /// tab keeps its own.
    #[test]
    fn a_target_strip_takes_the_soft_fill() {
        let tabs = || {
            vec![
                marked(super::DocumentTabState {
                    selected: true,
                    ..Default::default()
                }),
                marked(Default::default()),
            ]
        };
        let target = super::document_tab_bar_target("bar", tabs(), vec![]);
        let plain = super::document_tab_bar_with("bar", tabs(), vec![]);
        let fill = |node: &ViewNode| node.props.tokens.get("background").cloned();
        assert_eq!(fill(&target), Some(t(CHROME_HOVER)));
        assert_ne!(fill(&plain), fill(&target));
        let row = named(&target, "row");
        for tab in &row.children {
            assert_eq!(fill(tab), Some(t(CHROME_HOVER)));
            assert_eq!(
                tab.props.tokens.get("background@selected").cloned(),
                Some(t(CHROME_GROUND))
            );
        }
    }

    /// The name takes ", pinned", ", preview", ", unsaved", in that order.
    #[test]
    fn the_marked_tab_name_carries_its_states_in_order() {
        let name = |pinned, preview, dirty| {
            marked(super::DocumentTabState {
                pinned,
                preview,
                dirty,
                ..Default::default()
            })
            .semantics
            .label
        };
        assert_eq!(name(false, false, false).as_deref(), Some("a.rs"));
        assert_eq!(name(true, false, false).as_deref(), Some("a.rs, pinned"));
        assert_eq!(name(false, true, false).as_deref(), Some("a.rs, preview"));
        assert_eq!(name(false, false, true).as_deref(), Some("a.rs, unsaved"));
        assert_eq!(
            name(true, true, true).as_deref(),
            Some("a.rs, pinned, preview, unsaved")
        );
    }

    /// The actions sit in a fitted track beside the scrolling tabs.
    #[test]
    fn a_tab_bar_with_actions_keeps_them_outside_the_scroll() {
        use super::{document_tab_bar, document_tab_bar_with};
        let action = super::stack("act", crate::geom::Axis::Horizontal, None, vec![]);
        let bar = document_tab_bar_with("bar", vec![], vec![action]);
        let strip = &bar.children[0];
        assert_eq!(strip.key.as_str(), "strip");
        assert_eq!(strip.children.len(), 2);
        assert_eq!(strip.children[0].kind, crate::tree::NodeKind::Scroll);
        assert_eq!(strip.children[1].key.as_str(), "actions");
        assert_eq!(
            document_tab_bar_with("bar", vec![], vec![]),
            document_tab_bar("bar", vec![]),
            "no actions is the plain bar"
        );
        // The strip is as tall as the plain bar in a tall tile: the actions
        // never grow it.
        let tabs = || vec![super::document_tab("t", "main.rs", true)];
        let act = || {
            vec![super::stack(
                "act",
                crate::geom::Axis::Horizontal,
                None,
                vec![],
            )]
        };
        let height = |node: ViewNode| {
            petrify_lone_at(node, Size { w: 600.0, h: 400.0 })
                .placements
                .iter()
                .find(|p| p.id.ends_with("/bar"))
                .map(|p| p.rect.h)
                .expect("the bar is placed")
        };
        let plain = height(document_tab_bar("bar", tabs()));
        let with = height(document_tab_bar_with("bar", tabs(), act()));
        assert!(
            (plain - with).abs() < 0.5,
            "plain {plain}, with actions {with}"
        );
        assert!(with < 60.0, "{with}");
    }

    use crate::component::tests::{assert_fits_parent, petrify_lone_at};
    use crate::frame::PetrifiedFrame;
    use crate::geom::Size;

    use crate::token::{ColorValue, Theme, TokenName, TokenValue};
    use crate::tree::NodeKind;

    fn named<'a>(node: &'a ViewNode, key: &str) -> &'a ViewNode {
        fn walk<'a>(node: &'a ViewNode, key: &str) -> Option<&'a ViewNode> {
            if node.key.as_str() == key {
                return Some(node);
            }
            node.children.iter().find_map(|child| walk(child, key))
        }
        walk(node, key).unwrap_or_else(|| panic!("no descendant keyed `{key}`"))
    }

    fn child_keys(node: &ViewNode) -> Vec<&str> {
        node.children.iter().map(|c| c.key.as_str()).collect()
    }

    /// The shared [`petrify_lone_at`] at the strip viewport
    /// [`scrollable_row`]'s own fix needs to control — 400×200, so a strip
    /// narrower than its tabs clips rather than compresses them.
    fn petrify_lone(child: ViewNode) -> crate::frame::PetrifiedFrame {
        petrify_lone_at(child, Size { w: 400.0, h: 200.0 })
    }

    /// A document tab is the workbench's 35, joins the working surface
    /// when selected, and marks the selection with a top bar as well as the
    /// fill.
    #[test]
    fn a_dirty_document_tab_carries_a_round_mark_and_says_unsaved() {
        let tab = document_tab_dirty("a", "lib.rs", true);
        let body = tab
            .children
            .iter()
            .find(|c| c.key.as_str() == "body")
            .expect("body");
        let dot = body
            .children
            .iter()
            .find(|c| c.key.as_str() == "dirty")
            .expect("the dot");
        assert_eq!(dot.constraints.horizontal.min, Some(DIRTY_MARK));
        assert_eq!(tab.semantics.label.as_deref(), Some("lib.rs, unsaved"));
        assert_eq!(tab.constraints.vertical.max, Some(DOCUMENT_TAB_HEIGHT));
    }

    #[test]
    fn a_document_tab_is_35_and_joins_the_ground_when_selected() {
        let on = document_tab("a", "field.rs", true);
        let off = document_tab("b", "lib.rs", false);
        for tab in [&on, &off] {
            assert_eq!(tab.constraints.vertical.min, Some(DOCUMENT_TAB_HEIGHT));
            assert_eq!(tab.constraints.vertical.max, Some(DOCUMENT_TAB_HEIGHT));
            assert_eq!(
                tab.props.tokens.get("background").map(|t| t.as_str()),
                Some(CHROME_SIDE)
            );
            assert_eq!(
                tab.props
                    .tokens
                    .get("background@selected")
                    .map(|t| t.as_str()),
                Some(CHROME_GROUND)
            );
        }
        assert!(on.semantics.selected && !off.semantics.selected);
        assert!(
            on.semantics.focus_quiet_on_press && off.semantics.focus_quiet_on_press,
            "a pressed document tab shows only its selection marks"
        );
        let bar = |tab: &ViewNode| {
            tab.children
                .iter()
                .find(|c| c.key.as_str() == "indicator")
                .and_then(|c| {
                    c.props
                        .tokens
                        .get("background")
                        .map(|t| t.as_str().to_owned())
                })
        };
        assert_eq!(bar(&on).as_deref(), Some(ACCENT_PRIMARY));
        assert_eq!(bar(&off), None);
        assert_eq!(
            on.props.tokens.get("border-bottom"),
            None,
            "the selected tab opens into the editor"
        );
        assert_eq!(
            off.props.tokens.get("border-bottom").map(|t| t.as_str()),
            Some(CHROME_RULE)
        );
        let strip = document_tab_bar("strip", vec![on, off]);
        assert_eq!(
            strip.props.tokens.get("background").map(|t| t.as_str()),
            Some(CHROME_SIDE)
        );
    }

    /// A switcher glyph is selected by fill, glyph ink and a bottom bar.
    #[test]
    fn a_chrome_icon_tab_marks_selection_with_a_bar() {
        let on = chrome_icon_tab("e", IconMark::Document, "Explorer", true);
        let off = chrome_icon_tab("s", IconMark::Search, "Search", false);
        assert_eq!(on.constraints.horizontal.max, Some(CHROME_ICON_TAB_WIDTH));
        assert_eq!(on.semantics.label.as_deref(), Some("Explorer"));
        assert!(on.semantics.selected && !off.semantics.selected);
        let has_bar = |tab: &ViewNode| {
            tab.children
                .iter()
                .any(|c| c.key.as_str() == "indicator" && c.props.tokens.contains_key("background"))
        };
        assert!(has_bar(&on) && !has_bar(&off));
    }

    #[test]
    fn tab_sets_role_tab_label_and_actions() {
        let node = tab("t", "Fibers", false);
        assert_eq!(node.semantics.role, Some(Role::Tab));
        assert_eq!(node.semantics.label.as_deref(), Some("Fibers"));
        assert!(node.interactions.contains(&Interaction::Focus));
        assert!(node.interactions.contains(&Interaction::Click));
        assert!(node.is_interactive());
    }

    #[test]
    fn tab_bar_sets_role_tablist_and_has_no_interactions() {
        let node = tab_bar("strip", vec![tab("a", "A", true), tab("b", "B", false)]);
        assert_eq!(node.semantics.role, Some(Role::TabList));
        assert!(node.interactions.is_empty());
        assert_eq!(node.kind, NodeKind::Stack);
        assert_eq!(node.props.axis, Some(Axis::Horizontal));
    }

    #[test]
    fn tab_declares_selected_in_semantics() {
        assert!(tab("t", "Fibers", true).semantics.selected);
        assert!(!tab("t", "Fibers", false).semantics.selected);
        assert!(contained_tab("t", "A", true).semantics.selected);
        assert!(!contained_tab("t", "A", false).semantics.selected);
        assert!(vertical_tab("t", "A", true).semantics.selected);
    }

    #[test]
    fn line_tab_height_is_size_md() {
        let node = tab("t", "Fibers", true);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(node.constraints.vertical.max, Some(SIZE_MD));
        assert_eq!(SIZE_MD, 40.0);

        let frame = petrify_lone(tab("t", "Fibers", true));
        let placed = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/root/t"))
            .expect("the tab is missing from the petrified frame");
        assert_eq!(placed.rect.h, SIZE_MD);
    }

    /// Spec 008 register rows #471–473: the tab-item height carries
    /// Carbon's md/lg/xl ladder — 40 / 48 / 64 — on the contained strip,
    /// the one variant whose Sizes entry names the `lg`–`xl` range (a line
    /// tab is documented at 40 alone, and the vertical strip pins 64 in
    /// its own right). Probing the tab node, not the strip around it.
    #[test]
    fn the_contained_strip_carries_the_documented_md_lg_and_xl_steps() {
        for (node, step) in [
            (contained_tab("t", "A", true), SIZE_MD),
            (contained_tab_lg("t", "A", true), SIZE_LG),
            (contained_tab_xl("t", "A", true), SIZE_XL),
        ] {
            assert_eq!(
                (node.constraints.vertical.min, node.constraints.vertical.max),
                (Some(step), Some(step)),
                "the tab is not pinned to {step}"
            );
        }
    }

    /// Why each variant's focus figure keeps off the edge its own selection
    /// indicator already owns, when the two are the same accent.
    ///
    /// The three land on three different edges, and each figure is picked to
    /// avoid it. **Line** pins its indicator to the tab's own bottom edge,
    /// which is exactly where a bar would hang and where a `BarInside`
    /// stripe would sit: two accent lines told apart only by width. Its left
    /// and right edges are free, so it brackets. **Vertical** pins its
    /// indicator to the *left*, so bracketing would collide there instead;
    /// it also stacks its tabs closer than the five units `BarUnder` needs,
    /// so it takes the contained stripe on its free bottom edge.
    /// **Contained** pins its indicator to the *top* edge and its strip has
    /// the panel below it, so it takes the default bar — this test asserts
    /// that too, at the end.
    ///
    /// Carbon's answer, and the citation this file used to get wrong:
    /// `.cds--tabs__nav-link:focus` is `focus-outline('outline')`
    /// (`_tabs.scss:497-499`). `_tabs.scss:596` is `// Item Selected`, a
    /// different rule for a different meaning.
    ///
    /// The property that makes the two legible together is **not** that
    /// their colours differ; in the white and g10 themes `$focus` and
    /// `$border-interactive` are both `#0f62fe`. It is that the ring marks
    /// three edges the indicator does not. So that is what this measures:
    /// for each variant, the ring's four edges, minus whichever one the
    /// indicator shares, must be clear of the indicator entirely.
    ///
    /// # How this goes red
    ///
    /// Trim `FocusRing::border_edges` to the one edge an indicator sits on
    /// — which is what "focus is a bar under the tab" amounted to — and the
    /// count of clear edges drops below three.
    #[test]
    fn a_tabs_ring_marks_edges_its_indicator_does_not() {
        use crate::geom::Rect;
        use crate::token::FocusRing;

        let ring = FocusRing::STANDARD;
        for (label, node, held) in [
            ("line", tab("t", "Fibers", true), "bottom"),
            ("vertical", vertical_tab("t", "Fibers", true), "left"),
        ] {
            assert_eq!(
                node.semantics.focus_figure,
                match label {
                    "line" => FocusFigure::BarUnder,
                    _ => FocusFigure::BarInside,
                },
                "{label}: the focus figure must keep off the {held} edge, \
                 which this variant's selection indicator already owns"
            );
            let frame = petrify_lone(node);
            let find = |suffix: &str| -> Rect {
                frame
                    .placements
                    .iter()
                    .find(|p| p.id.ends_with(suffix))
                    .unwrap_or_else(|| panic!("{label}: no placement ending in {suffix}"))
                    .rect
            };
            let tab_rect = find("/root/t");
            let mark = find("/root/t/indicator");
            let edges = ring.border_edges(tab_rect);
            let names = ["top", "right", "bottom", "left"];
            let area = |r: Rect| r.w * r.h;

            // Exactly one band is swallowed by the indicator: the one on the
            // edge this variant pins it to. Corners belong to two bands, so
            // the side bands do clip the indicator's ends — that is a few
            // square units out of a full-height band, not a covered band,
            // and the distinction is the whole point.
            let swallowed: Vec<&str> = names
                .iter()
                .zip(edges)
                .filter(|(_, edge)| area(edge.intersect(mark)) >= area(*edge))
                .map(|(name, _)| *name)
                .collect();
            assert_eq!(
                swallowed,
                vec![held],
                "{label}: the indicator {mark:?} swallows {swallowed:?} of \
                 the ring on {tab_rect:?}. One band may coincide with the \
                 selection mark; the rest are what focus has left to show."
            );

            // And each of the other three keeps pixels the indicator can
            // never paint, which is what tells the two marks apart on a tab
            // that is selected *and* focused. `$focus` and
            // `$border-interactive` are the same colour in the light themes,
            // so shape is the only channel carrying this, per FR-015.
            for (name, edge) in names.iter().zip(edges) {
                if *name == held {
                    continue;
                }
                assert!(
                    area(edge) > 0.0,
                    "{label}: the ring's {name} band is degenerate \
                     ({edge:?}), so the ring is not closed"
                );
                let own = area(edge) - area(edge.intersect(mark));
                assert!(
                    own > 0.0,
                    "{label}: the ring's {name} band {edge:?} is entirely \
                     inside the indicator {mark:?}, so focus paints nothing \
                     selection does not already paint"
                );
            }
        }

        // Contained is the variant that does *not* need the ring. Its
        // indicator is on the top edge, so the bottom edge is free, and the
        // operator's rule then applies: a bar unless a bar will not fit. The
        // strip heads its panel flush, so the bar sits inside the tab's own
        // bottom edge rather than hanging into the panel.
        let contained = contained_tab("t", "Fibers", true);
        assert_eq!(
            contained.semantics.focus_figure,
            FocusFigure::BarInside,
            "a contained tab heads its panel flush, so a bar under it lands \
             on the panel's first row"
        );
        let frame = petrify_lone(contained);
        let rect = |suffix: &str| -> Rect {
            frame
                .placements
                .iter()
                .find(|p| p.id.ends_with(suffix))
                .unwrap_or_else(|| panic!("contained: no placement ending in {suffix}"))
                .rect
        };
        let tab_rect = rect("/root/t");
        let bar = ring.bar_inside(tab_rect);
        let mark = rect("/root/t/indicator");
        assert_eq!(
            bar.intersect(mark).w * bar.intersect(mark).h,
            0.0,
            "the bar {bar:?} touches the contained indicator {mark:?}, which \
             is the two-lines defect this variant was chosen to avoid"
        );
        assert!(
            bar.y >= tab_rect.y && bar.y + bar.h <= tab_rect.y + tab_rect.h,
            "the bar {bar:?} leaves the tab {tab_rect:?}, so it paints on the \
             panel the strip heads"
        );
    }

    /// A selected and a resting contained tab set their labels on one
    /// line: the label rect starts at the same y in both. Selection changes
    /// the label's weight and the fill, never where the words sit.
    #[test]
    fn a_selected_contained_tab_label_shares_the_resting_label_line() {
        let label_y = |selected: bool| {
            let frame = petrify_lone(contained_tab("t", "Fibers", selected));
            let placed = frame
                .placements
                .iter()
                .find(|p| p.id.ends_with("/label"))
                .expect("a label");
            (placed.rect.y, placed.rect.h)
        };
        assert_eq!(label_y(true), label_y(false));
        // The test measurer ignores line height, so the real guard is the
        // two styles' own line heights, read off the theme: equal, or the
        // real shaper centres the two labels a unit apart.
        let line_height = |selected: bool| {
            let tab = contained_tab("t", "Fibers", selected);
            let style = named(&tab, "label").props.style.clone().expect("a style");
            match crate::token::dark().value(&style) {
                Some(crate::token::TokenValue::Typography(value)) => value.line_height,
                other => panic!("{style:?} is not typography: {other:?}"),
            }
        };
        assert_eq!(line_height(true), line_height(false));
    }

    #[test]
    fn selected_tab_has_an_indicator_child() {
        let selected = tab("t", "Fibers", true);
        let mark = named(&selected, "indicator");
        assert_eq!(
            mark.props.tokens.get("background").map(|t| t.as_str()),
            Some(ACCENT_PRIMARY)
        );
        assert!(child_keys(&selected).contains(&"indicator"));
        assert!(child_keys(&contained_tab("c", "A", true)).contains(&"indicator"));
        assert!(child_keys(&vertical_tab("v", "A", true)).contains(&"indicator"));
    }

    #[test]
    fn line_tab_puts_the_indicator_under_the_label() {
        assert_eq!(child_keys(&tab("t", "A", true)), ["body", "indicator"]);
        assert_eq!(
            named(&tab("t", "A", true), "label")
                .props
                .style
                .as_ref()
                .map(|t| t.as_str()),
            Some(TYPOGRAPHY_HEADING_SM)
        );
        assert_eq!(
            named(&tab("t", "A", false), "label")
                .props
                .style
                .as_ref()
                .map(|t| t.as_str()),
            Some(TYPOGRAPHY_BODY_COMPACT)
        );
        assert_eq!(
            tab("t", "A", false)
                .props
                .tokens
                .get("background")
                .map(|t| t.as_str()),
            Some(SURFACE_BASE)
        );
    }

    /// Register row #466 (Carbon `--icon`): the glyph trails the label
    /// with Carbon's own 8px (`$spacing-03`) between them, and the tab
    /// keeps one control's semantics and interactions.
    #[test]
    fn tab_with_icon_trails_the_label_at_the_carbon_gap() {
        let node = tab_with_icon("t", "Overview", true, IconMark::ChevronDown);
        let body = named(&node, "body");
        assert_eq!(child_keys(body), ["label", "icon"]);
        assert_eq!(
            body.props.spacing.as_ref().map(|n| n.as_str()),
            Some(SPACING_03)
        );
        assert!(
            named(&node, "icon").props.canvas.is_some(),
            "the glyph draws"
        );
        assert_eq!(node.semantics.role, Some(Role::Tab));
        assert_eq!(node.semantics.label.as_deref(), Some("Overview"));
        assert!(node.interactions.contains(&Interaction::Focus));
        assert!(node.interactions.contains(&Interaction::Click));
        assert!(node.is_interactive(), "one control, not two");
    }

    /// Register row #467 (Carbon `--secondary-label`): the second line
    /// goes *under* the label at `label-01` — 12px Regular always
    /// (slice-e, MEASURED) — while the label keeps its 14px step.
    #[test]
    fn contained_tab_secondary_sits_under_the_label_at_label_01() {
        let node = contained_tab_with_secondary("t", "Importer", "In progress", true);
        let body = named(&node, "body");
        assert_eq!(body.props.axis, Some(Axis::Vertical));
        assert_eq!(child_keys(body), ["label", "secondary"]);
        assert_eq!(
            body.props.spacing.as_ref().map(|n| n.as_str()),
            Some(SPACING_01)
        );
        let sec = named(&node, "secondary");
        assert_eq!(sec.props.style, Some(t(TYPOGRAPHY_LABEL)));
        assert_eq!(
            sec.props.tokens.get("foreground").map(|v| v.as_str()),
            Some(TEXT_PRIMARY),
            "the secondary wears the label's ink"
        );
        assert_eq!(
            named(&node, "label").props.style,
            Some(t(TYPOGRAPHY_HEADING_SM)),
            "the selected label keeps its own 14px step"
        );
        assert_eq!(node.semantics.label.as_deref(), Some("Importer"));
    }

    /// The secondary label goes under the label as two full text lines —
    /// not two 2px slivers. Layout-level companion to the camera test:
    /// the frame record shows the crush before any pixels are involved.
    #[test]
    fn the_secondary_tab_places_two_full_height_text_lines() {
        let frame = petrify_lone_at(
            contained_tab_with_secondary("t", "Importer", "In progress", true),
            Size { w: 400.0, h: 200.0 },
        );
        let heights: Vec<(String, f32)> = frame
            .placements
            .iter()
            .filter(|p| p.id.ends_with("/body/label") || p.id.ends_with("/body/secondary"))
            .map(|p| (p.id.clone(), p.rect.h))
            .collect();
        assert!(
            heights.iter().all(|(_, h)| *h >= 12.0),
            "the text lines are crushed: {heights:?}"
        );
        // The item grew to its two lines instead of crushing them: 40 is
        // the floor, not the pin.
        let root = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/root/t"))
            .expect("the tab");
        assert!(
            root.rect.h > SIZE_MD,
            "the two-line item must grow past the md floor: {:?}",
            root.rect
        );
    }

    /// One modifier per tab, asserted — a tab claiming both would be two
    /// modifiers' worth of claim with one modifier's evidence (slice-e
    /// records `--icon` trailing the label and `--secondary-label` under
    /// it separately).
    #[test]
    #[should_panic(expected = "not both")]
    fn a_tab_carries_one_modifier_at_a_time() {
        tab_variant_full(
            "t",
            "A",
            Some("B".to_owned()),
            Some(IconMark::ChevronDown),
            false,
            Variant::Line,
            SIZE_MD,
        );
    }

    #[test]
    fn contained_tab_puts_the_indicator_on_top() {
        let node = contained_tab("t", "A", true);
        assert_eq!(child_keys(&node), ["indicator", "body"]);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(node.semantics.role, Some(Role::Tab));
        assert!(node.interactions.contains(&Interaction::Hover));
        let bar = contained_tab_bar("strip", vec![node]);
        assert_eq!(bar.semantics.role, Some(Role::TabList));
        assert!(bar.interactions.is_empty());
        assert_eq!(bar.props.axis, Some(Axis::Horizontal));
    }

    #[test]
    fn vertical_tab_bar_is_a_vertical_tablist() {
        let node = vertical_tab("t", "A", true);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_XL));
        assert_eq!(node.constraints.vertical.max, Some(SIZE_XL));
        assert_eq!(child_keys(&node), ["indicator", "body"]);
        assert_eq!(
            named(&node, "indicator").constraints.horizontal.min,
            Some(VERTICAL_INDICATOR)
        );
        let bar = vertical_tab_bar("strip", vec![node]);
        assert_eq!(bar.semantics.role, Some(Role::TabList));
        assert_eq!(bar.props.axis, Some(Axis::Vertical));
        assert!(bar.interactions.is_empty());
    }

    fn color(theme: &Theme, name: &str) -> ColorValue {
        match theme.value(&TokenName::new(name).unwrap()).unwrap() {
            TokenValue::Color(c) => *c,
            other => panic!("{name} is not a colour: {other:?}"),
        }
    }

    fn check_geometry(frame: &PetrifiedFrame, label: &str) {
        assert!(!frame.placements.is_empty(), "{label}: nothing placed");
        for p in &frame.placements {
            assert!(
                p.rect.w > 0.0 && p.rect.h > 0.0,
                "{label}: {} placed with a degenerate rect {:?}",
                p.id,
                p.rect
            );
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

    /// Check C/D: `indicator` is exactly the childless-swatch shape that
    /// petrified 0px wide for the Accordion divider — `indicator_bar`
    /// builds an empty `Stack` with no children, pins only its own
    /// *thickness* axis via `Constraints`, and leaves the other axis to
    /// `Align::Stretch` on the surrounding `Grid` (this module's own doc on
    /// `indicator_bar`: "An empty stack, not a spacer ... Stretch fills the
    /// cell"). This is the frame-level check that proves it petrifies
    /// non-zero on both axes, across all three variants, selected and
    /// unselected, and the disabled form — not a substitute for reading
    /// the code.
    #[test]
    fn indicator_and_body_place_with_a_real_nonzero_rect_in_every_state() {
        let cases: Vec<(&str, ViewNode)> = vec![
            ("line-selected", tab("t", "Fibers", true)),
            ("line-unselected", tab("t", "Fibers", false)),
            (
                "line-disabled",
                crate::component::disabled(tab("t", "Fibers", false)),
            ),
            ("contained-selected", contained_tab("t", "Fibers", true)),
            ("contained-unselected", contained_tab("t", "Fibers", false)),
            ("vertical-selected", vertical_tab("t", "Fibers", true)),
            ("vertical-unselected", vertical_tab("t", "Fibers", false)),
        ];
        for (label, node) in cases {
            check_geometry(&petrify_lone(node), label);
        }
    }

    /// Check F: an enabled tab declares `Focus` and is reachable; a
    /// disabled one (wrapped by [`super::super::disabled`]) is not.
    #[test]
    fn a_disabled_tab_is_not_reachable_by_focus() {
        for (label, node, should_be_focusable) in [
            ("enabled", tab("t", "Fibers", true), true),
            (
                "disabled",
                crate::component::disabled(tab("t", "Fibers", false)),
                false,
            ),
        ] {
            let frame = petrify_lone(node);
            let focus = crate::focus::FocusTree::from_placements(
                &frame.placements,
                &std::collections::BTreeMap::new(),
            );
            let placement = frame
                .placements
                .iter()
                .find(|p| p.id.ends_with("/t"))
                .expect("the tab is placed");
            let reachable = focus.order().iter().any(|o| o == &placement.id);
            assert_eq!(
                reachable, should_be_focusable,
                "{label}: focus reachability was {reachable}, expected {should_be_focusable}"
            );
        }
    }

    /// Check E: the label against the tab's own resting fill, selected and
    /// unselected, in both themes. This is also the regression pin for the
    /// type-ramp defect this module's own doc records: a selected label
    /// bound to `TYPOGRAPHY_HEADING` (Carbon's 20px `heading-03`) instead
    /// of `TYPOGRAPHY_HEADING_SM` (`heading-compact-01`, still 14px) grew
    /// six units taller than the 40px tab has room for and overflowed —
    /// `check_geometry`'s `!p.paint.overflowed` assertion above is what
    /// would catch a repeat of it.
    #[test]
    fn label_clears_aa_contrast_against_its_own_tabs_resting_fill() {
        const MIN_TEXT_CONTRAST: f32 = 4.5;
        for theme in [crate::token::light(), crate::token::dark()] {
            for (label, node) in [
                ("line-selected", tab("t", "Fibers", true)),
                ("line-unselected", tab("t", "Fibers", false)),
                ("contained-selected", contained_tab("t", "Fibers", true)),
                ("contained-unselected", contained_tab("t", "Fibers", false)),
                ("vertical-selected", vertical_tab("t", "Fibers", true)),
                ("vertical-unselected", vertical_tab("t", "Fibers", false)),
            ] {
                let tab_bg_name = node
                    .props
                    .tokens
                    .get("background")
                    .unwrap_or_else(|| panic!("{label}: tab binds a resting background"));
                let tab_bg = color(&theme, tab_bg_name.as_str());
                let text_node = named(&node, "label");
                let fg_name = text_node
                    .props
                    .tokens
                    .get("foreground")
                    .unwrap_or_else(|| panic!("{label}: label binds a foreground"));
                let opacity = text_node.props.opacity.unwrap_or(1.0);
                let fg = color(&theme, fg_name.as_str()).faded(opacity).over(tab_bg);
                let ratio = fg.contrast_ratio(tab_bg);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label}: at {ratio:.2}:1 against {} fails AA {MIN_TEXT_CONTRAST}:1",
                    tab_bg_name.as_str()
                );
            }
        }
    }

    /// Check G: the fix `scrollable_row` exists for
    /// (`.agents/notes/proposed/bug-fix/2026-09-03-tab-strip-compresses-
    /// tabs-below-their-labels.md`), reproduced directly rather than only
    /// through the inspector's own shipped window.
    ///
    /// Four long labels, petrified once against a strip wide enough that
    /// nothing overflows and once against one narrow enough that the sum
    /// of their natural widths cannot fit. Falsified exactly as the Agent
    /// Note asks: shrink the strip until the tabs no longer fit and check
    /// that a clipped, unsquashed run appears rather than a compressed
    /// label.
    #[test]
    fn a_strip_narrower_than_its_tabs_clips_rather_than_compresses_them() {
        let long_tabs = || {
            vec![
                tab("t1", "Approvals pending review", false),
                tab("t2", "Recent leaks and findings", true),
                tab("t3", "History", false),
                tab("t4", "Logs", false),
            ]
        };
        let keys = ["t1", "t2", "t3", "t4"];

        let wide = petrify_lone_at(
            tab_bar("strip", long_tabs()),
            Size {
                w: 2000.0,
                h: 200.0,
            },
        );
        let narrow = petrify_lone_at(tab_bar("strip", long_tabs()), Size { w: 300.0, h: 200.0 });

        // No label draws content larger than its own rect in either
        // window: this is exactly `layout_overlap.rs`'s
        // `every_text_run_in_the_shipped_window_fits_the_box_it_was_given`,
        // reproduced at a size guaranteed to overflow rather than hoping
        // the shipped window still does.
        for (label, frame) in [("wide", &wide), ("narrow", &narrow)] {
            for p in frame.placements.iter().filter(|p| p.kind == NodeKind::Text) {
                assert!(
                    !p.paint.overflowed,
                    "{label}: {} drew content larger than its own rect",
                    p.id
                );
            }
        }

        // The floor half of the fix: every tab keeps the same width
        // whether the strip has room to spare or not. Before this fix the
        // narrow frame's two widest tabs (`t1`, `t2`) came out narrower
        // than in the wide frame — the exact squeeze the Agent Note
        // measured (188.91/158.25 down to 156.85 at 900x700).
        let width_of = |frame: &PetrifiedFrame, key: &str| -> f32 {
            frame
                .placements
                .iter()
                .find(|p| p.id.ends_with(&format!("/{key}")))
                .unwrap_or_else(|| panic!("tab `{key}` missing from the frame"))
                .rect
                .w
        };
        for key in keys {
            assert_eq!(
                width_of(&wide, key),
                width_of(&narrow, key),
                "tab `{key}`: width changed between the wide and narrow strip, so \
                 something between them is still squeezing it"
            );
        }

        // This is a real overflow, not a coincidence: the sum of what the
        // tabs actually took is wider than the viewport they are clipped
        // to, so the assertions above are proving something.
        let viewport = narrow
            .placements
            .iter()
            .find(|p| p.id.ends_with("/viewport"))
            .expect("the scroll viewport is placed");
        let tabs_total: f32 = keys.iter().map(|key| width_of(&narrow, key)).sum();
        assert!(
            tabs_total > viewport.rect.w,
            "the narrow window did not actually overflow (tabs total {tabs_total} <= \
             viewport {}), so this test proves nothing about the fix",
            viewport.rect.w
        );
    }
}
