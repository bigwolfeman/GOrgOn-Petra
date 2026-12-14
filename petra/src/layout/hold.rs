//! Overlay room: a container that holds the overlays it mounts
//! ([`crate::tree::Props::holds_overlays`]).
//!
//! An anchored `surface` measures zero in the flow
//! (`contracts/anchored-placement.md` §4b), so an open menu covers whatever
//! lies under it. A *holder* grows by how far its overlays reach past its own
//! box along each overlay's placement axis, and lays its content out in
//! what is left. The room is
//! padding the engine adds: every container that reads its padding reads it
//! through [`crate::layout::LayoutCtx::insets`], so a holder's room enters
//! its measurement and its placement through the one door its declared
//! padding already uses.
//!
//! # Which overlays, and which holders
//!
//! A surface placed against a spot on the page, a node or a point
//! ([`crate::tree::Anchor::on_the_page`]), is held by the nearest holder the
//! walk is inside when it places it, through any page-placed surface in
//! between, so a flyout open beside its open menu takes room too. A surface
//! placed against the window (a modal, a docked bar) is held by nothing, and
//! neither is anything it mounts.
//!
//! The nearest holder may not be able to grow: its parent can pin its size.
//! A holder spends its room only as far as its parent gave it slack
//! ([`spendable`]), so pinned content is never squeezed. A holder that could
//! not spend all it asked for passes its overlays on to the next holder
//! out, which makes the room one level up on the next pass. So does a
//! holder whose room bought nothing: its parent pinned its rect and left it
//! slack, so the room narrowed the box instead of growing it, and the
//! overlay still reaches past the rect. That holder keeps the room it asked
//! for rather than ask for the same reach again on top of it ([`futile`]).
//!
//! A held overlay is part of the page. Along an axis an enclosing `scroll`
//! scrolls, the window's edge does not bound it, it points at its anchor's
//! whole rect, and the clip over the outermost holder cuts it
//! ([`Holding::page_clip`], `overlay_surface::place`). A held point anchor
//! is a point on the page, not in the window: the walk takes the enclosing
//! scrolls' offsets off it. The page scrolls to show a held overlay, as it
//! does any other content, and its room does not change as the page
//! scrolls.
//!
//! # Room along the placement axis, a shift across it
//!
//! An overlay below or above its anchor takes room above and below only;
//! one beside its anchor takes room on its side, and below where it hangs
//! past the holder ([`Reach`]). Across its placement axis an overlay is
//! shifted instead, as floating-ui's `shift` follows `flip`: after the
//! ladder picks a side, the overlay slides along the cross axis until it
//! fits the content box of the outermost open holder, the card (down the
//! page, below the nearest holder's top) ([`Holding::boundary`]), and its
//! caret still points at its anchor. Room
//! across the placement axis would move the holder's controls sideways to
//! make room for a bubble, so the room a holder makes never moves a control
//! across any overlay's placement axis. An overlay wider than the card is
//! bounded by the window, as one nobody holds is. Across the row an overlay
//! may then reach over a neighbour; a page that shows overlays at rest
//! leaves its cells as wide as what they hold.
//!
//! # Where the room comes from
//!
//! From the overlays' placed rects, not from their declarations. The anchor
//! ladder still places every overlay against the window (unbounded along a
//! scrolling axis, above), flip and the window shift included, and the room
//! follows where it landed. A holder placed against
//! its own rect instead would always show the declared side, so a specimen of
//! the flip ladder could no longer flip; and a clamp to the holder would cut
//! an overlay down to whatever box the holder happened to have.
//!
//! A placed rect is only known after placement, so a frame that mounts a
//! holder is laid out more than once ([`settle`]): lay out with no room,
//! read how far each holder's overlays reach past its box, put that room in
//! force, lay out again, and stop when the room a pass reads is the room it
//! was laid out with. Growth can move a holder, and the ladder places against
//! the window, so in principle a room can change the side an overlay takes and
//! with it the room it needs. The pass count is therefore bounded by
//! [`MAX_ROOM_PASSES`], whatever the tree does.
//!
//! Every frame starts with no room in force. A room is never carried over
//! from the previous frame, because the side the ladder settles on can depend
//! on where the iteration started, and a frame may depend only on its own
//! inputs (`contracts/anchored-placement.md` §7).
//!
//! # What it costs a tree that holds nothing
//!
//! One `Option<bool>` read per measured and per placed container, and one
//! emptiness check per frame. A tree with no holder is laid out exactly once.

