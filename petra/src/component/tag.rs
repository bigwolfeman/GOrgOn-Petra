//! Carbon Tag (slice-e), and the badge variants that extend it (D-092).
//!
//! Badge work lives here. There is no parallel `badge.rs`. One pill keeps
//! one radius rule: every constructor binds [`crate::token::CornerRole::Pill`]
//! through [`corner_for`]. Avatar is a leading child ([`tag_with_avatar`]).
//! Colour is [`tag_status`], which takes a [`crate::token::StatusToken`] and
//! routes through [`super::status`] so colour, shape, and text arrive
//! together. A colour-only badge cannot be constructed: `StatusToken::new`
//! refuses empty text, and this function never takes a bare hue.
//!
//! Four Carbon forms. [`tag_operational`] is the fourth: a button pill
//! with a disclosure chevron and a worded name. It does not open a
//! popover. Nested anchored placement is spec 005, and this row is the
//! control that would open one. High-contrast / outline on the *selectable*
//! form uses [`BORDER_STRONG`]. The badge constructors do not draw an outline
//! as a four-sided border.
//!
//! # Colour
//!
//! [`tag_colored`] is every coloured cell: Carbon's ten hues and its two
//! skins ([`TagColor`]) on the read-only, dismissible and operational forms
//! ([`TagForm`]) at all three sizes ([`TagSize`]). The hues are Carbon's own
//! component tokens, declared in the token layer
//! ([`crate::token::TagHue`]), so no colour decision is made here. Selectable
//! tags take no colour, as in Carbon.
//!
//! The label is the meaning. Ten hues at one palette step are not ten colours
//! to a red-green colour-blind reader (`token::tag`'s
//! `tag_hues_collapse_for_a_dichromat_so_the_label_carries_it`), and Carbon's
//! tags carry their meaning in their text for the same reason. So
//! [`tag_colored`] refuses a blank label, and the label ink clears 4.5:1 on
//! every fill it sits on.
//!
//! Sizes MEASURED `_tag.scss`: sm 18, md 24 (default), lg 32. Carbon's own
//! radius is a fixed 16px at every size (not a percentage, `_tag.scss`),
//! which is half the large tag's height and more than half of the two
//! smaller ones — a stadium at all three. That is
//! [`crate::token::CornerRole::Pill`], and it is the member FR-022 names for
//! a tag. No *fixed* role radius can do it: the largest is `Floating`'s 8,
//! which reaches a stadium only at 16 units and under. `min-inline-size` 32,
//! `max-inline-size` 208.
//!
//! Read-only [`tag`] is not interactive. [`tag_with_avatar`] is the same
//! pill with a leading [`ViewNode`] (this file does not import `avatar.rs`).
//! [`tag_status`] is the coloured badge, still not interactive: the
//! [`Role::Status`] and label come from the token via [`super::status`].
//! [`dismissible_tag`] is a labelled button `"Dismiss {label}"` drawing
//! [`IconMark::Close`] (Carbon's `.cds--tag__close-icon`,
//! `color: $icon-primary`, 16px glyph, slice-e); the label is what makes
//! the close never icon-only (FR-026). [`selectable_tag`] is
//! [`Role::Button`] plus `Semantics.selected`, plus [`IconMark::Check`]
//! when selected — Carbon gives selectable tags no icon spec (unlike
//! Structured list's own `RadioButtonChecked`,
//! `.agents/research/08-25-2026/Carbon-Component-Inventory/slice-e.md`),
//! but a measured render still failed the same test a spec would have
//! caught: selectable tags carry only core tokens
//! (`$layer`/`$border-inverse`/`$text-primary`, slice-e:150), and stepping
//! `layer-selected` off the same `$layer` a selectable tag already rests
//! on (`layer.raised`) is the *smallest* step this vocabulary has — a
//! captured render measured the selected and unselected fills only 2 of
//! 255 sRGB steps apart in the dark theme, not merely "hard for a
//! colour-blind reader" but indistinguishable for any reader. See
//! [`selectable_tag`]'s own doc.

use super::icon::{IconMark, IconTone, icon_toned};
use super::stack;
use super::text::text;
use super::tokens::{
    BACKGROUND_INVERSE, BACKGROUND_INVERSE_HOVER, BORDER_STRONG, ICON_PRIMARY, LAYER_ACTIVE,
    LAYER_HOVER, LAYER_SELECTED, LAYER_SELECTED_HOVER, SPACING_02, SPACING_03, SPACING_04,
    SURFACE_BASE, SURFACE_RAISED, TEXT_INVERSE, TEXT_PRIMARY, TYPOGRAPHY_LABEL, t,
};
use std::sync::Arc;

use crate::geom::{Align, Axis};
use crate::token::{CornerRole, StatusToken, TagHue, corner_for};
use crate::tree::{
    AxisConstraint, Behaviour, Constraints, InsetRefs, Intent, Interaction, Key, NodeKind, Phase,
    Role, TextWrap, ViewNode,
};

/// Carbon sm tag height (`1.125rem`).
const HEIGHT_SM: f32 = 18.0;
/// Carbon md tag height (`1.5rem`). Default.
const HEIGHT_MD: f32 = 24.0;
/// Carbon lg tag height (`2rem`).
const HEIGHT_LG: f32 = 32.0;
/// A count tag's height: one label line, as an editor's result badge.
pub const COUNT_TAG_HEIGHT: f32 = 16.0;
/// Carbon `min-inline-size` on every tag.
const MIN_INLINE: f32 = 32.0;
/// Carbon `max-inline-size` before the title truncates.
const MAX_INLINE: f32 = 208.0;

const _: () = assert!(HEIGHT_SM == 18.0);
const _: () = assert!(HEIGHT_MD == 24.0);
const _: () = assert!(HEIGHT_LG == 32.0);
const _: () = assert!(MIN_INLINE == 32.0);
const _: () = assert!(MAX_INLINE == 208.0);

const INTERACTIVE: &[Interaction] = &[Interaction::Focus, Interaction::Click, Interaction::Hover];

/// Read-only tag, Carbon md (24). Not interactive.
///
/// Painted [`DEFAULT_COLOR`], Carbon's untyped tag, so the pill reads on a
/// card as well as on the page ground.
pub fn tag(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    default_painted(
        read_only_tag(key, label, HEIGHT_MD, SPACING_03),
        TagForm::ReadOnly,
    )
}

