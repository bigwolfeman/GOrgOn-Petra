//! A container that holds its overlays ([`Props::holds_overlays`]) grows by
//! the room its open overlays take; one that does not keeps them floating.
//!
//! `.agents/notes/implemented/architecture/2026-12-13-overlays-shown-at-rest-reserve-their-room.md`.
//! Every case compares placed rects from a real `petrify`, and the room is
//! read back from where the overlay landed, so a rule that reserved room on
//! the declared side while the ladder flipped the overlay to the other would
//! fail here.

use std::sync::Arc;

use gorgon_petra::frame::{PetrifiedFrame, TransitionActivity, Viewport, petrify};
use gorgon_petra::geom::{Axis, Rect, Size};
use gorgon_petra::layout::hold::MAX_ROOM_PASSES;
use gorgon_petra::testing::{Harness, MonoContent, NoRows, validated};
use gorgon_petra::token::ThemeMode;
use gorgon_petra::tree::{
    Align, Anchor, ClampRule, Edge, InputPolicy, Layer, NodeKind, Props, ViewNode,
};

const TRIGGER: Size = Size { w: 80.0, h: 30.0 };
const BUBBLE: Size = Size { w: 120.0, h: 60.0 };

fn block(key: &str, size: Size) -> ViewNode {
    let mut node = ViewNode::new(NodeKind::Spacer, key);
    node.constraints.horizontal.min = Some(size.w);
    node.constraints.horizontal.max = Some(size.w);
    node.constraints.vertical.min = Some(size.h);
    node.constraints.vertical.max = Some(size.h);
    node
}

fn bubble(edge: Edge) -> ViewNode {
    ViewNode::new(NodeKind::Surface, "bubble")
        .with_props(Props {
            layer: Some(Layer::Popup),
            anchor: Some(Anchor::Sibling {
                key: "trigger".into(),
                edge,
                align: Align::Start,
                offset: None,
            }),
            clamp: Some(ClampRule::Flip),
            input_policy: Some(InputPolicy::DismissOutside),
            ..Props::default()
        })
        .child(block("body", BUBBLE))
}

/// A page: `lead` tall of nothing, then a cell holding a trigger (and the
/// bubble, when `open`), then a block that comes after it. The cell sits
/// `indent` in from the window's left edge.
fn page(lead: f32, indent: f32, edge: Edge, open: bool, holds: bool) -> Arc<ViewNode> {
    let mut cell = ViewNode::new(NodeKind::Stack, "cell")
        .with_props(Props {
            axis: Some(Axis::Vertical),
            align: Some(gorgon_petra::geom::Align::Start),
            holds_overlays: holds.then_some(true),
            ..Props::default()
        })
        .child(block("trigger", TRIGGER));
    if open {
        cell = cell.child(bubble(edge));
    }
    let row = ViewNode::new(NodeKind::Stack, "row")
        .with_props(Props {
            axis: Some(Axis::Horizontal),
            align: Some(gorgon_petra::geom::Align::Start),
            spacing: gorgon_petra::testing::gap(0.0),
            ..Props::default()
        })
        .child(block("indent", Size::new(indent, 1.0)))
        .child(cell)
        .child(block("beside", Size::new(40.0, 20.0)));
    Arc::new(
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                spacing: gorgon_petra::testing::gap(0.0),
                ..Props::default()
            })
            .child(block("lead", Size::new(10.0, lead)))
            .child(row)
            .child(block("after", Size::new(100.0, 20.0))),
    )
}

fn viewport() -> Viewport {
    Viewport::new(Size::new(800.0, 600.0), ThemeMode::Dark)
}

/// One frame from `harness`, and the passes it took.
fn frame_in(
    harness: &mut Harness<MonoContent, NoRows>,
    tree: &ViewNode,
) -> (PetrifiedFrame, usize) {
    let mut ctx = harness.ctx();
    let frame = petrify(
        1,
        validated(tree),
        &mut ctx,
        viewport(),
        TransitionActivity::default(),
    );
    let passes = ctx.holding.passes;
    (frame, passes)
}