use std::collections::BTreeMap;

use crate::geom::{Axis, Insets, Rect};

/// The most layout passes one frame takes to settle its holders' rooms.
///
/// A holder that can grow settles in two: one pass with no room, one with
/// the room it read, which reads the same room back. Each holder that its
/// parent pins costs one pass more, the pass in which it passes its
/// overlays out. The headroom past that is for a room that moves an overlay
/// to another side.
pub const MAX_ROOM_PASSES: usize = 6;

/// One holder as the real placement walk met it.
#[derive(Clone, Debug, PartialEq)]
struct Held {
    /// Canonical id.
    id: String,
    /// The holder's own placed rect, room included.
    rect: Rect,
    /// The room in force for it: what it asked its parent for.
    asked: Insets,
    /// The room this pass laid it out with.
    room: Insets,
    /// The union of its overlays' placed rects, per placement axis
    /// ([`Reach`]), or `None` while it holds none on that axis.
    overlays: Reach,
}

/// A holder's overlays, split by the axis each was placed along: an
/// overlay below or above its anchor ([`Axis::Vertical`]) takes room above
/// and below only, and one beside it ([`Axis::Horizontal`]) left, right and
/// below. Across its placement axis an overlay is shifted to fit instead
/// ([`Holding::boundary`]), so a holder never moves its controls sideways to
/// make room for a bubble below them, nor down for one beside them. Room
/// below an overlay beside its anchor moves only what follows the holder,
/// as room below a bubble under its anchor does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reach {
    /// Overlays placed above or below their anchors.
    down: Option<Rect>,
    /// Overlays placed beside their anchors.
    beside: Option<Rect>,
}

impl Reach {
    fn add(&mut self, rect: Rect, axis: Axis) {
        let slot = match axis {
            Axis::Vertical => &mut self.down,
            Axis::Horizontal => &mut self.beside,
        };
        *slot = Some(slot.map_or(rect, |u| u.union(rect)));
    }
}

/// A holder the walk is inside.
#[derive(Clone, Debug, PartialEq)]
struct Open {
    id: String,
    /// Its placed rect, room included.
    rect: Rect,
    /// The clip in force over it.
    clip: Rect,
    /// Its declared padding: its content box is `rect` less this and less
    /// `room`.
    padding: Insets,
    /// The room in force for it: what it asked its parent for.
    asked: Insets,
    /// The room its content is laid out with in this walk: `asked`, or
    /// less when its parent gave it less slack ([`spendable`]).
    room: Insets,
    /// Its record in `held`, on the real walk only.
    record: Option<usize>,
}

/// What one placement pass learned about its holders, and how many passes
/// the last frame took.
///
/// Lives on [`crate::layout::LayoutCtx`]. The walk writes it: a holder opens
/// an entry when it is placed ([`Holding::enter`]) and each overlay under it
/// adds its rect to the nearest open holder's record ([`Holding::hold`]).
/// When that holder could not spend all the room it asked for (a parent
/// that pins its size), the overlay goes on to the next holder out, and so
/// on until one could. Only the real walk records; a harvest walk places a
/// pruned tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Holding {
    held: Vec<Held>,
    /// The holders the walk is inside, innermost last.
    open: Vec<Open>,
    /// How many layout passes the last frame took: 1 for a tree with no
    /// holder, never more than [`MAX_ROOM_PASSES`].
    pub passes: usize,
}

impl Holding {
    /// Forget the last pass's records. The pass count stays.
    pub fn begin(&mut self) {
        self.held.clear();
        self.open.clear();
    }