/// Carbon sm (18).
pub fn tag_sm(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    default_painted(
        read_only_tag(key, label, HEIGHT_SM, SPACING_03),
        TagForm::ReadOnly,
    )
}

/// Carbon lg (32).
pub fn tag_lg(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    default_painted(
        read_only_tag(key, label, HEIGHT_LG, SPACING_04),
        TagForm::ReadOnly,
    )
}

/// The colour a tag wears when its caller names none: Carbon's untyped
/// `.cds--tag`, whose base rule is `tag-theme($tag-background-gray,
/// $tag-color-gray, $tag-hover-gray)`.
///
/// It was [`SURFACE_RAISED`], the shell's own fill. On a card that token
/// re-seats to the card's tone, so a read-only or dismissible tag on any
/// card drew no pill at all, only its words: the gallery's Tag page showed
/// "Read only" and "Filter" as bare text in the dark theme. The gray hue is
/// a component token that no surface re-seats, so the pill stays a pill on
/// every layer. Selectable and operational tags keep their own fills;
/// their border already marks the edge.
const DEFAULT_COLOR: TagColor = TagColor::Gray;

/// Paint `node` in [`DEFAULT_COLOR`] as `form`. [`paint_tag`] without the
/// blank-label refusal [`tag_colored`] adds: an uncoloured tag has always
/// accepted any label, and a default must not start panicking on one.
fn default_painted(node: ViewNode, form: TagForm) -> ViewNode {
    paint_tag(node, DEFAULT_COLOR, form)
}

/// A count, as an editor's badge: `count` in the label type on a pill one
/// layer step off its row, as wide as the digits and never narrower than
/// tall, on the darkest layer step so it stays apart from a selected
/// row's band. Not interactive. The number reads as a count, apart from the
/// words beside it, by its band and shape, not by a hue.
pub fn tag_count(key: impl Into<Key>, count: usize) -> ViewNode {
    let mut label = title_text("label", count.to_string());
    label.props.style = Some(t(TYPOGRAPHY_LABEL));
    let mut node = shell(key, COUNT_TAG_HEIGHT, SPACING_02, vec![label], false, false);
    node.props
        .tokens
        .insert("background".into(), t(LAYER_ACTIVE));
    node.props.justify = Some(crate::tree::Justify::Center);
    node.constraints.horizontal.min = Some(COUNT_TAG_HEIGHT);
    node
}

/// Dismissible tag. The whole pill is `"Dismiss {label}"` (FR-058); that
/// name is the second channel, so the [`IconMark::Close`] glyph is never
/// icon-only.
///
/// No `border`: slice-e's anatomy line names dismissible tags explicitly
/// among the variants that do *not* draw one — see [`shell`]'s own doc.
pub fn dismissible_tag(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    default_painted(
        dismissible_sized(key, label.into(), TagSize::Md),
        TagForm::Dismissible,
    )
}

fn dismissible_sized(key: impl Into<Key>, label: String, size: TagSize) -> ViewNode {
    let accessible = format!("Dismiss {label}");
    let title = title_text("label", label);
    let dismiss = icon_toned("dismiss", IconMark::Close, IconTone::Primary);
    shell(
        key,
        size.height(),
        size.inline_pad(),
        vec![title, dismiss],
        true,
        false,
    )
    .interactive(Role::Button, accessible, INTERACTIVE)
    // Spec 010: one shot, no state on the pill — the dismiss is Activate.
    .with_behaviour(Behaviour {
        intent: Intent::Activate,
        phase: Phase::OnRelease,
    })
    .owning_its_text()
}

/// Selectable tag. [`Role::Button`] + `Semantics.selected`. Outline is
/// [`BORDER_STRONG`] (high-contrast/outline stand-in). No colour set.
///
/// The control-boundary tone rather than the decorative one (2026-09-05
/// split, see `tokens::BORDER_SUBTLE`): a selectable tag's fill is
/// `SURFACE_RAISED`, which on a card is the card's own tone, so the pill
/// edge is the only thing that says a pill is there.
///
/// Selected additionally draws [`IconMark::Check`] ahead of the title, in
/// [`IconTone::Primary`]: the pill is a layer, not an accent track, and the
/// default `text.on-accent` fill measured 1.44:1 against it — the only
/// thing marking selection on this page, and invisible.
/// Carbon's own anatomy names no icon for this variant — the module doc
/// explains why this is built anyway: `layer-selected` is a measured 2-of-
/// 255 sRGB step off the resting `layer.raised` fill in the dark theme, a
/// render no reader recovers reliably. [`IconMark::Check`] is the
/// vocabulary's existing "this is on" glyph
/// ([`super::tile::selectable_tile`], the toggle, radio, checkbox), reused
/// rather than invented.
pub fn selectable_tag(key: impl Into<Key>, label: impl Into<String>, selected: bool) -> ViewNode {
    let label = label.into();
    let mut parts = Vec::new();
    if selected {
        parts.push(icon_toned("mark", IconMark::Check, IconTone::Primary));
    }
    parts.push(title_text("label", label.clone()));
    let mut node = shell(key, HEIGHT_MD, SPACING_03, parts, true, true);
    node.props
        .tokens
        .insert("background@selected".into(), t(LAYER_SELECTED));
    node.props
        .tokens
        .insert("background@selected-hover".into(), t(LAYER_SELECTED_HOVER));
    let mut node = node
        .interactive(Role::Button, label, INTERACTIVE)
        // Spec 010: one boolean on the pill, flipped on release.
        .with_behaviour(Behaviour {
            intent: Intent::Toggle,
            phase: Phase::OnRelease,
        })
        .owning_its_text();
    node.semantics.selected = selected;
    node
}

/// Register row #484. A button pill that discloses more tags.
///
/// The chevron is not the only channel: the accessible name is
/// `"Show more {label}"` and `Semantics.expanded` is set. The outline is
/// the same border selectable tags draw. This constructor does not mount
/// the disclosed tags. The caller does, when expanded content exists.
pub fn tag_operational(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    operational_sized(key, label.into(), TagSize::Md)
}

fn operational_sized(key: impl Into<Key>, label: String, size: TagSize) -> ViewNode {
    let accessible = format!("Show more {label}");
    let title = title_text("label", label);
    let caret = icon_toned("caret", IconMark::ChevronDown, IconTone::Primary);
    let mut node = shell(
        key,
        size.height(),
        size.inline_pad(),
        vec![title, caret],
        true,
        true,
    )
    .interactive(Role::Button, accessible, INTERACTIVE)
    .with_behaviour(Behaviour {
        intent: Intent::Toggle,
        phase: Phase::OnRelease,
    })
    .owning_its_text();
    node.semantics.expanded = Some(false);
    node
}