fn frame(tree: &ViewNode) -> (PetrifiedFrame, usize) {
    frame_in(&mut Harness::new(), tree)
}

fn rect(frame: &PetrifiedFrame, tail: &str) -> Rect {
    frame
        .placements
        .iter()
        .find(|p| p.id.ends_with(tail))
        .unwrap_or_else(|| panic!("`{tail}` is not placed"))
        .rect
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x - 0.01
        && inner.y >= outer.y - 0.01
        && inner.right() <= outer.right() + 0.01
        && inner.bottom() <= outer.bottom() + 0.01
}

/// `inner` is inside `outer` along `axis`: a holder makes room only along
/// its overlay's placement axis, and an overlay wider than its holder
/// reaches past it across that axis.
fn inside_along(inner: Rect, outer: Rect, axis: Axis) -> bool {
    match axis {
        Axis::Vertical => inner.y >= outer.y - 0.01 && inner.bottom() <= outer.bottom() + 0.01,
        Axis::Horizontal => inner.x >= outer.x - 0.01 && inner.right() <= outer.right() + 0.01,
    }
}

#[test]
fn an_overlay_that_does_not_opt_in_shifts_nothing_when_it_opens() {
    let (shut, shut_passes) = frame(&page(100.0, 200.0, Edge::Bottom, false, false));
    let (open, open_passes) = frame(&page(100.0, 200.0, Edge::Bottom, true, false));
    for tail in ["/cell", "/trigger", "/beside", "/after"] {
        assert_eq!(rect(&shut, tail), rect(&open, tail), "`{tail}` moved");
    }
    // It floats: the bubble hangs below the cell, over `after`.
    assert!(!inside(rect(&open, "/bubble"), rect(&open, "/cell")));
    assert_eq!((shut_passes, open_passes), (1, 1));
}

#[test]
fn a_holder_grows_by_its_open_overlay_and_what_follows_moves_down() {
    let (shut, _) = frame(&page(100.0, 200.0, Edge::Bottom, false, true));
    let (open, passes) = frame(&page(100.0, 200.0, Edge::Bottom, true, true));
    let cell = rect(&open, "/cell");
    let bubble = rect(&open, "/bubble");
    assert!(
        inside_along(bubble, cell, Axis::Vertical),
        "{bubble:?} leaves {cell:?}"
    );
    // Room is made below only: the cell is as wide as with the bubble shut,
    // and what sits beside it stays put.
    assert_eq!(cell.w, rect(&shut, "/cell").w);
    assert_eq!(rect(&open, "/beside"), rect(&shut, "/beside"));
    assert_eq!(rect(&open, "/trigger"), rect(&shut, "/trigger"));
    assert!(
        bubble.y >= rect(&open, "/trigger").bottom(),
        "the bubble kept its side"
    );
    assert_eq!(rect(&open, "/after").y, rect(&shut, "/after").y + BUBBLE.h);
    // One pass with no room, one with the room it read, which reads back.
    assert_eq!(passes, 2);
    // Shut, a holder is an ordinary container and is laid out once.
    assert_eq!(frame(&page(100.0, 200.0, Edge::Bottom, false, true)).1, 1);
}

#[test]
fn a_top_overlay_takes_room_above_and_pushes_its_trigger_down() {
    let (shut, _) = frame(&page(100.0, 200.0, Edge::Top, false, true));
    let (open, _) = frame(&page(100.0, 200.0, Edge::Top, true, true));
    let trigger = rect(&open, "/trigger");
    let bubble = rect(&open, "/bubble");
    assert!(inside_along(bubble, rect(&open, "/cell"), Axis::Vertical));
    assert!(
        bubble.bottom() <= trigger.y + 0.01,
        "the bubble stays above"
    );
    assert_eq!(trigger.x, rect(&shut, "/trigger").x);
    assert_eq!(trigger.y, rect(&shut, "/trigger").y + BUBBLE.h);
}