    /// Whether the last pass placed no holder at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// The walk is placing the holder `id` into `rect` under `clip`, with
    /// its declared `padding` and `asked` the room in force for it. Its
    /// content is laid out with no room until [`Holding::lay_out_with`] says
    /// how much it can spend. `record` is false on a harvest walk.
    pub fn enter(
        &mut self,
        id: String,
        rect: Rect,
        clip: Rect,
        padding: Insets,
        asked: Insets,
        record: bool,
    ) {
        let record = record.then(|| {
            self.held.push(Held {
                id: id.clone(),
                rect,
                asked,
                room: Insets::NONE,
                overlays: Reach::default(),
            });
            self.held.len() - 1
        });
        self.open.push(Open {
            id,
            rect,
            clip,
            padding,
            asked,
            room: Insets::NONE,
            record,
        });
    }

    /// Change the room the innermost open holder lays its content out with.
    pub fn lay_out_with(&mut self, room: Insets) {
        if let Some(open) = self.open.last_mut() {
            open.room = room;
            if let Some(at) = open.record {
                self.held[at].room = room;
            }
        }
    }

    /// The room the innermost open holder lays its content out with, when
    /// it is the holder `id`; `None` otherwise.
    #[must_use]
    pub fn laying_out(&self, id: &str) -> Option<Insets> {
        self.open
            .last()
            .filter(|open| open.id == id)
            .map(|open| open.room)
    }

    /// Whether the walk is inside a holder: an overlay placed on the page
    /// here is held.
    #[must_use]
    pub fn is_holding(&self) -> bool {
        !self.open.is_empty()
    }

    /// The clip in force over the outermost open holder: what a held
    /// overlay is cut by, as the page it is part of is (a `scroll` port, a
    /// clipped panel). `None` outside every holder.
    #[must_use]
    pub fn page_clip(&self) -> Option<Rect> {
        self.open.first().map(|open| open.clip)
    }

    /// The walk is done with the innermost open holder.
    pub fn leave(&mut self) {
        self.open.pop();
    }

    /// An overlay was placed at `rect`: the nearest open holder holds it,
    /// and so does each one out from there until one that spends all the
    /// room it asked for and is not [`futile`] for it. Nothing holds an
    /// overlay outside every holder. `axis` is the axis the overlay was
    /// placed along, which is the only axis it takes room on ([`Reach`]).
    pub fn hold(&mut self, rect: Rect, axis: Axis) {
        for open in self.open.iter().rev() {
            if let Some(at) = open.record {
                self.held[at].overlays.add(rect, axis);
            }
            if spends_all(open.room, open.asked)
                && futile(open.rect, open.room, rect, axis).is_none()
            {
                break;
            }
        }
    }

    /// The range along `axis` an overlay `extent` long is shifted to fit
    /// within, for an overlay placed across `axis`, as `(origin, length)`,
    /// or `None` when the window bounds it as before.
    ///
    /// Across the page ([`Axis::Horizontal`], for an overlay below or above
    /// its anchor): the content box of the outermost open holder, the card,
    /// when it is at least `extent` wide. That is the box the page lays out
    /// in, so the overlay lines up with the page's own content edge, and an
    /// overlay that fits beside its trigger keeps its declared alignment. A
    /// nearer holder is a tight box round one control, and fitting a
    /// dropdown into it would slide the dropdown off its trigger with the
    /// whole card empty beside it.
    ///
    /// Down the page ([`Axis::Vertical`], for an overlay beside its anchor):
    /// from the top of the nearest open holder's content box, without end.
    /// The overlay is shifted down rather than reach above its holder, where
    /// no room is made and it would cover what lies above; what it reaches
    /// below the holder is room below, which moves only what follows
    /// ([`Reach`]).
    #[must_use]
    pub fn boundary(&self, axis: Axis, extent: f32) -> Option<(f32, f32)> {
        let open = match axis {
            Axis::Horizontal => self.open.first(),
            Axis::Vertical => self.open.last(),
        }?;
        let content = open.rect.inset_edges(Insets {
            top: open.padding.top + open.room.top,
            right: open.padding.right + open.room.right,
            bottom: open.padding.bottom + open.room.bottom,
            left: open.padding.left + open.room.left,
        });
        match axis {
            Axis::Horizontal => {
                (content.w + 1.0 / 32.0 >= extent).then_some((content.x, content.w))
            }
            Axis::Vertical => Some((content.y, f32::INFINITY)),
        }
    }