/// A tag's colour: one of Carbon's ten hues, or one of its two skins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagColor {
    /// `red`.
    Red,
    /// `magenta`.
    Magenta,
    /// `purple`.
    Purple,
    /// `blue`.
    Blue,
    /// `cyan`.
    Cyan,
    /// `teal`.
    Teal,
    /// `green`.
    Green,
    /// `gray`.
    Gray,
    /// `cool-gray`.
    CoolGray,
    /// `warm-gray`.
    WarmGray,
    /// `high-contrast`: the inverse ground (`$background-inverse`) under the
    /// inverse ink. Carbon does not apply it to an operational tag, which
    /// keeps its gray.
    HighContrast,
    /// `outline`: the page ground, primary ink, and a one-unit
    /// `$background-inverse` edge. Carbon does not apply it to an
    /// operational tag, which keeps its gray.
    Outline,
}

impl TagColor {
    /// Every colour, hues first in `_tag.scss` order, then the two skins.
    pub const ALL: [TagColor; 12] = [
        TagColor::Red,
        TagColor::Magenta,
        TagColor::Purple,
        TagColor::Blue,
        TagColor::Cyan,
        TagColor::Teal,
        TagColor::Green,
        TagColor::Gray,
        TagColor::CoolGray,
        TagColor::WarmGray,
        TagColor::HighContrast,
        TagColor::Outline,
    ];

    /// The token-layer hue, or `None` for a skin.
    #[must_use]
    pub const fn hue(self) -> Option<TagHue> {
        match self {
            TagColor::Red => Some(TagHue::Red),
            TagColor::Magenta => Some(TagHue::Magenta),
            TagColor::Purple => Some(TagHue::Purple),
            TagColor::Blue => Some(TagHue::Blue),
            TagColor::Cyan => Some(TagHue::Cyan),
            TagColor::Teal => Some(TagHue::Teal),
            TagColor::Green => Some(TagHue::Green),
            TagColor::Gray => Some(TagHue::Gray),
            TagColor::CoolGray => Some(TagHue::CoolGray),
            TagColor::WarmGray => Some(TagHue::WarmGray),
            TagColor::HighContrast | TagColor::Outline => None,
        }
    }
}

/// A tag's height step. Carbon: sm 18, md 24 (default), lg 32.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TagSize {
    /// 18.
    Sm,
    /// 24, the default.
    #[default]
    Md,
    /// 32.
    Lg,
}

impl TagSize {
    const fn height(self) -> f32 {
        match self {
            TagSize::Sm => HEIGHT_SM,
            TagSize::Md => HEIGHT_MD,
            TagSize::Lg => HEIGHT_LG,
        }
    }

    /// `padding-inline`: `$spacing-03` at sm and md, `$spacing-04` at lg.
    const fn inline_pad(self) -> &'static str {
        match self {
            TagSize::Sm | TagSize::Md => SPACING_03,
            TagSize::Lg => SPACING_04,
        }
    }
}

/// Which of Carbon's coloured forms a [`tag_colored`] is. Selectable is not
/// here: Carbon gives a selectable tag no colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TagForm {
    /// [`tag`]: not interactive.
    #[default]
    ReadOnly,
    /// [`dismissible_tag`]: the whole pill is "Dismiss {label}".
    Dismissible,
    /// [`tag_operational`]: discloses more tags.
    Operational,
}

/// A coloured tag: `form` at `size`, painted `color`.
///
/// Carbon's `tag-theme` mixin, applied to Petra's pill: the hue's background
/// under its ink (label and glyph alike), its hover fill on the two
/// interactive forms, and its border on the operational form. A disabled
/// coloured tag falls back to Carbon's `$layer` and the faint ink, so a
/// disabled tag cannot be read as a live one by its hue.
///
/// # Panics
/// When `label` is blank. A tag's meaning is its words; a coloured pill with
/// none would be colour as the only channel (see the module doc). A plugin
/// reaching this through the registry gets a parameter error instead.
pub fn tag_colored(
    key: impl Into<Key>,
    label: impl Into<String>,
    color: TagColor,
    size: TagSize,
    form: TagForm,
) -> ViewNode {
    let label = label.into();
    assert!(
        !label.trim().is_empty(),
        "a coloured tag needs a label: its words are the meaning, the hue is not"
    );
    let node = match form {
        TagForm::ReadOnly => read_only_tag(key, label, size.height(), size.inline_pad()),
        TagForm::Dismissible => dismissible_sized(key, label, size),
        TagForm::Operational => operational_sized(key, label, size),
    };
    paint_tag(node, color, form)
}

/// The tokens one coloured tag binds: fill, ink, hover fill, edge.
struct TagPaint {
    background: &'static str,
    ink: &'static str,
    hover: &'static str,
    border: Option<&'static str>,
}

fn tag_paint(color: TagColor, form: TagForm) -> TagPaint {
    // `_tag.scss`: `.cds--tag--high-contrast:not(.cds--tag--operational)` and
    // `.cds--tag--outline:not(.cds--tag--operational)`. An operational tag in
    // a skin keeps the base `.cds--tag--operational` rule, which is gray.
    let color = match (color.hue(), form) {
        (None, TagForm::Operational) => TagColor::Gray,
        _ => color,
    };
    match (color.hue(), color) {
        (Some(hue), _) => TagPaint {
            background: hue.background(),
            ink: hue.ink(),
            hover: hue.hover(),
            border: (form == TagForm::Operational).then_some(hue.border()),
        },
        (None, TagColor::HighContrast) => TagPaint {
            background: BACKGROUND_INVERSE,
            ink: TEXT_INVERSE,
            hover: BACKGROUND_INVERSE_HOVER,
            border: None,
        },
        (None, _) => TagPaint {
            background: SURFACE_BASE,
            ink: TEXT_PRIMARY,
            hover: LAYER_HOVER,
            border: Some(BACKGROUND_INVERSE),
        },
    }
}

