//! `text` and `heading` — the two non-interactive type components.

use std::sync::Arc;

use super::tokens::{
    TEXT_FAINT, TEXT_MUTED, TEXT_PRIMARY, TYPOGRAPHY_BODY, TYPOGRAPHY_HEADING,
    TYPOGRAPHY_HEADING_SM, TYPOGRAPHY_LABEL, t,
};
use crate::tree::{Key, NodeKind, Props, TextWrap, ViewNode};

/// The disabled ink of a label on a layer ground, on one home: [`TEXT_FAINT`].
///
/// Carbon's `$text-disabled` is `$text-primary` at 25% alpha, which measures
/// **1.31:1** against a light-theme layer, nowhere near the 4.5:1 a label
/// owes (spec 008 FR-023, closing spec 005 FR-010's named hole). The
/// treatment is fixed at the ink, not the threshold. Until 2026-12-01 the
/// ink was `text.muted`; the shell's menus showed that it sits too close to
/// `text.primary` to read as unavailable (dark 212 against 242). The
/// disabled label is now the furniture tone, a clear step under
/// `text.muted`, which still clears 4.5:1 on the grounds a label sits on:
/// `surface.base`, `surface.raised` and the row fills over them
/// (`disabled_ink_clears_the_floor_on_every_ground_it_is_bound_for`).
/// The measurements and the per-label verdicts live in
/// `specs/008-petra-carbon-variants/contracts/disabled.md`.
pub(crate) const DISABLED_TEXT: &str = TEXT_FAINT;

/// The disabled ink of a label on Carbon's `button-disabled` fill:
/// [`TEXT_MUTED`]. [`DISABLED_TEXT`] measures under 4.5:1 on that fill in
/// both themes, so a filled control that swaps to it (a primary button, a
/// contained tab, a content switcher's selected segment) keeps the muted
/// label; the fill swap is that control's disabled cue.
pub(crate) const DISABLED_TEXT_ON_FILL: &str = TEXT_MUTED;

/// The disabled partner every label-ink binding takes (SC-014's fix,
/// spec 008 FR-023): `foreground@disabled → text.faint` ([`DISABLED_TEXT`]).
///
/// Bound on every text leaf here rather than per component, because the rule
/// is "a disabled label is legible", not "this label is legible": the
/// alternative is forty-two copies of the same binding waiting to disagree.
/// Non-text marks do **not** take this binding: they keep Carbon's 25% fades
/// (`icon-disabled`, `icon-on-color-disabled`), which are decoration, not
/// reading matter ([`super::icon`]).
///
/// `pub(crate)` because the rule is bigger than [`text`]: an [`Input`]'s
/// value ink ([`super::field::valued`], `number_input`'s well, `search`'s)
/// and every other resting `foreground` binding needs the same partner, and
/// each duplicating the pair by hand is each a chance to drift from the
/// measured value.
pub(crate) fn disabled_label_ink(props: &mut Props) {
    props
        .tokens
        .insert("foreground@disabled".into(), t(DISABLED_TEXT));
}

/// [`disabled_label_ink`] for a label whose ground swaps to
/// `button-disabled` when disabled: `foreground@disabled → text.muted`
/// ([`DISABLED_TEXT_ON_FILL`]).
pub(crate) fn disabled_label_ink_on_fill(props: &mut Props) {
    props
        .tokens
        .insert("foreground@disabled".into(), t(DISABLED_TEXT_ON_FILL));
}

/// A run of body text.
///
/// Carries no role and no interactions: `crate::layout::default_role` gives
/// a plain text node none, and a node with no actions is outside
/// `ActionableNeedsRoleAndLabel`'s reach, so FR-058 has nothing to say about
/// it — the obligation is about what an *interactive* component cannot
/// omit, and `text` is not one.
pub fn text(key: impl Into<Key>, content: impl Into<String>) -> ViewNode {
    let mut props = Props {
        text: Some(content.into()),
        style: Some(t(TYPOGRAPHY_BODY)),
        ..Props::default()
    };
    props.tokens.insert("foreground".into(), t(TEXT_PRIMARY));
    disabled_label_ink(&mut props);
    ViewNode::new(NodeKind::Text, key).with_props(props)
}

/// [`text`] in label type, one line of a one-line bar. This is what
/// [`text`] becomes under
/// [`ControlSize::Compact`](crate::tree::ControlSize::Compact).
pub fn text_xs(key: impl Into<Key>, content: impl Into<String>) -> ViewNode {
    let mut node = text(key, content);
    node.props.style = Some(t(TYPOGRAPHY_LABEL));
    node
}