    /// Set the open holders aside, for the content of a surface placed
    /// against the window: a modal or a docked bar is not on the page, and
    /// neither is anything it mounts.
    #[must_use]
    pub fn set_aside(&mut self) -> OpenHolders {
        OpenHolders(std::mem::take(&mut self.open))
    }

    /// Restore what [`Holding::set_aside`] took.
    pub fn restore(&mut self, open: OpenHolders) {
        self.open = open.0;
    }

    /// The room each holder needs, read off this pass: how far its overlays
    /// reach past the holder's own box (its rect less the room it was laid
    /// out with), on each side. Holders that need none are left out.
    #[must_use]
    pub fn needed(&self) -> BTreeMap<String, Insets> {
        let mut rooms: BTreeMap<String, Insets> = BTreeMap::new();
        for held in &self.held {
            let mut need = Insets::NONE;
            if let Some(reach) = held.overlays.down {
                let side = held.need(reach, Axis::Vertical);
                need.top = side.top;
                need.bottom = side.bottom;
            }
            if let Some(reach) = held.overlays.beside {
                let side = held.need(reach, Axis::Horizontal);
                need.left = side.left;
                need.right = side.right;
                need.bottom = need.bottom.max(side.bottom);
            }
            if need == Insets::NONE {
                continue;
            }
            // A holder placed twice under one id (a row template) takes the
            // larger reach on each side.
            let room = rooms.entry(held.id.clone()).or_default();
            room.top = room.top.max(need.top);
            room.right = room.right.max(need.right);
            room.bottom = room.bottom.max(need.bottom);
            room.left = room.left.max(need.left);
        }
        rooms
    }
}

impl Held {
    /// The room `reach` (the overlays placed along `axis`) needs on that
    /// axis's two sides, and below for an overlay beside its anchor
    /// ([`Reach`]): how far it reaches past the box (the rect less the room
    /// it was laid out with). The other sides are left at zero.
    fn need(&self, reach: Rect, axis: Axis) -> Insets {
        let own = self.rect.inset_edges(self.room);
        let mut need = Insets::NONE;
        match axis {
            Axis::Vertical => {
                need.top = settled(own.y - reach.y);
                need.bottom = settled(reach.bottom() - own.bottom());
            }
            Axis::Horizontal => {
                need.left = settled(own.x - reach.x);
                need.right = settled(reach.right() - own.right());
                need.bottom = settled(reach.bottom() - own.bottom());
            }
        }
        // A side whose room bought nothing keeps the room it asked for.
        // Asking for its reach past the box would ask for that room again on
        // top of itself, every pass (see `futile`), and asking for what it
        // spent would follow the slack its parent leaves it, which moves
        // whenever a holder further out takes room.
        if let Some(stuck) = futile(self.rect, self.room, reach, axis) {
            if stuck.top {
                need.top = self.asked.top;
            }
            if stuck.right {
                need.right = self.asked.right;
            }
            if stuck.bottom {
                need.bottom = self.asked.bottom;
            }
            if stuck.left {
                need.left = self.asked.left;
            }
        }
        need
    }
}

/// Whether `room` is all of `asked`, on every side, to the room's own
/// rounding.
fn spends_all(room: Insets, asked: Insets) -> bool {
    const SLACK: f32 = 1.0 / 32.0;
    room.top >= asked.top - SLACK
        && room.right >= asked.right - SLACK
        && room.bottom >= asked.bottom - SLACK
        && room.left >= asked.left - SLACK
}

