//! Menubar: a horizontal strip of top-level menu labels, docked to a
//! window edge.
//!
//! Spec 009 T016. Shared row anatomy is [`menu_item`]. What differs from
//! [`super::menu`] and a context menu is the anchor, not the row.
//! A dropdown hangs off a sibling trigger ([`crate::tree::Anchor::Sibling`]).
//! A context menu sits at a point ([`crate::tree::Anchor::Point`]). A
//! menubar docks *inside* a window edge ([`crate::tree::Anchor::ViewportEdge`]):
//! a node anchor puts a surface outside the named edge, a viewport edge
//! puts it inside, because outside the window is nowhere
//! (`tree/props.rs`, `notification.rs`).
//!
//! [`Fit::Anchor`] is the other half of the dock. Without it the bar hugs
//! its labels and the page shows through beside it. That is the defect
//! the demo's status bar hit. With it the bar is as broad as the edge it
//! docks to (width on [`Edge::Top`] / [`Edge::Bottom`], height on
//! [`Edge::Left`] / [`Edge::Right`]). [`crate::tree::Align::Start`] is
//! the origin along that edge. Viewport-edge align is Start, Center, or
//! End. There is no Stretch on that enum. The stretch is the fit.
//!
//! Open menus are not this constructor. `items` are the top-level labels
//! (typically [`menu_item`]), a row of children. The fiber that owns the
//! surface under the bar records which label is open and mounts a
//! [`super::menu`] beside that label on the next `view`
//! (`contracts/view-fiber.md` §4.5).
//!
//! # Anatomy
//!
//! 1. Surface — [`NodeKind::Surface`] on [`Layer::Popup`], docked with
//!    [`Anchor::ViewportEdge`] `{ edge, align: Start, offset: None }`.
//!    [`Fit::Anchor`] spans the edge. [`Tip::Flush`]: a window edge has
//!    nothing to point a caret at. [`ClampRule::Shrink`] keeps the docked
//!    edge. [`InputPolicy::Passthrough`]: the bar is not dismissed and
//!    does not trap the page. It does not take focus; open menus are a
//!    different constructor.
//! 2. Fill [`SURFACE_RAISED`]. **No four-sided border.** One
//!    [`BORDER_SUBTLE`] rule on the edge that faces the page (under a
//!    top dock, over a bottom dock), because in the light themes
//!    `surface.raised` is the page's own white and the fill step alone
//!    leaves the bar with no edge. No radius: a window-edge strip is
//!    square. No overlay shadow: a full-bleed dock is not a floating
//!    card.
//! 3. Content — one horizontal `Stack` keyed `content`, children
//!    stretched on the cross axis, no gap. Callers pass the labels.

use super::list_box::ListBoxSize;
use super::menu::{MAX_INLINE, MIN_INLINE_ICONS, menu_at};
use super::stack;
use super::text::text;
use super::tokens::{
    BORDER_SUBTLE, CHROME_HOVER, CHROME_RULE, CHROME_SELECTED, CHROME_SIDE, SPACING_01, SPACING_02,
    SPACING_03, SURFACE_RAISED, TEXT_MUTED, TEXT_PRIMARY, TYPOGRAPHY_BODY_COMPACT, t,
};
use crate::geom::{Align as CrossAlign, Axis};
use crate::tree::{
    Align, Anchor, AxisConstraint, Behaviour, ClampRule, Constraints, Edge, Fit, FocusFigure,
    InputPolicy, InsetRefs, Intent, Interaction, Key, Layer, NodeKind, Phase, Props, Role,
    Semantics, TextWrap, Tip, ViewNode,
};