fn paint_tag(mut node: ViewNode, color: TagColor, form: TagForm) -> ViewNode {
    let paint = tag_paint(color, form);
    let tokens = &mut node.props.tokens;
    tokens.insert("background".into(), t(paint.background));
    // Carbon's disabled tag is `tag-theme($layer, $text-disabled)`: the hue
    // goes, so a disabled tag cannot pass for a live one by its colour.
    tokens.insert("background@disabled".into(), t(SURFACE_RAISED));
    if form != TagForm::ReadOnly {
        tokens.insert("background@hover".into(), t(paint.hover));
    }
    match paint.border {
        Some(border) => {
            tokens.insert("border".into(), t(border));
        }
        None => {
            tokens.remove("border");
        }
    }
    node.children = node
        .children
        .into_iter()
        .map(|child| Arc::new(ink_part(Arc::unwrap_or_clone(child), paint.ink)))
        .collect();
    node
}

/// Re-ink one part of a coloured tag: the title's foreground, or a glyph's
/// resting ink. Each part's own `@disabled` binding is left in place, so a
/// disabled tag still draws its faint ink.
fn ink_part(mut part: ViewNode, ink: &'static str) -> ViewNode {
    if part.kind == NodeKind::Text {
        part.props.tokens.insert("foreground".into(), t(ink));
    } else if part.props.tokens.contains_key(ICON_PRIMARY) {
        part.props.tokens.insert(ICON_PRIMARY.into(), t(ink));
    }
    part
}

/// Read-only tag with a leading avatar child.
///
/// The pill is the same shell as [`tag`], in the same [`DEFAULT_COLOR`]: md height, [`CornerRole::Pill`]
/// via [`corner_for`], no border, no interactions. The avatar is a
/// [`ViewNode`] so this file does not import `avatar.rs` (T008 is a sibling
/// and a cycle here would be a split error). Its key is the caller's; do
/// not collide with `"label"`.
pub fn tag_with_avatar(
    key: impl Into<Key>,
    label: impl Into<String>,
    avatar: ViewNode,
) -> ViewNode {
    let label = label.into();
    default_painted(
        shell(
            key,
            HEIGHT_MD,
            SPACING_03,
            vec![avatar, title_text("label", label)],
            false,
            false,
        ),
        TagForm::ReadOnly,
    )
}

/// Coloured badge. Colour, shape, and text come from a [`StatusToken`]
/// through [`super::status`] — never a bare hue, and never an outline
/// drawn as a four-sided border.
///
/// The pill radius is the same [`CornerRole::Pill`] [`corner_for`] bind
/// every other constructor in this file uses. The marker and label are
/// lifted from [`super::status`] so this file does not re-derive a
/// silhouette table. The pill fill stays [`SURFACE_RAISED`]; the status
/// colour sits on the marker.
pub fn tag_status(key: impl Into<Key>, token: &StatusToken) -> ViewNode {
    // Colour, shape, and text come from status(); this file does not
    // re-derive a silhouette table or bind a hue on the pill. The marker
    // and label sit in this shell so the title ellipsizes under the tag's
    // max-inline 208 and the node the caller holds is the Role::Status
    // (one status, not a pill wrapping a second one).
    let readout = super::status::status("status", token);
    let parts: Vec<ViewNode> = readout
        .children
        .iter()
        .map(|child| {
            let mut part = (**child).clone();
            if part.kind == NodeKind::Text {
                part.props.wrap = Some(TextWrap::Ellipsis);
            }
            part
        })
        .collect();
    let mut node = shell(key, HEIGHT_MD, SPACING_03, parts, false, false);
    node.semantics = readout.semantics;
    node
}

fn read_only_tag(
    key: impl Into<Key>,
    label: impl Into<String>,
    height: f32,
    inline_pad: &str,
) -> ViewNode {
    let label = label.into();
    shell(
        key,
        height,
        inline_pad,
        vec![title_text("label", label)],
        false,
        false,
    )
}

fn title_text(key: &'static str, content: String) -> ViewNode {
    let mut node = text(key, content);
    node.props.wrap = Some(TextWrap::Ellipsis);
    node.props
        .tokens
        .insert("foreground".into(), t(TEXT_PRIMARY));
    node
}