#[test]
fn a_left_overlay_takes_room_on_the_left_when_the_window_has_it() {
    let (shut, _) = frame(&page(100.0, 200.0, Edge::Left, false, true));
    let (open, _) = frame(&page(100.0, 200.0, Edge::Left, true, true));
    let trigger = rect(&open, "/trigger");
    let bubble = rect(&open, "/bubble");
    assert!(inside(bubble, rect(&open, "/cell")));
    assert!(
        bubble.right() <= trigger.x + 0.01,
        "the bubble stays on the left"
    );
    assert_eq!(trigger.x, rect(&shut, "/trigger").x + BUBBLE.w);
    assert_eq!(
        rect(&open, "/beside").x,
        rect(&shut, "/beside").x + BUBBLE.w
    );
}

/// The ladder still places against the window, and the room follows where
/// it put the overlay: a `Left` bubble on a trigger at the window's edge
/// flips right, and the cell grows on the right, not on the declared side.
#[test]
fn the_room_follows_the_side_the_ladder_chose() {
    let (shut, _) = frame(&page(100.0, 0.0, Edge::Left, false, true));
    let (open, _) = frame(&page(100.0, 0.0, Edge::Left, true, true));
    let trigger = rect(&open, "/trigger");
    let bubble = rect(&open, "/bubble");
    assert_eq!(trigger, rect(&shut, "/trigger"), "nothing grew on the left");
    assert!(
        bubble.x >= trigger.right() - 0.01,
        "the bubble flipped right"
    );
    assert!(inside(bubble, rect(&open, "/cell")));
    assert_eq!(
        rect(&open, "/beside").x,
        rect(&shut, "/beside").x + BUBBLE.w
    );
}

/// A frame depends on its inputs alone (`contracts/anchored-placement.md`
/// §7): a warm cache that ended the last frame with room in force answers
/// exactly what a cold one does, and closing the overlay gives the room back.
#[test]
fn a_frame_from_a_warm_cache_equals_a_cold_one_and_closing_gives_the_room_back() {
    let open = page(100.0, 200.0, Edge::Top, true, true);
    let shut = page(100.0, 200.0, Edge::Top, false, true);
    let mut harness = Harness::new();
    let (first, _) = frame_in(&mut harness, &open);
    let (second, _) = frame_in(&mut harness, &open);
    assert_eq!(first.placements, second.placements);
    assert_eq!(first.digest, second.digest);
    let (closed, _) = frame_in(&mut harness, &shut);
    let (cold, _) = frame(&shut);
    assert_eq!(closed.placements, cold.placements);
    assert_eq!(closed.digest, cold.digest);
    let (reopened, _) = frame_in(&mut harness, &open);
    assert_eq!(reopened.placements, first.placements);
}

/// Many holders, each with an overlay: every one settles inside the bound,
/// and none of the overlays lands on another.
#[test]
fn a_row_of_holders_settles_inside_the_bound_with_no_overlay_on_another() {
    let edges = [
        Edge::Top,
        Edge::Bottom,
        Edge::Left,
        Edge::Right,
        Edge::Bottom,
    ];
    let cells: Vec<ViewNode> = edges
        .iter()
        .enumerate()
        .map(|(i, edge)| {
            ViewNode::new(NodeKind::Stack, format!("cell{i}"))
                .with_props(Props {
                    axis: Some(Axis::Vertical),
                    holds_overlays: Some(true),
                    ..Props::default()
                })
                .child(block("trigger", TRIGGER))
                .child(bubble(*edge))
        })
        .collect();
    // Room is made only along a bubble's placement axis, so a bubble below
    // or above its trigger reaches past its cell across the row. The gap is
    // what it reaches, as a page leaves room between such cells.
    let mut row = ViewNode::new(NodeKind::Stack, "row").with_props(Props {
        axis: Some(Axis::Horizontal),
        align: Some(gorgon_petra::geom::Align::Start),
        spacing: gorgon_petra::testing::gap(BUBBLE.w - TRIGGER.w),
        ..Props::default()
    });
    for cell in cells {
        row = row.child(cell);
    }
    let tree = ViewNode::new(NodeKind::Stack, "page")
        .with_props(Props {
            axis: Some(Axis::Vertical),
            align: Some(gorgon_petra::geom::Align::Start),
            ..Props::default()
        })
        .child(block("lead", Size::new(10.0, 80.0)))
        .child(row);
    let (frame, passes) = frame(&tree);
    assert!((1..=MAX_ROOM_PASSES).contains(&passes));
    let bubbles: Vec<Rect> = frame
        .placements
        .iter()
        .filter(|p| p.id.ends_with("/bubble"))
        .map(|p| p.rect)
        .collect();
    assert_eq!(bubbles.len(), edges.len());
    for (i, a) in bubbles.iter().enumerate() {
        let cell = rect(&frame, &format!("/cell{i}"));
        let along = match edges[i] {
            Edge::Top | Edge::Bottom => Axis::Vertical,
            Edge::Left | Edge::Right => Axis::Horizontal,
        };
        assert!(
            inside_along(*a, cell, along),
            "bubble {i} {a:?} leaves {cell:?}"
        );
        for b in &bubbles[i + 1..] {
            assert!(!a.overlaps(*b), "{a:?} overlaps {b:?}");
        }
    }
}