/// A horizontal bar of top-level menu labels, docked inside `edge`.
///
/// `label` is the accessible name of the bar (FR-058). `items` are the
/// labels themselves, typically [`menu_item`]; this constructor does not
/// inspect them and does not wrap an open [`super::menu`] around them.
///
/// [`Fit::Anchor`] makes the bar as broad as the edge it docks to. The
/// engine resolves that after placement, from the window's own extent
/// along the edge, because a constructor cannot know the window's width.
/// [`Fit::Content`] (the default) is the hugging-width defect: a docked
/// bar sitting at its labels' width with the page showing through beside
/// it. Offset is none: flush with the inside of the window.
#[must_use]
pub fn menubar(
    key: impl Into<Key>,
    label: impl Into<String>,
    edge: Edge,
    items: Vec<ViewNode>,
) -> ViewNode {
    let mut content = stack("content", Axis::Horizontal, None, items);
    content.props.align = Some(CrossAlign::Stretch);

    let mut node = ViewNode::new(NodeKind::Surface, key)
        .with_props(Props {
            layer: Some(Layer::Popup),
            anchor: Some(Anchor::ViewportEdge {
                edge,
                align: Align::Start,
                offset: None,
            }),
            clamp: Some(ClampRule::Shrink),
            input_policy: Some(InputPolicy::Passthrough),
            fit: Some(Fit::Anchor),
            tip: Some(Tip::Flush),
            takes_focus: Some(false),
            ..Props::default()
        })
        .child(content);
    node.props
        .tokens
        .insert("background".into(), t(SURFACE_RAISED));
    node.props
        .tokens
        .insert(inner_rule(edge).into(), t(BORDER_SUBTLE));
    // A body rule paints under the children, and the labels carry their
    // own fill, so the content stands `spacing-01` off the rule's side.
    node.props.padding = Some(inner_inset(edge));
    node.semantics = Semantics {
        role: Some(Role::List),
        label: Some(label.into()),
        ..Semantics::default()
    };
    node
}

/// The border slot on the side of a docked bar that faces the page: the
/// edge opposite the window edge it docks to.
fn inner_rule(edge: Edge) -> &'static str {
    match edge {
        Edge::Top => "border-bottom",
        Edge::Bottom => "border-top",
        Edge::Left => "border-right",
        Edge::Right => "border-left",
    }
}

/// `spacing-01` on the side of a docked bar that faces the page, nothing
/// elsewhere: the labels still run edge to edge along the bar.
fn inner_inset(edge: Edge) -> InsetRefs {
    let inset = Some(t(SPACING_01));
    match edge {
        Edge::Top => InsetRefs {
            bottom: inset,
            ..InsetRefs::default()
        },
        Edge::Bottom => InsetRefs {
            top: inset,
            ..InsetRefs::default()
        },
        Edge::Left => InsetRefs {
            right: inset,
            ..InsetRefs::default()
        },
        Edge::Right => InsetRefs {
            left: inset,
            ..InsetRefs::default()
        },
    }
}

/// [`menubar`] docked to [`Edge::Top`].
#[must_use]
pub fn menubar_top(
    key: impl Into<Key>,
    label: impl Into<String>,
    items: Vec<ViewNode>,
) -> ViewNode {
    menubar(key, label, Edge::Top, items)
}

/// A window's title row height: the reference editors' 30-unit menubar.
pub const MENUBAR_STRIP_HEIGHT: f32 = 30.0;

/// The widest a [`menubar_menu`] dropdown grows: an editor's menu carries a
/// long label and a chord on one row, wider than a Carbon menu's 288.
pub const MENUBAR_MENU_MAX_INLINE: f32 = 360.0;

const _: () = assert!(MENUBAR_MENU_MAX_INLINE > MAX_INLINE);

/// A menubar laid out **in flow**: a window's first row, the title row of
/// the reference editors, holding [`menubar_menu`] entries.
///
/// [`menubar`] docks a popup surface over the page, so the page runs under
/// it. A desktop editor's menubar is a row of the window instead: the work
/// area starts below it. This is that row. [`MENUBAR_STRIP_HEIGHT`] tall,
/// the frame's `chrome.side` fill, a `chrome.rule` hairline under it, and
/// the entries centred on one midline from the leading edge with a
/// `spacing-02` inset. `label` is the bar's accessible name (FR-058).
#[must_use]
pub fn menubar_strip(
    key: impl Into<Key>,
    label: impl Into<String>,
    items: Vec<ViewNode>,
) -> ViewNode {
    let mut node = stack(key, Axis::Horizontal, None, items);
    node.props.align = Some(CrossAlign::Center);
    node.props.padding = Some(InsetRefs {
        left: Some(t(SPACING_02)),
        right: Some(t(SPACING_02)),
        ..InsetRefs::default()
    });
    node.props
        .tokens
        .insert("background".into(), t(CHROME_SIDE));
    node.props
        .tokens
        .insert("border-bottom".into(), t(CHROME_RULE));
    node.constraints.vertical = AxisConstraint {
        min: Some(MENUBAR_STRIP_HEIGHT),
        max: Some(MENUBAR_STRIP_HEIGHT),
        priority: 0,
    };
    node.semantics = Semantics {
        role: Some(Role::List),
        label: Some(label.into()),
        ..Semantics::default()
    };
    node
}