/// The sides of a holder at `rect` laid out with `room`, on the two sides
/// of `axis` (the overlay's placement axis), where room is in force and
/// `overlay` still reaches past the holder's rect, or `None` when there is
/// no such side.
///
/// A holder grows by its room only when its parent lets it. When the
/// parent pins its rect, the room shrinks the box inside instead, and an
/// overlay anchored to that content reaches past the rect as far as it did
/// with no room. Its reach past the shrunken box is then the old reach plus
/// the room, and a holder that asked for that would ask for more on every
/// pass. On such a side the holder keeps its room and passes the overlay
/// out ([`Holding::hold`]), so a holder its parent pins settles one pass
/// after it first spends room, and the next holder out one pass after that.
fn futile(rect: Rect, room: Insets, overlay: Rect, axis: Axis) -> Option<Sides> {
    const SLACK: f32 = 1.0 / 32.0;
    let down = axis == Axis::Vertical;
    let sides = Sides {
        top: down && room.top > 0.0 && rect.y - overlay.y > SLACK,
        right: !down && room.right > 0.0 && overlay.right() - rect.right() > SLACK,
        bottom: room.bottom > 0.0 && overlay.bottom() - rect.bottom() > SLACK,
        left: !down && room.left > 0.0 && rect.x - overlay.x > SLACK,
    };
    (sides.top || sides.right || sides.bottom || sides.left).then_some(sides)
}

/// One flag per side of a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sides {
    top: bool,
    right: bool,
    bottom: bool,
    left: bool,
}

/// The holders a window-placed surface set aside ([`Holding::set_aside`]).
#[derive(Clone, Debug, PartialEq)]
pub struct OpenHolders(Vec<Open>);

/// The share of `room` a holder can spend when its parent gave it `given`
/// along one axis and its content needs `need` there: all of it when the
/// slack covers it, otherwise the slack, split between the two sides in
/// proportion. A holder whose parent pins its size spends nothing, so its
/// content is never squeezed to make room nobody granted.
#[must_use]
pub fn spendable(room: Insets, given: crate::geom::Size, need: crate::geom::Size) -> Insets {
    fn axis(lead: f32, trail: f32, given: f32, need: f32) -> (f32, f32) {
        let asked = lead + trail;
        let slack = (given - need).max(0.0);
        if asked <= slack || asked <= 0.0 {
            (lead, trail)
        } else {
            let share = slack / asked;
            (lead * share, trail * share)
        }
    }
    let (left, right) = axis(room.left, room.right, given.w, need.w);
    let (top, bottom) = axis(room.top, room.bottom, given.h, need.h);
    Insets {
        top,
        right,
        bottom,
        left,
    }
}

/// A reach as a room: none when the overlay stays inside, otherwise rounded
/// to a sixteenth of a unit, so float noise between two passes over the same
/// geometry reads as the same room and the iteration can see it settled.
fn settled(reach: f32) -> f32 {
    if !reach.is_finite() || reach <= 1.0 / 32.0 {
        0.0
    } else {
        (reach * 16.0).round() / 16.0
    }
}