/// A holder whose own size is pinned has no slack to spend: its content
/// keeps its natural size, and the next holder out makes the room, one
/// pass later. Before
/// this rule the pinned holder laid its content out in what the room left,
/// which was nothing, and the trigger was placed 0 by 0.
#[test]
fn a_pinned_holder_keeps_its_content_whole_and_the_next_holder_out_makes_the_room() {
    let pinned = |holds: bool| {
        let mut inner = ViewNode::new(NodeKind::Stack, "inner")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                holds_overlays: holds.then_some(true),
                ..Props::default()
            })
            .child(block("trigger", TRIGGER))
            .child(bubble(Edge::Bottom));
        inner.constraints.horizontal.min = Some(TRIGGER.w);
        inner.constraints.horizontal.max = Some(TRIGGER.w);
        inner.constraints.vertical.min = Some(TRIGGER.h);
        inner.constraints.vertical.max = Some(TRIGGER.h);
        let outer = ViewNode::new(NodeKind::Stack, "outer")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                holds_overlays: holds.then_some(true),
                ..Props::default()
            })
            .child(inner);
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(block("lead", Size::new(10.0, 100.0)))
            .child(outer)
            .child(block("after", Size::new(100.0, 20.0)))
    };
    let (floating, _) = frame(&pinned(false));
    let (held, passes) = frame(&pinned(true));
    let trigger = rect(&held, "/trigger");
    assert_eq!(
        trigger.size(),
        TRIGGER,
        "the pinned holder squeezed its content"
    );
    assert_eq!(trigger, rect(&floating, "/trigger"));
    assert_eq!(rect(&held, "/inner").size(), TRIGGER);
    let bubble = rect(&held, "/bubble");
    assert!(
        inside_along(bubble, rect(&held, "/outer"), Axis::Vertical),
        "{bubble:?} leaves the outer holder"
    );
    assert_eq!(
        rect(&held, "/after").y,
        rect(&floating, "/after").y + BUBBLE.h
    );
    assert_eq!(passes, 3, "one pass more for the pinned holder");
}

/// Nested holders that can both grow: the nearest one takes all the room,
/// the outer one takes none, and the frame settles in two passes.
#[test]
fn nested_holders_settle_with_the_room_on_the_inner_one() {
    let cell = |holds: bool| {
        let inner = ViewNode::new(NodeKind::Stack, "inner")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                holds_overlays: holds.then_some(true),
                ..Props::default()
            })
            .child(block("trigger", TRIGGER))
            .child(bubble(Edge::Bottom));
        let outer = ViewNode::new(NodeKind::Stack, "outer")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                holds_overlays: holds.then_some(true),
                ..Props::default()
            })
            .child(inner)
            .child(block("below", Size::new(10.0, 10.0)));
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(outer)
    };
    let (floating, _) = frame(&cell(false));
    let (held, passes) = frame(&cell(true));
    let bubble = rect(&held, "/bubble");
    assert!(inside_along(bubble, rect(&held, "/inner"), Axis::Vertical));
    // All of the room is the inner holder's: the outer one ends where its
    // content does, with no room of its own left over.
    assert_eq!(
        rect(&held, "/outer").h,
        rect(&floating, "/outer").h + BUBBLE.h
    );
    assert_eq!(
        rect(&held, "/below").y,
        rect(&floating, "/below").y + BUBBLE.h
    );
    assert_eq!(passes, 2);
}