/// One top-level entry of a menubar: its label as a quiet trigger, and
/// while `open` its dropdown hung flush under the label's leading edge.
///
/// ```text
/// entry    Stack ↓, keyed by the caller, expanded = open
/// ├ trigger  the label, spacing-03 inline, 22 tall, Role::Button, Toggle
/// └ menu     (open only) xs rows, Sibling "trigger", Bottom, Start,
///            fitted to its rows between 192 and 360
/// ```
///
/// The trigger has no fill at rest (the strip's own), `chrome.hover` under
/// the pointer and `chrome.selected` while open; the label goes from
/// `text.muted` to `text.primary` with either. Open is never shown by fill
/// alone: the dropdown is on screen and [`Semantics::expanded`] says so.
///
/// The application owns `open`, as it owns every menu's: a press toggles,
/// a pointer moving onto another entry while one is open switches to it,
/// Escape closes. `items` are menu rows ([`super::menu_item_with`],
/// [`super::menu_item_divider`]); the menu re-pins them to xs.
///
/// `reachable` says whether the label is a keyboard stop now. A desktop
/// menubar's labels are not Tab stops (`tabindex="-1"`): the bar is reached
/// by its own key (F10), and only then, or while a menu is open, do its
/// labels take focus. A bar whose labels were always stops would be the
/// first focusable of the window and take focus at start-up, and Tab would
/// walk seven labels before the document. The application owns it, with
/// `open`.
#[must_use]
pub fn menubar_menu(
    key: impl Into<Key>,
    label: impl Into<String>,
    open: bool,
    reachable: bool,
    items: Vec<ViewNode>,
) -> ViewNode {
    let label = label.into();
    let mut children = vec![menubar_trigger(&label, open, reachable)];
    if open {
        let mut menu = menu_at("menu", label, items, ListBoxSize::Xs);
        menu.props.fit = Some(Fit::Content);
        menu.constraints.horizontal = AxisConstraint {
            min: Some(MIN_INLINE_ICONS),
            max: Some(MENUBAR_MENU_MAX_INLINE),
            priority: 0,
        };
        children.push(menu);
    }
    let mut node = stack(key, Axis::Vertical, None, children);
    node.semantics.expanded = Some(open);
    node
}

/// The trigger a [`menubar_menu`] wears: its label, nothing else.
fn menubar_trigger(label: &str, open: bool, reachable: bool) -> ViewNode {
    let mut caption = text("label", label.to_owned());
    caption.props.style = Some(t(TYPOGRAPHY_BODY_COMPACT));
    caption.props.wrap = Some(TextWrap::Clip);
    let ink = if open { TEXT_PRIMARY } else { TEXT_MUTED };
    caption.props.tokens.insert("foreground".into(), t(ink));
    caption
        .props
        .tokens
        .insert("foreground@hover".into(), t(TEXT_PRIMARY));
    super::text::disabled_label_ink(&mut caption.props);
    let mut node = stack("trigger", Axis::Horizontal, None, vec![caption]);
    node.props.align = Some(CrossAlign::Center);
    node.props.padding = Some(InsetRefs {
        left: Some(t(SPACING_03)),
        right: Some(t(SPACING_03)),
        ..InsetRefs::default()
    });
    let rest = if open { CHROME_SELECTED } else { CHROME_SIDE };
    node.props.tokens.insert("background".into(), t(rest));
    node.props.tokens.insert(
        "background@hover".into(),
        t(if open { CHROME_SELECTED } else { CHROME_HOVER }),
    );
    let mut node = node
        .with_constraints(Constraints {
            vertical: AxisConstraint {
                min: Some(MENUBAR_TRIGGER_HEIGHT),
                max: Some(MENUBAR_TRIGGER_HEIGHT),
                priority: 0,
            },
            ..Constraints::default()
        })
        .interactive(
            Role::Button,
            label.to_owned(),
            if reachable {
                &[Interaction::Focus, Interaction::Click, Interaction::Hover]
            } else {
                &[Interaction::Click, Interaction::Hover]
            },
        )
        .with_behaviour(Behaviour {
            intent: Intent::Toggle,
            phase: Phase::OnRelease,
        })
        .owning_its_text()
        .with_focus_figure(FocusFigure::BarInside)
        .with_focus_quiet_on_press();
    node.semantics.expanded = Some(open);
    node
}

/// A menubar trigger's height: the reference editors' 22-unit label box,
/// centred in the 30-unit strip.
const MENUBAR_TRIGGER_HEIGHT: f32 = 22.0;