/// Run `pass` until it reports settled, at most [`MAX_ROOM_PASSES`] times,
/// and answer its last output with the number of passes taken.
///
/// The bound is the termination proof: nothing `pass` does can make this
/// loop run more than [`MAX_ROOM_PASSES`] times. `pass` receives the 1-based pass number.
pub fn settle<T>(mut pass: impl FnMut(usize) -> (T, bool)) -> (T, usize) {
    let mut n = 1;
    loop {
        let (out, settled) = pass(n);
        if settled || n == MAX_ROOM_PASSES {
            return (out, n);
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Size;

    fn everywhere() -> Rect {
        Rect::new(-1.0e6, -1.0e6, 2.0e6, 2.0e6)
    }

    #[test]
    fn settle_stops_at_the_bound_when_the_room_never_settles() {
        let mut calls = 0;
        let (last, passes) = settle(|n| {
            calls += 1;
            // A room that flips between two values forever.
            (n % 2, false)
        });
        assert_eq!(passes, MAX_ROOM_PASSES);
        assert_eq!(calls, MAX_ROOM_PASSES);
        assert_eq!(last, MAX_ROOM_PASSES % 2);
    }

    #[test]
    fn settle_stops_at_the_first_settled_pass() {
        let (_, passes) = settle(|n| ((), n == 2));
        assert_eq!(passes, 2);
        let (_, passes) = settle(|_| ((), true));
        assert_eq!(passes, 1);
    }

    #[test]
    fn the_room_is_the_reach_past_the_box_less_the_room_already_in_force() {
        let mut holding = Holding::default();
        // A box at (100, 100) 50 by 40, laid out with 30 of room below.
        let room = Insets {
            bottom: 30.0,
            ..Insets::NONE
        };
        holding.enter(
            "/h".into(),
            Rect::new(100.0, 100.0, 50.0, 70.0),
            everywhere(),
            Insets::NONE,
            room,
            true,
        );
        holding.lay_out_with(room);
        // An overlay 20 left of the box and 30 below it.
        holding.hold(Rect::new(80.0, 148.0, 60.0, 22.0), Axis::Vertical);
        holding.leave();
        let rooms = holding.needed();
        // Placed below its anchor, it takes room below only: across, it is
        // shifted to fit, never given room.
        assert_eq!(
            rooms["/h"],
            Insets {
                bottom: 30.0,
                ..Insets::NONE
            }
        );
        // The same rect placed beside its anchor takes room on the left,
        // and below, where it reaches past the box laid out with no room
        // below; never above.
        let mut holding = Holding::default();
        holding.enter(
            "/h".into(),
            Rect::new(100.0, 100.0, 50.0, 70.0),
            everywhere(),
            Insets::NONE,
            room,
            true,
        );
        holding.lay_out_with(room);
        holding.hold(Rect::new(80.0, 148.0, 60.0, 22.0), Axis::Horizontal);
        holding.leave();
        assert_eq!(
            holding.needed()["/h"],
            Insets {
                left: 20.0,
                bottom: 30.0,
                ..Insets::NONE
            }
        );
    }

    #[test]
    fn the_nearest_holder_holds_an_overlay_and_a_short_one_passes_it_out() {
        let outer = Rect::new(0.0, 0.0, 100.0, 10.0);
        let inner = Rect::new(0.0, 0.0, 10.0, 10.0);
        let below = Rect::new(0.0, 10.0, 10.0, 5.0);
        // The inner holder spends what it asked for: the outer one holds
        // nothing.
        let mut holding = Holding::default();
        holding.enter(
            "/outer".into(),
            outer,
            everywhere(),
            Insets::NONE,
            Insets::NONE,
            true,
        );
        holding.enter(
            "/outer/inner".into(),
            inner,
            everywhere(),
            Insets::NONE,
            Insets::NONE,
            true,
        );
        holding.hold(below, Axis::Vertical);
        holding.leave();
        holding.leave();
        let rooms = holding.needed();
        assert_eq!(rooms.len(), 1);
        assert_eq!(rooms["/outer/inner"].bottom, 5.0);
        // The inner holder asked for 5 below and its parent gave it none:
        // the overlay goes on to the outer one.
        let asked = Insets {
            bottom: 5.0,
            ..Insets::NONE
        };
        let mut holding = Holding::default();
        holding.enter(
            "/outer".into(),
            outer,
            everywhere(),
            Insets::NONE,
            Insets::NONE,
            true,
        );
        holding.enter(
            "/outer/inner".into(),
            inner,
            everywhere(),
            Insets::NONE,
            asked,
            true,
        );
        holding.lay_out_with(Insets::NONE);
        holding.hold(below, Axis::Vertical);
        // Inside a modal: held by nothing.
        let open = holding.set_aside();
        holding.hold(Rect::new(500.0, 500.0, 10.0, 10.0), Axis::Vertical);
        holding.restore(open);
        holding.leave();
        holding.leave();
        let rooms = holding.needed();
        assert_eq!(rooms.len(), 2);
        assert_eq!(rooms["/outer/inner"].bottom, 5.0);
        assert_eq!(rooms["/outer"].bottom, 5.0);
        assert_eq!(rooms["/outer"].right, 0.0);
    }

    #[test]
    fn a_room_that_bought_nothing_stays_put_and_the_overlay_goes_out() {
        // A cell its parent pins at 10 tall holds a menu that reaches 40
        // below it. With 40 of room in force the cell's rect is still 10
        // tall: the room only shrank the box inside it.
        let row = Rect::new(0.0, 0.0, 400.0, 10.0);
        let cell = Rect::new(0.0, 0.0, 100.0, 10.0);
        let menu = Rect::new(0.0, 10.0, 100.0, 40.0);
        let room = Insets {
            bottom: 40.0,
            ..Insets::NONE
        };
        let mut holding = Holding::default();
        holding.enter(
            "/row".into(),
            row,
            everywhere(),
            Insets::NONE,
            Insets::NONE,
            true,
        );
        holding.enter(
            "/row/cell".into(),
            cell,
            everywhere(),
            Insets::NONE,
            room,
            true,
        );
        holding.lay_out_with(room);
        holding.hold(menu, Axis::Vertical);
        holding.leave();
        holding.leave();
        let rooms = holding.needed();
        // Not 80, which would ask for the room again on top of itself, and
        // 120 the pass after, and so on.
        assert_eq!(rooms["/row/cell"].bottom, 40.0);
        // The row holds what the cell could not.
        assert_eq!(rooms["/row"].bottom, 40.0);
    }

    #[test]
    fn the_boundary_across_is_the_card_and_down_is_the_nearest_holder() {
        let mut holding = Holding::default();
        let padding = Insets {
            top: 0.0,
            right: 16.0,
            bottom: 0.0,
            left: 16.0,
        };
        holding.enter(
            "/card".into(),
            Rect::new(0.0, 0.0, 400.0, 100.0),
            everywhere(),
            padding,
            Insets::NONE,
            true,
        );
        holding.enter(
            "/card/cell".into(),
            Rect::new(16.0, 0.0, 40.0, 40.0),
            everywhere(),
            Insets::NONE,
            Insets::NONE,
            true,
        );
        // Across, the card's content box, even for a bubble the cell could
        // hold; one wider than the card is bounded by the window.
        assert_eq!(
            holding.boundary(Axis::Horizontal, 30.0),
            Some((16.0, 368.0))
        );
        assert_eq!(
            holding.boundary(Axis::Horizontal, 60.0),
            Some((16.0, 368.0))
        );
        assert_eq!(holding.boundary(Axis::Horizontal, 500.0), None);
        // Down the page: from the nearest holder's top, without end.
        assert_eq!(
            holding.boundary(Axis::Vertical, 500.0),
            Some((0.0, f32::INFINITY))
        );
    }

    #[test]
    fn a_holder_given_no_slack_spends_none_of_its_room() {
        let room = Insets {
            top: 10.0,
            right: 0.0,
            bottom: 30.0,
            left: 0.0,
        };
        let pinned = spendable(room, Size::new(40.0, 40.0), Size::new(40.0, 40.0));
        assert_eq!(pinned, Insets::NONE);
        let free = spendable(room, Size::new(40.0, 80.0), Size::new(40.0, 40.0));
        assert_eq!(free, room);
        let half = spendable(room, Size::new(40.0, 60.0), Size::new(40.0, 40.0));
        assert_eq!((half.top, half.bottom), (5.0, 15.0));
    }

    #[test]
    fn a_harvest_walk_records_nothing() {
        let mut holding = Holding::default();
        holding.enter(
            "/h".into(),
            Rect::new(0.0, 0.0, 10.0, 10.0),
            everywhere(),
            Insets::NONE,
            Insets::NONE,
            false,
        );
        holding.hold(Rect::new(0.0, 10.0, 10.0, 5.0), Axis::Vertical);
        holding.leave();
        assert!(holding.is_empty());
        assert!(holding.needed().is_empty());
    }
}