/// `hover` and `border` are independent, not one `interactive` flag: slice-e's
/// own anatomy line splits them by variant — *"Selectable and Operational
/// additionally have a Border (E) that read-only/dismissible tags do not
/// have"* (SOURCED, usage page "Formatting"). Dismissible tags get hover
/// (they are in the "enabled, hover, focus, on-click, disabled, skeleton"
/// state list, slice-e "States") but not the border; Selectable/Operational
/// get both.
fn shell(
    key: impl Into<Key>,
    height: f32,
    inline_pad: &str,
    children: Vec<ViewNode>,
    hover: bool,
    border: bool,
) -> ViewNode {
    let mut node = stack(key, Axis::Horizontal, Some(SPACING_03), children);
    node.props.align = Some(Align::Center);
    node.props.padding = Some(InsetRefs {
        left: Some(t(inline_pad)),
        right: Some(t(inline_pad)),
        ..InsetRefs::default()
    });
    node.props
        .tokens
        .insert("background".into(), t(SURFACE_RAISED));
    // FR-022: Carbon's 16px tag radius is half the 32-unit large tag and
    // more than half of the two smaller ones, which is a stadium at every
    // shipped height. `CornerRole::Pill` says that; `Floating`'s fixed 8
    // said `shape.corner-md` and drew a rounded box, which is what the
    // rasterized tag row showed on 2026-09-09.
    node.props
        .tokens
        .insert("radius".into(), t(corner_for(CornerRole::Pill, height)));
    if border {
        node.props.tokens.insert("border".into(), t(BORDER_STRONG));
    }
    if hover {
        node.props
            .tokens
            .insert("background@hover".into(), t(LAYER_HOVER));
    }
    node.with_constraints(Constraints {
        horizontal: AxisConstraint {
            min: Some(MIN_INLINE),
            max: Some(MAX_INLINE),
            priority: 0,
        },
        vertical: AxisConstraint {
            min: Some(height),
            max: Some(height),
            priority: 0,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{
        HEIGHT_LG, HEIGHT_MD, HEIGHT_SM, IconMark, IconTone, MAX_INLINE, MIN_INLINE, TagColor,
        TagForm, TagSize, dismissible_tag, icon_toned, selectable_tag, tag, tag_colored, tag_lg,
        tag_sm, tag_status, tag_with_avatar, text,
    };
    use crate::component::tests::{assert_fits_parent, petrify_lone};
    use crate::component::tokens::{
        BORDER_STRONG, ICON_PRIMARY, LAYER_SELECTED, SILHOUETTE_TRIANGLE, SURFACE_RAISED,
    };
    use crate::token::ThemeId;
    use crate::token::shipped::shipped;

    use crate::testing::inks;
    use crate::token::{
        ColorValue, CornerRole, StatusShape, StatusToken, TagHue, Theme, TokenName, TokenValue,
        corner_for,
    };
    use crate::tree::{Interaction, Role, ViewNode};

    fn ok_status() -> StatusToken {
        StatusToken::new(
            TokenName::new("status.ok").unwrap(),
            StatusShape::Circle,
            "OK",
        )
        .unwrap()
    }

    fn child<'a>(node: &'a ViewNode, key: &str) -> &'a ViewNode {
        node.children
            .iter()
            .find(|c| c.key.as_str() == key)
            .map(|c| c.as_ref())
            .unwrap_or_else(|| panic!("missing child {key}"))
    }

    fn token<'a>(node: &'a ViewNode, slot: &str) -> Option<&'a str> {
        node.props.tokens.get(slot).map(|name| name.as_str())
    }

    fn has_canvas(node: &ViewNode) -> bool {
        node.kind == crate::tree::NodeKind::Canvas
            || node.children.iter().any(|child| has_canvas(child))
    }

    #[test]
    fn tag_is_read_only_at_height_24() {
        let node = tag("env", "prod");
        assert_eq!(node.constraints.vertical.min, Some(HEIGHT_MD));
        assert_eq!(node.constraints.vertical.max, Some(HEIGHT_MD));
        assert_eq!(HEIGHT_MD, 24.0);
        assert_eq!(node.constraints.horizontal.min, Some(MIN_INLINE));
        assert_eq!(node.constraints.horizontal.max, Some(MAX_INLINE));
        assert_eq!(MIN_INLINE, 32.0);
        assert_eq!(MAX_INLINE, 208.0);
        assert!(node.interactions.is_empty());
        assert!(!node.is_interactive());
        assert!(node.semantics.role.is_none());
        assert_eq!(
            token(&node, "radius"),
            Some(corner_for(CornerRole::Pill, HEIGHT_MD))
        );
        assert_eq!(
            token(&node, "background"),
            Some(TagHue::Gray.background()),
            "an untyped tag is Carbon's gray tag"
        );
        assert_eq!(
            token(&node, "border"),
            None,
            "read-only tags have no interactive edge"
        );
        assert_eq!(child(&node, "label").props.text.as_deref(), Some("prod"));
    }

    #[test]
    fn tag_sm_is_18_and_lg_is_32() {
        let sm = tag_sm("env", "prod");
        assert_eq!(sm.constraints.vertical.min, Some(HEIGHT_SM));
        assert_eq!(HEIGHT_SM, 18.0);
        assert!(!sm.is_interactive());
        let lg = tag_lg("env", "prod");
        assert_eq!(lg.constraints.vertical.min, Some(HEIGHT_LG));
        assert_eq!(HEIGHT_LG, 32.0);
        assert_eq!(
            token(&lg, "radius"),
            Some(corner_for(CornerRole::Pill, HEIGHT_LG))
        );
    }

    #[test]
    fn dismissible_tag_is_a_labelled_button_never_icon_only() {
        let node = dismissible_tag("env", "prod");
        assert_eq!(node.semantics.role, Some(Role::Button));
        assert_eq!(node.semantics.label.as_deref(), Some("Dismiss prod"));
        assert!(node.interactions.contains(&Interaction::Click));
        assert_eq!(child(&node, "label").props.text.as_deref(), Some("prod"));
        let dismiss = child(&node, "dismiss");
        assert_eq!(dismiss.kind, crate::tree::NodeKind::Canvas);
        assert_eq!(
            dismiss.props.text, None,
            "close is a glyph, not the word Dismiss"
        );
        assert_eq!(
            dismiss.props.canvas,
            icon_toned("dismiss", IconMark::Close, IconTone::Primary)
                .props
                .canvas,
            "close draws Carbon's Close in the layer's icon tone"
        );
        assert!(
            has_canvas(&node),
            "the close glyph is drawn; the pill's own label keeps it from being icon-only"
        );
        assert_eq!(node.constraints.vertical.min, Some(HEIGHT_MD));
        assert_eq!(
            token(&node, "border"),
            None,
            "dismissible tags have no border — slice-e's anatomy line names \
             them explicitly among the variants that do not draw one, only \
             Selectable and Operational do"
        );
        assert_eq!(
            token(&node, "background@hover"),
            Some(TagHue::Gray.hover()),
            "dismissible tags still get hover (slice-e States: \"enabled, \
             hover, focus, on-click, disabled, skeleton\"), just not the edge, \
             and an untyped one takes its gray's own hover step"
        );
    }

    #[test]
    fn selectable_tag_declares_selected() {
        let on = selectable_tag("env", "prod", true);
        assert_eq!(on.semantics.role, Some(Role::Button));
        assert_eq!(on.semantics.label.as_deref(), Some("prod"));
        assert!(on.semantics.selected);
        assert!(on.interactions.contains(&Interaction::Click));
        assert_eq!(token(&on, "background@selected"), Some(LAYER_SELECTED));
        assert_eq!(token(&on, "border"), Some(BORDER_STRONG));
        assert_eq!(on.constraints.vertical.min, Some(HEIGHT_MD));

        let off = selectable_tag("env", "prod", false);
        assert!(!off.semantics.selected);
        assert!(off.is_interactive());
    }

    /// A5 (2026-09-04): a captured render measured `layer-selected` only 2
    /// of 255 sRGB steps off the resting `layer.raised` fill in the dark
    /// theme — fill tone alone does not carry this state for any reader.
    /// Selected must carry a canvas mark; unselected must not.
    #[test]
    fn selectable_tag_selection_carries_a_second_channel() {
        let on = selectable_tag("env", "prod", true);
        assert!(
            has_canvas(&on),
            "layer-selected measured 2 of 255 sRGB steps off the resting \
             fill; selection must not be fill-tone alone"
        );
        let off = selectable_tag("env", "prod", false);
        assert!(
            !has_canvas(&off),
            "the mark is the on-state glyph, not a permanent decoration"
        );
    }

    /// A tag whose caller names no colour wears Carbon's untyped tag, the
    /// gray hue, and no other: no constructor picks a hue of its own.
    /// Selectable and status tags take no tag hue at all.
    #[test]
    fn an_uncoloured_tag_wears_only_carbons_untyped_gray() {
        let gray = [
            TagHue::Gray.background(),
            TagHue::Gray.ink(),
            TagHue::Gray.hover(),
        ];
        for (node, allowed) in [
            (tag("env", "prod"), &gray[..]),
            (tag_sm("env", "prod"), &gray[..]),
            (tag_lg("env", "prod"), &gray[..]),
            (dismissible_tag("env", "prod"), &gray[..]),
            (
                tag_with_avatar("who", "Ada", text("avatar", "A")),
                &gray[..],
            ),
            (selectable_tag("env", "prod", true), &[][..]),
            (tag_status("health", &ok_status()), &[][..]),
        ] {
            assert_only_hues(&node, allowed);
        }
    }

    fn assert_only_hues(node: &ViewNode, allowed: &[&str]) {
        for (slot, name) in &node.props.tokens {
            assert!(
                !name.as_str().starts_with("tag-") || allowed.contains(&name.as_str()),
                "{}: {slot}={name} is a tag hue this constructor was not given",
                node.key.as_str()
            );
        }
        for child in &node.children {
            assert_only_hues(child, allowed);
        }
    }

    #[test]
    fn tag_with_avatar_leads_with_the_avatar_child() {
        let node = tag_with_avatar("who", "Ada", text("avatar", "A"));
        assert_eq!(node.children[0].key.as_str(), "avatar");
        assert_eq!(child(&node, "avatar").props.text.as_deref(), Some("A"));
        assert_eq!(child(&node, "label").props.text.as_deref(), Some("Ada"));
        assert_eq!(
            token(&node, "radius"),
            Some(corner_for(CornerRole::Pill, HEIGHT_MD))
        );
        assert_eq!(token(&node, "background"), Some(TagHue::Gray.background()));
        assert_eq!(
            token(&node, "border"),
            None,
            "badge constructors do not draw an outline as a four-sided border"
        );
        assert!(node.interactions.is_empty());
        assert!(!node.is_interactive());
        assert!(node.semantics.role.is_none());
        assert_eq!(node.constraints.vertical.min, Some(HEIGHT_MD));
        assert_eq!(node.constraints.vertical.max, Some(HEIGHT_MD));
        assert_eq!(node.constraints.horizontal.min, Some(MIN_INLINE));
        assert_eq!(node.constraints.horizontal.max, Some(MAX_INLINE));
    }

    #[test]
    fn tag_status_routes_colour_through_status_not_a_pill_hue() {
        let status = ok_status();
        let node = tag_status("health", &status);
        assert_eq!(node.semantics.role, Some(Role::Status));
        assert_eq!(node.semantics.label.as_deref(), Some("OK"));
        assert_eq!(
            token(&node, "background"),
            Some(SURFACE_RAISED),
            "the pill is not a hue swap; status colour sits on the marker"
        );
        assert_eq!(
            token(&node, "border"),
            None,
            "badge constructors do not draw an outline as a four-sided border"
        );
        assert_eq!(
            token(&node, "radius"),
            Some(corner_for(CornerRole::Pill, HEIGHT_MD))
        );
        let dot = child(&node, "dot");
        assert_eq!(token(dot, "background"), Some("status.ok"));
        assert!(
            token(dot, "silhouette").is_some(),
            "shape channel is present; colour is not the only channel"
        );
        assert_eq!(child(&node, "label").props.text.as_deref(), Some("OK"));
        assert!(node.interactions.is_empty());
        assert!(!node.is_interactive());
        assert_eq!(node.constraints.vertical.min, Some(HEIGHT_MD));
        assert_eq!(node.constraints.horizontal.max, Some(MAX_INLINE));
    }

    #[test]
    fn tag_status_carries_shape_and_text_from_the_token() {
        let degraded = StatusToken::new(
            TokenName::new("status.degraded").unwrap(),
            StatusShape::Triangle,
            "Degraded",
        )
        .unwrap();
        let node = tag_status("health", &degraded);
        assert_eq!(node.semantics.label.as_deref(), Some("Degraded"));
        assert_eq!(
            child(&node, "label").props.text.as_deref(),
            Some("Degraded")
        );
        let dot = child(&node, "dot");
        assert_eq!(token(dot, "background"), Some("status.degraded"));
        assert_eq!(
            token(dot, "silhouette"),
            Some(SILHOUETTE_TRIANGLE),
            "the silhouette is status.rs's, not a hue table in this file"
        );
        let down = StatusToken::new(
            TokenName::new("status.down").unwrap(),
            StatusShape::Octagon,
            "Down",
        )
        .unwrap();
        let down_node = tag_status("health", &down);
        assert_ne!(
            token(child(&down_node, "dot"), "silhouette"),
            token(dot, "silhouette"),
            "two statuses differ in outline, not only in fill"
        );
    }

    fn color(theme: &Theme, name: &str) -> ColorValue {
        match theme.value(&TokenName::new(name).unwrap()).unwrap() {
            TokenValue::Color(c) => *c,
            other => panic!("{name} is not a colour: {other:?}"),
        }
    }

    /// Check C/D across every shipped constructor. `dismissible_tag`'s
    /// close was the class-4 suspect named in this group's brief while it
    /// was the word `"Dismiss"` (an icon-only hit box pinned around a
    /// word); it is a 16px glyph now and sits inside the same fluid
    /// horizontal stack as the title — this is the frame-level proof that
    /// it does not overflow, not a substitute for reading the code.
    #[test]
    fn frame_geometry_has_no_degenerate_or_overflowing_placements() {
        let mut cases: Vec<(String, ViewNode)> = vec![
            ("read-only".into(), tag("env", "prod")),
            ("sm".into(), tag_sm("env", "prod")),
            ("lg".into(), tag_lg("env", "prod")),
            ("dismissible".into(), dismissible_tag("env", "prod")),
            ("selectable-on".into(), selectable_tag("env", "prod", true)),
            (
                "selectable-off".into(),
                selectable_tag("env", "prod", false),
            ),
            (
                "with-avatar".into(),
                tag_with_avatar("env", "Ada", text("avatar", "A")),
            ),
            ("status".into(), tag_status("env", &ok_status())),
        ];
        cases.extend(every_colored_tag());
        for (label, node) in cases {
            let label = label.as_str();
            let frame = petrify_lone(node);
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
    }

    /// Check F: read-only tags declare no interactions at all and are
    /// never reachable; dismissible and selectable tags declare `Focus`
    /// on the whole pill and are.
    #[test]
    fn interactive_forms_are_reachable_and_read_only_is_not() {
        for (label, node, should_be_focusable) in [
            ("read-only", tag("env", "prod"), false),
            ("dismissible", dismissible_tag("env", "prod"), true),
            ("selectable", selectable_tag("env", "prod", false), true),
            (
                "with-avatar",
                tag_with_avatar("env", "Ada", text("avatar", "A")),
                false,
            ),
            ("status", tag_status("env", &ok_status()), false),
        ] {
            let frame = petrify_lone(node);
            let focus = crate::focus::FocusTree::from_placements(
                &frame.placements,
                &std::collections::BTreeMap::new(),
            );
            let placement = frame
                .placements
                .iter()
                .find(|p| p.id.ends_with("/env"))
                .expect("the tag is placed");
            let reachable = focus.order().iter().any(|o| o == &placement.id);
            assert_eq!(
                reachable, should_be_focusable,
                "{label}: focus reachability was {reachable}, expected {should_be_focusable}"
            );
        }
    }

    /// Check E: the title text (and the dismiss word) against the pill's
    /// own resting fill, in both themes.
    /// Every coloured cell: twelve colours, three forms, three sizes.
    fn every_colored_tag() -> Vec<(String, ViewNode)> {
        let mut out = Vec::new();
        for color in TagColor::ALL {
            for form in [
                TagForm::ReadOnly,
                TagForm::Dismissible,
                TagForm::Operational,
            ] {
                for size in [TagSize::Sm, TagSize::Md, TagSize::Lg] {
                    out.push((
                        format!("{color:?} {form:?} {size:?}"),
                        tag_colored("t", "Owner", color, size, form),
                    ));
                }
            }
        }
        out
    }

    /// The ink one part of a tag is drawn in: a title's foreground, or the
    /// name a glyph's `icon-primary` slot is bound to.
    fn part_ink(part: &ViewNode) -> &str {
        token(part, "foreground")
            .or_else(|| token(part, ICON_PRIMARY))
            .unwrap_or_else(|| panic!("{} binds no ink", part.key.as_str()))
    }

    /// The label carries the meaning, so it is legible on every fill a
    /// coloured tag can show: rest, and hover on the interactive forms, in
    /// every shipped theme. The glyph shares the label's ink.
    #[test]
    fn a_colored_tags_label_and_glyph_clear_aa_on_every_fill_in_every_theme() {
        for id in ThemeId::ALL {
            let theme = shipped(id);
            for (cell, node) in every_colored_tag() {
                let mut fills = vec![token(&node, "background").expect("a fill")];
                fills.extend(token(&node, "background@hover"));
                for part in &node.children {
                    let ink = color(&theme, part_ink(part));
                    for fill in &fills {
                        let ratio = ink.contrast_ratio(color(&theme, fill));
                        assert!(
                            ratio >= 4.5,
                            "{} {cell}: {} on {fill} is {ratio:.2}:1",
                            id.as_str(),
                            part.key.as_str()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_hue_binds_carbons_tag_tokens_and_keeps_its_form() {
        let red = |form| tag_colored("t", "Owner", TagColor::Red, TagSize::Md, form);
        let read_only = red(TagForm::ReadOnly);
        assert_eq!(token(&read_only, "background"), Some("tag-background-red"));
        assert_eq!(
            token(&read_only, "background@hover"),
            None,
            "not interactive"
        );
        assert_eq!(token(&read_only, "border"), None);
        assert_eq!(part_ink(child(&read_only, "label")), "tag-color-red");
        assert!(!read_only.is_interactive());

        let dismissible = red(TagForm::Dismissible);
        assert_eq!(
            token(&dismissible, "background@hover"),
            Some("tag-hover-red")
        );
        assert_eq!(token(&dismissible, "border"), None);
        assert_eq!(part_ink(child(&dismissible, "dismiss")), "tag-color-red");
        assert_eq!(
            dismissible.semantics.label.as_deref(),
            Some("Dismiss Owner")
        );

        let operational = red(TagForm::Operational);
        assert_eq!(token(&operational, "border"), Some("tag-border-red"));
        assert_eq!(part_ink(child(&operational, "caret")), "tag-color-red");
        assert_eq!(operational.semantics.expanded, Some(false));
    }

    /// `_tag.scss` applies the two skins only `:not(.cds--tag--operational)`.
    #[test]
    fn the_skins_paint_inverse_and_outline_and_an_operational_skin_stays_gray() {
        let skin = |color, form| tag_colored("t", "Owner", color, TagSize::Md, form);
        let high = skin(TagColor::HighContrast, TagForm::Dismissible);
        assert_eq!(token(&high, "background"), Some("background-inverse"));
        assert_eq!(
            token(&high, "background@hover"),
            Some("background-inverse-hover")
        );
        assert_eq!(part_ink(child(&high, "label")), "text-inverse");

        let outline = skin(TagColor::Outline, TagForm::ReadOnly);
        assert_eq!(token(&outline, "background"), Some("surface.base"));
        assert_eq!(token(&outline, "border"), Some("background-inverse"));
        assert_eq!(part_ink(child(&outline, "label")), "text.primary");

        for color in [TagColor::HighContrast, TagColor::Outline] {
            let operational = skin(color, TagForm::Operational);
            assert_eq!(
                token(&operational, "background"),
                Some("tag-background-gray"),
                "{color:?}"
            );
            assert_eq!(token(&operational, "border"), Some("tag-border-gray"));
        }
    }

    #[test]
    fn a_colored_tag_takes_carbons_three_heights() {
        for (size, height) in [
            (TagSize::Sm, HEIGHT_SM),
            (TagSize::Md, HEIGHT_MD),
            (TagSize::Lg, HEIGHT_LG),
        ] {
            let node = tag_colored("t", "Owner", TagColor::Teal, size, TagForm::Dismissible);
            assert_eq!(node.constraints.vertical.min, Some(height));
            assert_eq!(node.constraints.vertical.max, Some(height));
        }
    }

    /// A disabled coloured tag drops its hue and draws the faint ink, so it
    /// is not read as a live tag of that colour.
    #[test]
    fn a_disabled_colored_tag_drops_its_hue() {
        let node = tag_colored(
            "t",
            "Owner",
            TagColor::Blue,
            TagSize::Md,
            TagForm::Dismissible,
        );
        assert_eq!(token(&node, "background@disabled"), Some(SURFACE_RAISED));
        assert_eq!(
            token(child(&node, "label"), "foreground@disabled"),
            Some("text.faint")
        );
    }

    /// The disabled fill is Carbon's `$layer`, which is contextual: one step
    /// above whatever the tag sits on. A re-seat has to move it even though
    /// the resting fill is a hue it leaves alone. Until 2026-12-13
    /// `on_layer` returned a hue-filled node whole, and a disabled tag on a
    /// card drew the card's own tone: no pill at all.
    #[test]
    fn a_disabled_tag_clears_the_card_it_is_seated_on() {
        use crate::component::on_layer;
        use crate::component::tokens::SURFACE_LAYER_TWO;
        use crate::token::LAYER_TOKENS;

        for (label, node) in [
            ("dismissible", dismissible_tag("env", "prod")),
            (
                "blue",
                tag_colored(
                    "t",
                    "Owner",
                    TagColor::Blue,
                    TagSize::Md,
                    TagForm::Dismissible,
                ),
            ),
        ] {
            let resting = token(&node, "background").map(str::to_owned);
            let seated = on_layer(node, 1);
            assert_eq!(
                token(&seated, "background").map(str::to_owned),
                resting,
                "{label}: the hue at rest is not a layer and stays put"
            );
            assert_eq!(
                token(&seated, "background@disabled"),
                Some(SURFACE_LAYER_TWO),
                "{label}: on a card (`{}`) the disabled pill is one step up",
                LAYER_TOKENS[1]
            );
        }
    }

    #[test]
    #[should_panic(expected = "a coloured tag needs a label")]
    fn a_colored_tag_without_words_is_refused() {
        let _ = tag_colored("t", "  ", TagColor::Green, TagSize::Md, TagForm::ReadOnly);
    }

    #[test]
    fn the_registry_refuses_a_blank_label_with_a_parameter_error() {
        let blank = serde_json::json!({ "key": "t", "label": "", "color": "green" });
        let err = crate::component::registry::build("tag_colored", &blank)
            .expect_err("a blank coloured tag is refused");
        assert!(format!("{err:?}").contains("non-blank label"), "{err:?}");
        let full = serde_json::json!({
            "key": "t", "label": "Owner", "color": "cool-gray",
            "size": "lg", "form": "operational",
        });
        let built = crate::component::registry::build("tag_colored", &full).expect("builds");
        assert_eq!(
            built,
            tag_colored(
                "t",
                "Owner",
                TagColor::CoolGray,
                TagSize::Lg,
                TagForm::Operational
            )
        );
    }

    /// An untyped tag is a pill on every layer a card can be, in both
    /// themes.
    ///
    /// Its fill was `surface.raised`. A card is one layer step above its
    /// ground, and `on_layer` moves a `surface.*` fill up by the same step,
    /// so pill and card always resolved to one colour: the gallery's Tag
    /// page drew "Read only", "Filter" and the Sizes row as bare words in
    /// the dark theme. Read through `on_layer` at every depth, because that
    /// re-seat is what carried the old fill onto the card's tone.
    #[test]
    fn an_untyped_tag_reads_as_a_pill_on_every_layer() {
        use crate::component::on_layer;
        use crate::component::tokens::{SURFACE_BASE, SURFACE_LAYER_THREE, SURFACE_LAYER_TWO};

        let grounds = [
            SURFACE_BASE,
            SURFACE_RAISED,
            SURFACE_LAYER_TWO,
            SURFACE_LAYER_THREE,
        ];
        for theme in [crate::token::light(), crate::token::dark()] {
            for (label, node) in [
                ("read-only", tag("env", "prod")),
                ("read-only sm", tag_sm("env", "prod")),
                ("read-only lg", tag_lg("env", "prod")),
                ("dismissible", dismissible_tag("env", "prod")),
                (
                    "with-avatar",
                    tag_with_avatar("env", "Ada", text("avatar", "A")),
                ),
            ] {
                for depth in 0..grounds.len() {
                    let seated = on_layer(node.clone(), depth);
                    let fill_name = token(&seated, "background").expect("the pill binds a fill");
                    let fill = color(&theme, fill_name);
                    for ground in grounds {
                        assert_ne!(
                            fill,
                            color(&theme, ground),
                            "{label} at depth {depth}: the pill fill `{fill_name}` is the \
                             same colour as `{ground}`, so on that card it draws no pill"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn title_clears_aa_contrast_against_its_own_pill_fill() {
        const MIN_TEXT_CONTRAST: f32 = 4.5;
        for theme in [crate::token::light(), crate::token::dark()] {
            for (label, node, keys) in [
                ("read-only", tag("env", "prod"), vec!["label"]),
                (
                    "dismissible",
                    dismissible_tag("env", "prod"),
                    vec!["label", "dismiss"],
                ),
                (
                    "selectable",
                    selectable_tag("env", "prod", false),
                    vec!["label"],
                ),
                (
                    "with-avatar",
                    tag_with_avatar("env", "Ada", text("avatar", "A")),
                    vec!["label", "avatar"],
                ),
                ("status", tag_status("env", &ok_status()), vec!["label"]),
            ] {
                let pill_bg_name = node
                    .props
                    .tokens
                    .get("background")
                    .unwrap_or_else(|| panic!("{label}: pill binds a resting background"));
                let pill_bg = color(&theme, pill_bg_name.as_str());
                for key in keys {
                    let text_node = node
                        .children
                        .iter()
                        .find(|c| c.key.as_str() == key)
                        .unwrap_or_else(|| panic!("{label}: missing child {key}"));
                    let inks = inks(text_node);
                    assert!(!inks.is_empty(), "{label}: {key} binds an ink");
                    let opacity = text_node.props.opacity.unwrap_or(1.0);
                    for fg_name in inks {
                        let fg = color(&theme, fg_name.as_str()).faded(opacity).over(pill_bg);
                        let ratio = fg.contrast_ratio(pill_bg);
                        assert!(
                            ratio >= MIN_TEXT_CONTRAST,
                            "{label} {key} at {ratio:.2}:1 against {} fails AA \
                             {MIN_TEXT_CONTRAST}:1",
                            pill_bg_name.as_str()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_count_tag_is_a_short_pill_as_wide_as_its_digits() {
        let one = super::tag_count("n", 3);
        assert_eq!(one.constraints.vertical.max, Some(super::COUNT_TAG_HEIGHT));
        assert_eq!(
            one.constraints.horizontal.min,
            Some(super::COUNT_TAG_HEIGHT)
        );
        assert!(one.semantics.role.is_none(), "a count is not a control");
        let label = &one.children[0];
        assert_eq!(label.props.text.as_deref(), Some("3"));
    }
}