/// A surface placed at a point on the page (a context menu) is held as a
/// node-anchored one is; a surface placed against the window (a modal) is
/// held by nothing and moves nothing.
#[test]
fn a_point_overlay_is_held_and_a_window_overlay_is_not() {
    let with = |anchor: Anchor| {
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(
                ViewNode::new(NodeKind::Stack, "cell")
                    .with_props(Props {
                        axis: Some(Axis::Vertical),
                        holds_overlays: Some(true),
                        ..Props::default()
                    })
                    .child(block("trigger", TRIGGER))
                    .child(
                        ViewNode::new(NodeKind::Surface, "bubble")
                            .with_props(Props {
                                layer: Some(Layer::Popup),
                                anchor: Some(anchor),
                                ..Props::default()
                            })
                            .child(block("body", BUBBLE)),
                    ),
            )
            .child(block("after", Size::new(100.0, 20.0)))
    };
    let (point, passes) = frame(&with(Anchor::Point { x: 20.0, y: 20.0 }));
    assert!(inside_along(
        rect(&point, "/bubble"),
        rect(&point, "/cell"),
        Axis::Vertical
    ));
    assert_eq!(passes, 2);
    let (modal, passes) = frame(&with(Anchor::Viewport));
    assert_eq!(
        rect(&modal, "/cell").size(),
        TRIGGER,
        "a modal grew its holder"
    );
    assert_eq!(rect(&modal, "/after").y, TRIGGER.h);
    assert_eq!(passes, 1);
}

/// A centred row of specimens, one with a menu held open below it: the row
/// grows, but every cell keeps the height it had with the menu shut, so
/// the triggers stay on one line. The room hangs off the cell's box instead of
/// being centred with it.
#[test]
fn a_centred_row_keeps_its_cells_on_one_line_when_one_holds_a_menu() {
    let row = |open: bool| {
        let mut held = ViewNode::new(NodeKind::Stack, "held")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                holds_overlays: Some(true),
                ..Props::default()
            })
            .child(block("trigger", TRIGGER));
        if open {
            held = held.child(bubble(Edge::Bottom));
        }
        let row = ViewNode::new(NodeKind::Stack, "row")
            .with_props(Props {
                axis: Some(Axis::Horizontal),
                align: Some(gorgon_petra::geom::Align::Center),
                ..Props::default()
            })
            .child(held)
            .child(block("tall", Size::new(40.0, 50.0)))
            .child(block("short", Size::new(40.0, 10.0)));
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(row)
            .child(block("after", Size::new(100.0, 20.0)))
    };
    let (shut, _) = frame(&row(false));
    let (open, passes) = frame(&row(true));
    // The bubble is wider than its trigger, and nothing moves for that:
    // room is made below it only. Nothing moves up or down either.
    for tail in ["/trigger", "/tall", "/short"] {
        assert_eq!(rect(&open, tail), rect(&shut, tail), "`{tail}` moved");
    }
    let bubble = rect(&open, "/bubble");
    assert!(
        inside_along(bubble, rect(&open, "/held"), Axis::Vertical),
        "{bubble:?} leaves its cell"
    );
    assert!(
        inside_along(bubble, rect(&open, "/row"), Axis::Vertical),
        "{bubble:?} leaves the row"
    );
    assert_eq!(rect(&open, "/after").y, bubble.bottom());
    assert_eq!(passes, 2);
}