/// A section or page title.
///
/// `text`'s sibling in every way but one: the typography step it binds is
/// [`TYPOGRAPHY_HEADING`] instead of [`TYPOGRAPHY_BODY`]. Kept as two
/// functions rather than one with a `size` argument, so an author reaching
/// for "the big text" and "the normal text" finds two names rather than a
/// style value to pick — which is the whole point of a component library
/// over the primitives (FR-052).
pub fn heading(key: impl Into<Key>, content: impl Into<String>) -> ViewNode {
    let mut props = Props {
        text: Some(content.into()),
        style: Some(t(TYPOGRAPHY_HEADING)),
        ..Props::default()
    };
    props.tokens.insert("foreground".into(), t(TEXT_PRIMARY));
    disabled_label_ink(&mut props);
    ViewNode::new(NodeKind::Text, key).with_props(props)
}

/// Every text leaf under `node` restyled as `heading-compact-01`
/// ([`TYPOGRAPHY_HEADING_SM`]) in [`TEXT_PRIMARY`]: the type a table's
/// column header is set in (data table, slice-b:75; structured list,
/// slice-e anatomy 2). Shared by both tables so a caller can hand either
/// a bare [`text`] as a header cell and get the header's type without
/// knowing the token.
pub(crate) fn as_compact_heading(mut node: ViewNode) -> ViewNode {
    fn walk(node: &mut ViewNode) {
        if node.kind == NodeKind::Text {
            node.props.style = Some(t(TYPOGRAPHY_HEADING_SM));
            node.props
                .tokens
                .insert("foreground".into(), t(TEXT_PRIMARY));
            disabled_label_ink(&mut node.props);
            node.props.wrap = Some(TextWrap::Ellipsis);
        }
        for child in &mut node.children {
            walk(Arc::make_mut(child));
        }
    }
    walk(&mut node);
    node
}

/// Single-line truncation on every text leaf. A table cell that Wraps at
/// a dragged-narrow column stacks one glyph per line; Ellipsis keeps the
/// row's height.
pub(crate) fn ellipsis_text(node: &mut ViewNode) {
    if node.kind == NodeKind::Text {
        node.props.wrap = Some(TextWrap::Ellipsis);
    }
    for child in &mut node.children {
        ellipsis_text(Arc::make_mut(child));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::{ColorValue, ThemeId, TokenName, TokenValue, shipped};

    /// The text floor of SC-014 (`MIN_TEXT_CONTRAST`).
    const FLOOR: f32 = 4.5;

    fn color(id: ThemeId, name: &str) -> ColorValue {
        match shipped(id).value(&TokenName::new(name).unwrap()).unwrap() {
            TokenValue::Color(c) => *c,
            other => panic!("{name} is not a colour: {other:?}"),
        }
    }

    /// [`DISABLED_TEXT`] clears 4.5:1 on every ground a disabled label sits
    /// on (the page, the raised layer, and a row's hover fill over each),
    /// and [`DISABLED_TEXT_ON_FILL`] clears it on `button-disabled` over
    /// both grounds, in every shipped theme. [`DISABLED_TEXT`] does not
    /// clear it on that fill, which is why the second ink exists.
    #[test]
    fn disabled_ink_clears_the_floor_on_every_ground_it_is_bound_for() {
        for id in ThemeId::ALL {
            for ground_name in ["surface.base", "surface.raised"] {
                let ground = color(id, ground_name);
                let hover = color(id, "layer-hover").over(ground);
                let faint = color(id, DISABLED_TEXT);
                for (what, under) in [(ground_name, ground), ("layer-hover", hover)] {
                    let ratio = faint.over(under).contrast_ratio(under);
                    assert!(
                        ratio >= FLOOR,
                        "{id:?}: {DISABLED_TEXT} on {what} over {ground_name} is {ratio:.2}:1"
                    );
                }
                let fill = color(id, "button-disabled").over(ground);
                let muted = color(id, DISABLED_TEXT_ON_FILL)
                    .over(fill)
                    .contrast_ratio(fill);
                assert!(
                    muted >= FLOOR,
                    "{id:?}: {DISABLED_TEXT_ON_FILL} on button-disabled over {ground_name} is {muted:.2}:1"
                );
                let faint_on_fill = faint.over(fill).contrast_ratio(fill);
                // `--nocapture` prints the table `contracts/disabled.md` records.
                eprintln!(
                    "{id:?} over {ground_name}: faint {:.2}:1, faint on hover {:.2}:1, \
                     muted on fill {muted:.2}:1, faint on fill {faint_on_fill:.2}:1",
                    faint.over(ground).contrast_ratio(ground),
                    faint.over(hover).contrast_ratio(hover),
                );
                assert!(
                    faint_on_fill < FLOOR,
                    "{id:?}: {DISABLED_TEXT} now clears button-disabled ({faint_on_fill:.2}:1): \
                     the on-fill ink can go"
                );
            }
        }
    }
}