#[cfg(test)]
mod tests {
    use super::super::list_box::menu_item;
    use super::{menubar, menubar_top};
    use crate::component::tokens::{BORDER_SUBTLE, SPACING_01, SURFACE_RAISED};
    use crate::tree::{
        Align, Anchor, ClampRule, Edge, Fit, InputPolicy, Interaction, Layer, NodeKind, Role, Tip,
        ViewNode,
    };

    fn items() -> Vec<ViewNode> {
        vec![
            menu_item("file", "File"),
            menu_item("edit", "Edit"),
            menu_item("view", "View"),
        ]
    }

    fn child<'a>(node: &'a ViewNode, key: &str) -> &'a ViewNode {
        node.children
            .iter()
            .find(|c| c.key.as_str() == key)
            .map(|c| c.as_ref())
            .unwrap_or_else(|| panic!("missing child {key}"))
    }

    fn dock_of(node: &ViewNode) -> (Edge, Align) {
        match &node.props.anchor {
            Some(Anchor::ViewportEdge {
                edge,
                align,
                offset,
            }) => {
                assert_eq!(offset.as_ref(), None, "a menubar is flush with the window");
                (*edge, *align)
            }
            other => panic!("expected Anchor::ViewportEdge, got {other:?}"),
        }
    }

    #[test]
    fn menubar_docks_inside_the_named_viewport_edge_at_fit_anchor() {
        let node = menubar("app", "Application", Edge::Top, items());
        assert_eq!(node.kind, NodeKind::Surface);
        assert_eq!(node.semantics.role, Some(Role::List));
        assert_ne!(node.semantics.role, Some(Role::Dialog));
        assert_eq!(node.semantics.label.as_deref(), Some("Application"));
        assert!(node.interactions.is_empty());
        assert_eq!(node.props.layer, Some(Layer::Popup));
        assert_eq!(dock_of(&node), (Edge::Top, Align::Start));
        assert_eq!(
            node.props.fit,
            Some(Fit::Anchor),
            "Fit::Anchor spans the docked edge; Fit::Content hugs the labels"
        );
        assert_eq!(node.props.clamp, Some(ClampRule::Shrink));
        assert_eq!(node.props.tip, Some(Tip::Flush));
        assert_eq!(node.props.input_policy, Some(InputPolicy::Passthrough));
        assert_eq!(
            node.props.takes_focus,
            Some(false),
            "open menus are not this constructor"
        );
    }

    #[test]
    fn menubar_top_is_edge_top() {
        let node = menubar_top("app", "Application", items());
        assert_eq!(dock_of(&node), (Edge::Top, Align::Start));
        assert_eq!(node.props.fit, Some(Fit::Anchor));
        assert_eq!(
            node,
            menubar("app", "Application", Edge::Top, items()),
            "menubar_top is menubar at Edge::Top"
        );
    }

    #[test]
    fn chrome_is_raised_with_no_four_sided_border() {
        let node = menubar("app", "Application", Edge::Top, items());
        assert_eq!(
            node.props
                .tokens
                .get("background")
                .map(|name| name.as_str()),
            Some(SURFACE_RAISED)
        );
        assert!(
            !node.props.tokens.contains_key("border"),
            "no four-sided border on a menubar"
        );
        assert!(!node.props.tokens.contains_key("radius"));
        assert!(
            !node.props.tokens.contains_key("shadow"),
            "a full-bleed dock is not a floating card"
        );
        let padding = node.props.padding.as_ref().expect("the rule side is inset");
        assert!(
            padding.left.is_none() && padding.right.is_none() && padding.top.is_none(),
            "labels run edge to edge along the bar"
        );
    }

    /// The fill step is no edge in the light themes, where `surface.raised`
    /// is the page's own white: the bar draws one rule on the side that
    /// faces the page, and only that side.
    #[test]
    fn a_docked_bar_draws_one_rule_on_the_side_that_faces_the_page() {
        for (edge, inner) in [
            (Edge::Top, "border-bottom"),
            (Edge::Bottom, "border-top"),
            (Edge::Left, "border-right"),
            (Edge::Right, "border-left"),
        ] {
            let node = menubar("app", "Application", edge, items());
            let rules: Vec<&str> = ["border-top", "border-right", "border-bottom", "border-left"]
                .into_iter()
                .filter(|side| node.props.tokens.contains_key(*side))
                .collect();
            assert_eq!(rules, vec![inner], "{edge:?} dock");
            assert_eq!(
                node.props.tokens.get(inner).map(|name| name.as_str()),
                Some(BORDER_SUBTLE)
            );
            let padding = node.props.padding.as_ref().expect("an inset");
            let sides = [
                ("border-top", &padding.top),
                ("border-right", &padding.right),
                ("border-bottom", &padding.bottom),
                ("border-left", &padding.left),
            ];
            for (side, inset) in sides {
                let want = (side == inner).then_some(SPACING_01);
                assert_eq!(
                    inset.as_ref().map(|name| name.as_str()),
                    want,
                    "{edge:?} dock, {side}: the labels' fill stands off the rule"
                );
            }
        }
    }

    #[test]
    fn items_are_top_level_labels_not_open_menus() {
        let node = menubar("app", "Application", Edge::Top, items());
        let content = child(&node, "content");
        assert_eq!(content.kind, NodeKind::Stack);
        assert_eq!(content.props.axis, Some(crate::geom::Axis::Horizontal));
        assert!(
            content.children.iter().all(|c| c.kind != NodeKind::Surface),
            "open menus are not this constructor"
        );
        let file = child(content, "file");
        assert_eq!(file.semantics.role, Some(Role::Button));
        assert_eq!(file.semantics.label.as_deref(), Some("File"));
        assert_eq!(
            child(content, "edit").semantics.label.as_deref(),
            Some("Edit")
        );
        assert_eq!(
            child(content, "view").semantics.label.as_deref(),
            Some("View")
        );
    }

    #[test]
    fn a_strip_is_an_in_flow_row_thirty_tall_with_a_hairline_under_it() {
        let node = super::menubar_strip("bar", "Application menu", items());
        assert_eq!(
            node.kind,
            NodeKind::Stack,
            "a row of the window, not a popup"
        );
        assert_eq!(node.props.layer, None);
        assert_eq!(node.props.anchor, None);
        assert_eq!(
            node.constraints.vertical.min,
            Some(super::MENUBAR_STRIP_HEIGHT)
        );
        assert_eq!(
            node.constraints.vertical.max,
            Some(super::MENUBAR_STRIP_HEIGHT)
        );
        assert!(node.props.tokens.contains_key("border-bottom"));
        assert_eq!(node.semantics.label.as_deref(), Some("Application menu"));
        assert_eq!(node.children.len(), 3);
    }

    #[test]
    fn a_menu_entry_mounts_its_dropdown_only_while_open() {
        let shut = super::menubar_menu("file", "File", false, false, items());
        assert_eq!(shut.semantics.expanded, Some(false));
        assert_eq!(shut.children.len(), 1, "the trigger alone");
        let trigger = child(&shut, "trigger");
        assert_eq!(trigger.semantics.role, Some(Role::Button));
        assert_eq!(trigger.semantics.expanded, Some(false));
        assert!(
            !trigger.interactions.contains(&Interaction::Focus),
            "an idle bar's label is no Tab stop"
        );
        let reached = super::menubar_menu("file", "File", false, true, items());
        assert!(
            child(&reached, "trigger")
                .interactions
                .contains(&Interaction::Focus),
            "a reached bar's label takes focus"
        );

        let open = super::menubar_menu("file", "File", true, true, items());
        assert_eq!(open.semantics.expanded, Some(true));
        assert_eq!(child(&open, "trigger").semantics.expanded, Some(true));
        let menu = child(&open, "menu");
        assert_eq!(menu.kind, NodeKind::Surface);
        assert_eq!(menu.semantics.role, Some(Role::Overlay));
        assert_eq!(menu.props.fit, Some(Fit::Content), "fitted to its rows");
        assert_eq!(
            menu.constraints.horizontal.max,
            Some(super::MENUBAR_MENU_MAX_INLINE)
        );
        match &menu.props.anchor {
            Some(Anchor::Sibling {
                key, edge, align, ..
            }) => {
                assert_eq!(key.as_str(), "trigger");
                assert_eq!(*edge, Edge::Bottom);
                assert_eq!(*align, Align::Start);
            }
            other => panic!("hangs under the trigger: {other:?}"),
        }
    }

    #[test]
    fn every_edge_docks_inside_that_window_edge() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let node = menubar("app", "Application", edge, items());
            assert_eq!(dock_of(&node).0, edge, "{edge:?}");
            assert_eq!(node.props.fit, Some(Fit::Anchor), "{edge:?}");
        }
    }
}