/// A cell pinned narrower than its menu: the room it spends on the right
/// only narrows its box, and the menu reaches past its rect as far as
/// before. The cell keeps that room instead of asking for it again on top
/// of itself each pass, and the row out from it holds the menu.
#[test]
fn a_cell_pinned_narrower_than_its_menu_settles_and_the_row_holds_the_menu() {
    const CELL: f32 = 100.0;
    let tree = |holds: bool| {
        let mut cell = ViewNode::new(NodeKind::Stack, "cell")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                holds_overlays: holds.then_some(true),
                ..Props::default()
            })
            .child(block("trigger", TRIGGER))
            .child(bubble(Edge::Bottom));
        cell.constraints.horizontal.min = Some(CELL);
        cell.constraints.horizontal.max = Some(CELL);
        let row = ViewNode::new(NodeKind::Stack, "row")
            .with_props(Props {
                axis: Some(Axis::Horizontal),
                align: Some(gorgon_petra::geom::Align::Start),
                spacing: gorgon_petra::testing::gap(0.0),
                holds_overlays: holds.then_some(true),
                ..Props::default()
            })
            .child(cell)
            .child(block("beside", Size::new(40.0, 20.0)));
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(block("lead", Size::new(10.0, 100.0)))
            .child(row)
            .child(block("after", Size::new(100.0, 20.0)))
    };
    let (floating, _) = frame(&tree(false));
    let (held, passes) = frame(&tree(true));
    assert!(passes < MAX_ROOM_PASSES, "{passes} passes: the room crept");
    assert_eq!(rect(&held, "/cell").w, CELL);
    assert_eq!(rect(&held, "/trigger"), rect(&floating, "/trigger"));
    let bubble = rect(&held, "/bubble");
    assert_eq!(bubble.y, rect(&held, "/trigger").bottom());
    assert!(
        inside_along(bubble, rect(&held, "/row"), Axis::Vertical),
        "{bubble:?} leaves the row"
    );
    assert!(rect(&held, "/after").y >= bubble.bottom());
}

/// A held overlay is part of the page, and the page scrolls to show it: a
/// cell below the fold of a scroll keeps its menu at its trigger rather than
/// have the window's edge shift the menu up. Shifted, the menu would reach
/// above the cell, the cell would grow on top, the trigger would move down,
/// and the window's edge would shift the menu up again, every pass.
#[test]
fn a_held_overlay_below_the_fold_of_a_scroll_stays_at_its_trigger() {
    let scrolled = |holds: bool| {
        ViewNode::new(NodeKind::Scroll, "port")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                ..Props::default()
            })
            .child(Arc::unwrap_or_clone(page(
                900.0,
                200.0,
                Edge::Bottom,
                true,
                holds,
            )))
    };
    let (floating, _) = frame(&scrolled(false));
    let (held, passes) = frame(&scrolled(true));
    assert_eq!(passes, 2);
    let trigger = rect(&held, "/trigger");
    assert_eq!(trigger, rect(&floating, "/trigger"));
    let bubble = rect(&held, "/bubble");
    assert_eq!(
        bubble.y,
        trigger.bottom(),
        "the window's edge moved {bubble:?}"
    );
    assert!(inside_along(bubble, rect(&held, "/cell"), Axis::Vertical));
    assert_eq!(rect(&held, "/after").y, bubble.bottom());
}

/// The same row, with the holder one level inside the cell, under a title:
/// the cell holds no room of its own, and its titled box still lines up
/// with its neighbours (the Menu buttons page's combo and overflow cells).
#[test]
fn a_centred_row_lines_up_a_cell_whose_room_is_inside_it() {
    let row = |open: bool| {
        let mut pair = ViewNode::new(NodeKind::Stack, "pair")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                holds_overlays: Some(true),
                ..Props::default()
            })
            .child(block("trigger", TRIGGER));
        if open {
            pair = pair.child(bubble(Edge::Bottom));
        }
        let cell = |key: &str, last: ViewNode| {
            ViewNode::new(NodeKind::Stack, key)
                .with_props(Props {
                    axis: Some(Axis::Vertical),
                    align: Some(gorgon_petra::geom::Align::Start),
                    holds_overlays: Some(true),
                    ..Props::default()
                })
                .child(block(&format!("{key}-title"), Size::new(60.0, 16.0)))
                .child(last)
        };
        let row = ViewNode::new(NodeKind::Stack, "row")
            .with_props(Props {
                axis: Some(Axis::Horizontal),
                align: Some(gorgon_petra::geom::Align::Center),
                ..Props::default()
            })
            .child(cell("menu-cell", pair))
            .child(cell("plain-cell", block("plain", TRIGGER)));
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(row)
            .child(block("after", Size::new(100.0, 20.0)))
    };
    let (shut, _) = frame(&row(false));
    let (open, passes) = frame(&row(true));
    for tail in [
        "/menu-cell-title",
        "/plain-cell-title",
        "/trigger",
        "/plain",
    ] {
        assert_eq!(rect(&open, tail).y, rect(&shut, tail).y, "`{tail}` moved");
    }
    let bubble = rect(&open, "/bubble");
    assert!(
        inside(bubble, rect(&open, "/row")),
        "{bubble:?} leaves the row"
    );
    assert_eq!(rect(&open, "/after").y, bubble.bottom());
    assert_eq!(passes, 2);
}

/// A bubble wider than its cell, near the right edge of the card that holds
/// the row: the ladder keeps it below its trigger, and then shifts it left
/// until it fits the card's content box (floating-ui's `shift`). Nothing in
/// the card moves sideways to make it room, and the caret still points at
/// the trigger.
#[test]
fn a_held_bubble_shifts_across_to_fit_its_card_and_nothing_moves_sideways() {
    const PAD: f32 = 16.0;
    const CARD: f32 = 320.0;
    let tree = |open: bool| {
        let mut cell = ViewNode::new(NodeKind::Stack, "cell")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                holds_overlays: Some(true),
                ..Props::default()
            })
            .child(block("trigger", TRIGGER));
        if open {
            cell = cell.child(bubble(Edge::Bottom));
        }
        let row = ViewNode::new(NodeKind::Stack, "row")
            .with_props(Props {
                axis: Some(Axis::Horizontal),
                align: Some(gorgon_petra::geom::Align::Start),
                spacing: gorgon_petra::testing::gap(0.0),
                ..Props::default()
            })
            .child(block("indent", Size::new(200.0, 1.0)))
            .child(cell)
            .child(block("beside", Size::new(8.0, 20.0)));
        let mut card = ViewNode::new(NodeKind::Stack, "card")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                padding: Some(gorgon_petra::testing::gap_insets(
                    gorgon_petra::geom::Insets {
                        top: PAD,
                        right: PAD,
                        bottom: PAD,
                        left: PAD,
                    },
                )),
                holds_overlays: Some(true),
                ..Props::default()
            })
            .child(row);
        card.constraints.horizontal.min = Some(CARD);
        card.constraints.horizontal.max = Some(CARD);
        ViewNode::new(NodeKind::Stack, "page")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                align: Some(gorgon_petra::geom::Align::Start),
                ..Props::default()
            })
            .child(block("lead", Size::new(10.0, 40.0)))
            .child(card)
            .child(block("after", Size::new(100.0, 20.0)))
    };
    let (shut, _) = frame(&tree(false));
    let (open, passes) = frame(&tree(true));
    assert_eq!(passes, 2);
    let card = rect(&open, "/card");
    let trigger = rect(&open, "/trigger");
    let bubble = rect(&open, "/bubble");
    // The ladder's side stands: below the trigger.
    assert_eq!(bubble.y, trigger.bottom());
    // Unshifted it would start at the trigger's x, 216, and end at 336,
    // past the card's content edge at 304.
    assert_eq!(bubble.right(), card.right() - PAD, "not shifted to fit");
    assert!(inside(bubble, card), "{bubble:?} leaves {card:?}");
    for tail in ["/trigger", "/cell", "/beside"] {
        assert_eq!(
            rect(&open, tail).x,
            rect(&shut, tail).x,
            "`{tail}` moved sideways"
        );
    }
    assert_eq!(card.w, CARD);
    // The caret still points at the trigger's centre.
    let at = open
        .placements
        .iter()
        .position(|p| p.id.ends_with("/bubble"))
        .expect("the bubble is placed");
    let caret = open.content[at]
        .caret
        .expect("an anchored bubble draws a caret");
    assert_eq!(caret.tip_x, trigger.x + trigger.w / 2.0);
    assert!(caret.tip_x > bubble.x && caret.tip_x < bubble.right());
}
