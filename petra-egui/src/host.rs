//! The eframe host: one pass per frame, and no frames at idle.
//!
//! The loop is deliberately small, because everything interesting happens in
//! `gorgon-petra`: translate this pass's platform events, route them through
//! the real input path, ask the application for a view tree, petrify it, paint
//! the result, and schedule the next frame only if something is still moving.
//!
//! egui's `Ui` is never constructed. The only egui surfaces used are a raw
//! layer painter, the font stack behind [`crate::text::GalleyShaper`], and the
//! event stream.
//!
//! # Where keyboard reachability lives (FR-025)
//!
//! [`Host`] owns the one [`FocusTree`] a running window has. Each pass
//! reconciles it with the frame just placed
//! ([`FocusTree::update`] — the vanished-focus rule) and writes the result to
//! `LayoutState::focused`, which is what [`gorgon_petra::input::route`] aims
//! every keyboard event with — and what
//! [`gorgon_petra::frame::PlacementSemantics::focused`] is projected from.
//! [`crate::focus_caret::FocusCaret`] interpolates the underline between
//! those targets; Tab and Shift+Tab are consumed here for traversal rather
//! than delivered to the application, unless focus sits inside a raw claim
//! (an editor or a terminal takes Tab as a key; Shift+Escape leaves it);
//! everything else is routed. That is the
//! whole of the wiring, and it is deliberately in the host: `gorgon-petra`
//! decides *what* focus does, this crate decides *when*.
//!
//! # Where the pointer lives (`contracts/interaction-state.md` §7)
//!
//! [`Host`] owns the one [`PointerState`] a running window has, beside the
//! focus tree and for the same reason: two facts — where the pointer is
//! between events, and which node grabbed it — cannot be recovered from a
//! frame, and `gorgon-petra` deliberately owns nothing that outlives one.
//! Each pass reconciles it with the frame just placed
//! ([`PointerState::reconcile`] — the vanished-capture rule and the hover
//! re-derivation) and writes the result to `LayoutState::hovered`,
//! `::pressed` and `::capture`, which is what
//! [`gorgon_petra::layout::semantics_of`] projects the five interaction-state
//! flags from.
//!
//! `hover` is **derived here and nowhere else**: an application that
//! re-derived it from a `Route::Pointer` would be running a second hit test
//! by a second owner, and the two drift the first time a surface overlaps
//! something (FR-009, R-A §7(a)).

mod contributions;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::{Context, Id, LayerId, Order};
use gorgon_petra::anim::{FrameDecision, TransitionRegistry, wants_frame};
use gorgon_petra::component::advance_ambient;
use gorgon_petra::component::registry::bound::ExpandedTree;
use gorgon_petra::focus::FocusTree;
use gorgon_petra::frame::{
    FrameCounter, PetrifiedFrame, TransitionActivity, Viewport, petrify, petrify_with_memo,
};
use gorgon_petra::geom::{Axis, Point, Rect, Scale, Size};
use gorgon_petra::input::{
    InputEvent, KeyCode, PointerButton, PointerRouting, PointerState, Route, RouteOutcome,
    TextSelection,
};
use gorgon_petra::layout::overlay_surface::{focus_taking_surfaces, surface_scopes};
use gorgon_petra::layout::reuse::{FrameMemo, ReuseStats};
use gorgon_petra::layout::{
    AnchorRects, ChangeSet, LayoutCtx, LayoutState, MeasureCache, PhaseProfile, RowExtents,
    RowSource, ScrollStack, TextRequest,
};
use gorgon_petra::semantic::{
    ContributionId, ContributionLedger, ContributionStatus, PushOutcome, contribution_key,
};
use gorgon_petra::token::{
    DesignToken, Presenter, StatusToken, Theme, ThemeSnapshot, TokenKind, TokenName, Vocabulary,
    standard_vocabulary,
};
use gorgon_petra::tree::{
    ApplyError, DirtyClass, HeldValues, PropKey, ResolvedTree, SlotChange, carries_bindings,
    land_batch,
};
use gorgon_petra::tree::{
    Behaviour, InputPolicy, InsetRefs, Intent, Interaction, KeyPath, NodeKind, Phase, Props,
    Registry, TextWrap, ValidatedTree, ViewNode, graft_shared, validate,
};

use crate::dispatch::{self, Claim, Dispatcher, InputDecision, KeymapEvent};
use crate::focus_caret::FocusCaret;
use crate::image::ImageSources;
use crate::input::EventTranslator;
use crate::paint::{
    CaretOverlay, CaretPicture, CustomPainters, PaintReport, caret_bands, caret_clip_limit,
    focused_caret_target, paint_caret_overlay, paint_frame_with_caret,
};
use crate::profile::{PassProfile, Stopwatch};
use crate::schedule::FrameMotion;
use crate::text::{CustomMeasurers, FontFaces, GalleyShaper, HostedContent, Typography};
use crate::text_rendering::{
    AtlasWatch, FontTuner, PassesOutOfRange, TextRendering, WithCoverage, bind_text_options,
};

/// The egui layer every Petra frame paints into.
///
/// One layer, not one per Petra z-band: Petra already put the placements in
/// paint order, and egui adds shapes to a layer in the order they arrive. Two
/// orderings would be one too many.
#[must_use]
pub fn petra_layer() -> LayerId {
    LayerId::new(Order::Background, Id::new("gorgon-petra"))
}

/// What a Petra application supplies to the host.
///
/// Deliberately three methods. State lives in the application (D-075), the
/// view tree is plain data, and the host neither owns nor inspects the state
/// — it only needs to know what changed, which is what `take_changes` is
/// for: [`Host::pass`] hands the answer straight to
/// [`gorgon_petra::layout::MeasureCache::apply`], which invalidates exactly
/// what the [`ChangeSet`] names, and every ancestor of it — an application
/// that returns [`ChangeSet::All`] because it has not been taught to track
/// ids is exactly as correct as, and exactly as slow as, invalidating
/// wholesale every frame. The method *takes* rather than reads: a change set
/// is drained by the frame that consumes it, so an application that reports
/// the same change twice pays twice, not that it goes unnoticed.
pub trait App: RowSource {
    /// The host's clock for the pass about to build a view, in seconds.
    ///
    /// The same `egui::InputState::time` the transition scheduler advances
    /// on, handed to the application before [`App::view`] on every pass
    /// that builds one. An application whose picture is a function of time
    /// — a spinner, a live plot — reads its phase from here and rebuilds
    /// the canvas that draws it, which is `contracts/draw-list.md` §8's rule
    /// for such a canvas: resubmit a new list each frame and declare
    /// `ambient`. No other clock reaches an application: an `Instant` read
    /// inside `view` would make two hosts disagree about when now is, and a
    /// driver could not step it.
    ///
    /// The default ignores the clock, for every application that draws
    /// nothing time-dependent.
    fn tick(&mut self, now: f64) {
        let _ = now;
    }
    /// The view tree for this frame.
    fn view(&mut self) -> ViewNode;
    /// Whether the next [`App::view`] would answer differently from the last
    /// one for a reason the host cannot see: state that moved outside input.
    ///
    /// A pass that only flies the focus caret paints the last picture and
    /// never asks for a view. An application whose tree reads what a pass
    /// just learned (where focus landed, a measured size) would show the old
    /// answer until the flight ended. Returning `true` makes the next pass
    /// build a view, and the application clears the condition in
    /// [`App::view`].
    ///
    /// The default is `false`, for an application whose tree changes only
    /// with input, its [`App::take_changes`] set, or its clock.
    fn view_is_stale(&self) -> bool {
        false
    }
    /// Handle one routed input event.
    ///
    /// `frame` is the frame `route` was computed against — the placements
    /// the hit test walked, with their rects. A route names a node; a
    /// gesture needs geometry: a `PointerMoved` delivered to a slider's
    /// handle under capture is a window position, and the value it names is
    /// that position along the *rail's* rect, which the route does not
    /// carry and the handle's own rect cannot give. Every drag an
    /// application will ever turn into a value goes through this argument
    /// (`gorgon_petra::component::slider_value_at` is the first). It is the
    /// whole frame rather than the routed node's rect because the rect an
    /// application needs is rarely the one that was hit.
    ///
    /// `None` exactly once: on the first pass, before any frame has been
    /// placed, when `route` is `Unrouted("no frame has been placed yet")`.
    /// Those events are still delivered rather than dropped — a silent drop
    /// is how a "the click did nothing" bug hides — and there is nothing
    /// to hand them with, so the type says so. A `Pointer` or `Keyboard`
    /// route always comes with `Some`.
    ///
    /// Read-only. The frame is the host's; an application that wants a
    /// different picture answers differently from [`App::view`].
    fn handle(&mut self, event: &InputEvent, route: &Route, frame: Option<&PetrifiedFrame>);
    /// What changed behind [`App::view`] since the last call, draining it in
    /// the same motion.
    ///
    /// The host grafts every new view onto the last one and finds the nodes
    /// that moved in the tree itself, and the engine does the same for a
    /// collection's rows. So this names only what neither can see: a node
    /// whose measured size depends on something outside the tree (a custom
    /// measurer reading shared state, say), or [`ChangeSet::All`] when that
    /// is unknown. An application whose every change is in its tree answers
    /// [`ChangeSet::in_tree`]. [`ChangeSet::None`] says more: nothing moved
    /// at all, so a caret flight may skip asking for a view.
    fn take_changes(&mut self) -> ChangeSet;
    /// A node's declared [`Behaviour`] fired.
    ///
    /// The routed event has just satisfied the [`Intent`]/[`Phase`] pair a
    /// node published, and this says which node and which pair. It is the
    /// *interpretation* of an event the application has already heard
    /// through [`App::handle`], never a replacement for it: a component that
    /// keeps its own state answers the raw event, and an application that
    /// has to tell somebody else — a Lua fiber that contributed the control,
    /// say — answers here.
    ///
    /// Called after [`App::handle`] has seen both the event and the gesture
    /// end it caused, at most once per event.
    ///
    /// The default ignores it, for every application that owns every control
    /// in its own tree and has nobody to report to.
    fn intent(&mut self, fired: &FiredIntent) {
        let _ = fired;
    }
    /// One interpreted input event, where it went, and why (spec 010
    /// FR-024's audit record).
    ///
    /// Called exactly once per event [`Host::deliver_input`] interprets —
    /// `raw`, `bound`, `intent` and `unrouted` all arrive here, pointer
    /// moves and text input included, so an application filters the classes
    /// it cares about rather than being handed a subset and wondering what
    /// it missed. [`InputDecision::class`] and [`InputDecision::reason`] are
    /// the trace line (`"raw: focus sits inside the raw claimant …"`).
    ///
    /// **An application that publishes bindings and does not override this
    /// has dead keys**: a matched binding consumes the event
    /// (`specs/010-input-routing/spec.md` FR-007), so the command's only
    /// path to the application is this method. The default ignores the
    /// record for applications that publish no bindings and have nothing to
    /// dispatch — which is every fixture that only clicks and types.
    fn decided(&mut self, decision: &InputDecision) {
        let _ = decision;
    }
    /// Tab (`step` is 1) or Shift-Tab (`step` is -1) moved focus from
    /// `from` to `to`, two node ids. The host consumes traversal keys, so
    /// this is the only way an application learns that a move came from
    /// the keyboard walk and not from a click.
    ///
    /// An application that builds only the visible part of a long
    /// container hears here that the walk left it at an edge, and can
    /// bring the next part into view and ask for focus there
    /// ([`App::focus_request`]). The default ignores the move.
    fn traversed(&mut self, from: Option<&str>, to: Option<&str>, step: isize) {
        let _ = (from, to, step);
    }
    /// A binding-table event the last [`Host::pass`] produced: a conflict
    /// refusal (FR-010) or an operator displacement (FR-011).
    ///
    /// These are returned as values rather than logged anywhere
    /// (`gorgon-petra` has no logger and should not grow one), so the
    /// application is the one that writes its trace. **A caller that drops
    /// them has made a visible choice rather than inherited a default** —
    /// the default is that ignore, and it is stated here so it cannot be
    /// inherited silently.
    fn keymap_event(&mut self, event: &KeymapEvent) {
        let _ = event;
    }
    /// Close every surface named in `ids`, each an
    /// [`InputPolicy::DismissOutside`] surface a press landed outside of.
    ///
    /// The engine is retained and the application owns the view tree, so the
    /// host cannot close anything itself — it can only report the request and
    /// let the next [`App::view`] answer differently. Called before
    /// [`App::handle`] sees the press that caused it, which is the order a
    /// user perceives: the menu shuts, then the click lands on whatever was
    /// behind it.
    ///
    /// The default is to ignore dismissals, for the applications that declare
    /// no `DismissOutside` surface and would otherwise be made to write an
    /// empty method.
    fn dismissed(&mut self, ids: &[String]) {
        let _ = ids;
    }
    /// Keyboard focus moved to `focused`, or to nothing when `None`.
    ///
    /// Focus is the host's (`contracts/interaction-state.md` §1): the focus
    /// tree owns it, the painter draws its ring from the published
    /// projection, and an application never asks for it. What an
    /// application does own is the tree, and some of the tree is a fact
    /// about focus — a Carbon tooltip is revealed on focus as well as on
    /// hover, and the bubble is a node only the application can mount. No
    /// routed event carries "focus arrived": Tab never reaches
    /// [`App::handle`], and a click that seats focus is routed as a click.
    /// So the host reports the move here, from the one place it publishes
    /// it, and the application answers on its next [`App::view`].
    ///
    /// Called once per change, never per pass, and only after the move is
    /// already the host's own state: reading focus back through the
    /// projection during this call returns `focused`.
    ///
    /// The default ignores it, for the applications whose trees do not
    /// depend on where focus is — which is most of them.
    fn focus_changed(&mut self, focused: Option<&str>) {
        let _ = focused;
    }

    /// A theme the application wants published, taken and cleared.
    ///
    /// Asked once at the top of every [`Host::pass`], before anything reads
    /// the registry, so the tree this pass builds is validated and resolved
    /// against the theme the application just asked for rather than the one
    /// before it.
    ///
    /// The host publishes rather than the application because the
    /// [`Presenter`] lives here: an application that held its own handle to
    /// it could publish mid-frame, between the validation and the resolve,
    /// which is the one window `rebind_theme_if_stale` exists to close.
    ///
    /// The default asks for nothing, which is every application whose theme
    /// is chosen outside it.
    fn theme_request(&mut self) -> Option<Theme> {
        None
    }

    /// The whole-window zoom factor the application wants: `1.0` is 100%.
    ///
    /// Asked once at the top of every [`Host::pass`]. When the answer differs
    /// from the context's zoom factor the host calls
    /// `egui::Context::set_zoom_factor`, which egui applies from the next
    /// pass, so the tree that pass builds is measured at the new scale. The
    /// host asks for the same reason it asks [`Self::theme_request`]: it owns
    /// the `Context`, and an application that held one could change the scale
    /// in the middle of a pass. An answer that is not finite and positive is
    /// ignored.
    ///
    /// The default asks for nothing, which leaves the zoom where the window
    /// and the platform put it.
    fn zoom_request(&mut self) -> Option<f32> {
        None
    }

    /// The text rendering the application wants in place of the theme's
    /// ([`crate::text_rendering::TextRendering`]), typically from a user
    /// setting.
    ///
    /// Asked once at the top of every [`Host::pass`] and handed to
    /// [`Host::set_text_rendering`], which does nothing when the answer is
    /// the one already in force, so an application may answer the same value
    /// every pass. An answer out of range is refused there and leaves the
    /// rendering as it was; debug builds assert, because a settings store
    /// that validated its range cannot produce one.
    ///
    /// The default asks for nothing, which draws with the theme's coverage
    /// curve and the default hinting.
    fn text_rendering_request(&mut self) -> Option<crate::text_rendering::TextRendering> {
        None
    }

    /// Text the application wants put on the system clipboard, taken and
    /// cleared.
    ///
    /// Asked once per pass, right after the input for that pass has been
    /// delivered, so a press handled this pass copies on this pass.
    ///
    /// The host asks because the clipboard is the *window's*, not the
    /// application's: `egui::Context::copy_text` is the only path to it and
    /// an application that held a `Context` would be holding the host's own
    /// handle to the backend. A Copy button with nowhere to put its string is
    /// how catalog row 6 shipped a control that looked like it worked.
    ///
    /// The default copies nothing.
    fn clipboard_request(&mut self) -> Option<String> {
        None
    }

    /// Whether this application wants the system clipboard pasted, taken
    /// and cleared: a Paste row of a menu, which has no keystroke of its
    /// own for the window to turn into a paste.
    ///
    /// Asked once per pass with [`App::clipboard_request`]. The host asks
    /// the window for the clipboard; its text arrives on a later pass as
    /// `InputEvent::Paste`, to whatever holds focus then.
    ///
    /// The default asks for nothing.
    fn paste_request(&mut self) -> bool {
        false
    }

    /// The picture of the pointer this pass, or `None` for the window's
    /// arrow: a hand while a press would open a link under the pointer.
    ///
    /// Asked once per pass, after the pass's input, and shown until the
    /// next pass asks again ([`Host::pointer_icon`] reads what was shown).
    /// The default names none.
    fn pointer_icon(&self) -> Option<gorgon_petra::input::PointerIcon> {
        None
    }

    /// A host-clock time this application wants another pass at, in the
    /// seconds [`App::tick`] is handed.
    ///
    /// Asked once per pass, right after the clock is delivered. `None` means
    /// "ask me nothing", which is every application that draws nothing on a
    /// deadline.
    ///
    /// # Why this exists, and why it is not `ambient`
    ///
    /// `contracts/animation.md` §"Frame scheduling" lists four reasons a
    /// frame is scheduled: input, a change set, a viewport change, and
    /// motion. A picture that is a function of the clock but is **not**
    /// moving is none of the four, and it had no way to ask. Catalog row 6's
    /// copy feedback is the first: it says `"Copied!"` for two seconds and
    /// then stops, and nothing about it is a transition — Carbon's is a DOM
    /// node with a `setTimeout` on it, not an animation
    /// (`@carbon/react/lib/components/Copy/Copy.js:37`).
    ///
    /// Without this the message appears on the pass that handled the press
    /// and stays up until the operator's *next* input, whatever it is and
    /// whenever it comes, because an idle Petra window paints nothing (SC-002).
    /// [`crate::tree::ViewNode::with_ambient`] would keep the frames coming,
    /// but `ambient` means *deliberately endless* and is excluded from
    /// settle: a driver waiting for this window to settle would be told it
    /// already had while a two-second message was still counting down.
    ///
    /// A deadline is neither, so it is its own answer: one frame, at a stated
    /// time, and then the window goes back to sleep. SC-002 is intact because
    /// the pass that wakes finds the deadline passed and asks for nothing
    /// more.
    ///
    /// A time already gone asks for the next frame the pump can give. A time
    /// that is not finite is ignored rather than passed to
    /// `std::time::Duration::from_secs_f64`, which would panic.
    ///
    /// **One honest limit.** A pass that reuses the last frame to fly the
    /// focus caret returns before the clock is delivered, so it does not ask
    /// this either. That pass only happens while the caret is moving, which
    /// is already requesting frames of its own, and the first pass after it
    /// re-arms the deadline.
    fn wake_at(&mut self) -> Option<f64> {
        None
    }

    /// Files the window is handing the application, by path.
    ///
    /// One door, two sources. A file dropped on the window arrives here, and
    /// so does a file the operator picked from the system dialog
    /// ([`App::file_request`]) — the application cannot tell them apart, and
    /// should not need to: both mean "the operator chose this file".
    ///
    /// **Paths, never bytes and never a handle.** `egui` delivers a drop as
    /// an `Arc<dyn DroppedFile>` that can read its own contents; letting that
    /// cross would put host I/O inside an application and make
    /// `gorgon-petra`'s tree depend on a file system. A path is a name, and
    /// naming is all this seam is for. An application that wants the bytes
    /// opens the path itself, where its own error handling lives.
    ///
    /// Read in [`Host::pass`] rather than in the `eframe` layer, for
    /// [`App::clipboard_request`]'s reason turned around: the `eframe` hook
    /// only runs under a real window, and the testkit driver steps
    /// `Host::pass` directly. A drop read anywhere else could never be tested
    /// headlessly, and an untested seam is one that works until the day it is
    /// needed.
    fn files_dropped(&mut self, paths: &[std::path::PathBuf]) {
        let _ = paths;
    }

    /// A system file dialog the application wants opened, taken and cleared.
    ///
    /// Asked once per pass right after [`App::clipboard_request`], and for
    /// the same reason: the press that produced the request has already been
    /// delivered this pass, so a click on the drop zone opens the dialog on
    /// the pass that handled the click.
    ///
    /// The host answers through [`App::files_dropped`], not through a return
    /// value, because a dialog is not a function call — the operator may
    /// browse for a minute, or cancel. `None` is the answer for "no dialog",
    /// and cancelling is the answer that never arrives.
    fn file_request(&mut self) -> Option<FilePick> {
        None
    }

    /// The window was asked to close: its close button, the window manager,
    /// or a quit shortcut the platform owns. Answer `false` to keep the
    /// window open; the host then cancels the close
    /// (`egui::ViewportCommand::CancelClose`) on the same pass, and the
    /// application asks its own question (unsaved work, say) and closes
    /// later through [`App::close_request`].
    ///
    /// Asked on the pass whose input carries the request, after that input
    /// is delivered. The default lets every close through.
    fn close_requested(&mut self) -> bool {
        true
    }

    /// Whether the application asks for its window to close now, taken and
    /// cleared: an Exit command, or the answer to the question
    /// [`App::close_requested`] held the window open for. Asked once per
    /// pass after input; `true` sends `egui::ViewportCommand::Close`, which
    /// raises a close request the application then lets through.
    ///
    /// The default asks for nothing.
    fn close_request(&mut self) -> bool {
        false
    }

    /// A target the application wants a scroll to show, taken and cleared.
    ///
    /// Asked once per pass, right after input. The host resolves the request
    /// against the frame on screen with [`PetrifiedFrame::reveal`] and writes
    /// the scroll offset that answers it. A target the frame does not place
    /// yet (a file whose lines have not arrived, a collection with no rows)
    /// stays pending and is tried against every frame placed after it, until
    /// it resolves or a newer request replaces it. So an application asks
    /// once, when it decides, and never has to know when the rows land.
    ///
    /// The host asks because the offsets are the host's: the wheel, the
    /// scrollbar and focus stepping write them, and an application that wrote
    /// them too would race all three.
    ///
    /// The default asks for nothing.
    fn scroll_request(&mut self) -> Option<gorgon_petra::frame::ScrollRequest> {
        None
    }

    /// A scroll the application wants moved by a distance, taken and cleared.
    ///
    /// For a key the application handles that scrolls, such as an arrow on a
    /// focused code view. Asked once per pass beside [`App::scroll_request`]
    /// and resolved against the frame on screen: a target that frame does not
    /// place is dropped, since a step has no meaning later. The offsets stay
    /// the host's: the step goes through the same clamp the wheel does.
    ///
    /// The default asks for nothing.
    fn scroll_by_request(&mut self) -> Option<gorgon_petra::frame::ScrollBy> {
        None
    }

    /// A node the application wants focused, taken and cleared.
    ///
    /// For a widget whose own model owns the focused row: a tree or a list
    /// that moves its focus on arrow keys the application handles. Asked once
    /// per pass beside [`App::scroll_request`]. A target the frame does not
    /// place yet stays pending and lands on the first frame that places it,
    /// so a row off screen takes focus once a scroll request has brought it
    /// on. A newer request replaces an older one.
    ///
    /// The default asks for nothing.
    fn focus_request(&mut self) -> Option<gorgon_petra::frame::FocusTarget> {
        None
    }

    /// The focused node `vanished` is not in `frame`, the frame this pass
    /// placed. Answer where focus goes instead, or `None` to keep the
    /// vanished-focus rule's pick (`gorgon_petra::focus`).
    ///
    /// The rule knows only the order of the frame before. An application
    /// often knows the node that *replaced* the one that went: an editor
    /// that swaps its document rebuilds its code view under a new id, and
    /// the rule's "next focusable that still exists" is then whatever comes
    /// after the editor, such as a status bar button. The answer lands on
    /// this pass, after the rule and before focus is published, so the
    /// rule's pick never reaches [`App::focus_changed`] or the picture. A
    /// target `frame` does not place, or one outside an open modal, is
    /// ignored and the rule's pick stands.
    ///
    /// The default keeps the rule.
    fn focus_vanished(
        &mut self,
        vanished: &str,
        frame: &PetrifiedFrame,
    ) -> Option<gorgon_petra::frame::FocusTarget> {
        let _ = (vanished, frame);
        None
    }
}

/// What an application wants a system file dialog to ask for.
///
/// Deliberately small. What Carbon's `FileUploader` exposes that a dialog can
/// honour is here (`accept`, `multiple`) and nothing that it cannot: there is
/// no "start in this directory", because the XDG portal does not promise to
/// honour one and a field a host may silently ignore is a field that lies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePick {
    /// Whether the operator may choose more than one file.
    pub multiple: bool,
    /// Extensions to offer, without the dot — `["ndjson", "json"]`. Empty
    /// offers every file. This is Carbon's `accept` prop, which is a hint to
    /// the dialog and never a guarantee: a portal may hand back a path
    /// outside the list, so an application still has to check what it got.
    pub extensions: Vec<String>,
}

/// egui's picture for a [`gorgon_petra::input::PointerIcon`].
fn egui_cursor(icon: gorgon_petra::input::PointerIcon) -> egui::CursorIcon {
    use gorgon_petra::input::PointerIcon;
    match icon {
        PointerIcon::Default => egui::CursorIcon::Default,
        PointerIcon::PointingHand => egui::CursorIcon::PointingHand,
        PointerIcon::Text => egui::CursorIcon::Text,
        PointerIcon::ResizeHorizontal => egui::CursorIcon::ResizeHorizontal,
        PointerIcon::ResizeVertical => egui::CursorIcon::ResizeVertical,
    }
}

/// The paths egui took from a drop this pass, in the order the window gave
/// them.
///
/// `RawInput::dropped_files` is a list of `Arc<dyn DroppedFile>`, and a
/// handle can read its own bytes. Only the path crosses — see
/// [`App::files_dropped`] — the handle itself, and the bytes it could read,
/// stay on this side of it.
fn dropped_paths(ctx: &Context) -> Vec<std::path::PathBuf> {
    ctx.input(|input| {
        input
            .raw
            .dropped_files
            .iter()
            .map(|file| file.path().to_path_buf())
            .collect()
    })
}

/// One surface a plugin contributed, as the shell holds it.
///
/// The shell-side peer of `gorgond`'s `Contribution`, and deliberately not
/// the same type. `petra-egui` depends on nothing under `gorgon/`: linking
/// the daemon into the renderer to reach one struct would put a ctl client,
/// a kernel and a Lua host inside the process that draws. So the daemon's
/// fiber id, row path and trace sequence stop at the process boundary, and
/// what crosses is the three fields a picture needs. Spec 004's shell binary
/// depends on both crates and is where the two are joined.
///
/// [`Contribution::tree`] is an **owned snapshot**, which is the whole of
/// `contracts/surface-contribution.md` §8: the frame path holds a value, so
/// there is nothing for it to call and no timeout to tune. A fiber that has
/// stopped pushing leaves the last snapshot on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    /// The daemon's contribution id.
    ///
    /// Becomes the key `ui:<id>` the subtree is mounted under, which is what
    /// makes every node beneath it attributable to its owning fiber through
    /// the path alone (`contracts/surface-contribution.md` §9). No owner
    /// field on any node, and no join.
    pub id: ContributionId,
    /// The publisher's revision of *this contribution*, which must not go
    /// backwards for one id.
    ///
    /// [`ContributionLedger::accept`] drops a push whose revision is not
    /// newer than the one on screen, so an out-of-order arrival cannot
    /// replace a newer picture with an older one. A publisher that reused or
    /// decremented a revision would instead have its new tree silently
    /// ignored — so the obligation is stated here rather than assumed.
    pub revision: u64,
    /// The key of the node in the application's own tree this mounts under.
    ///
    /// A mount slot, not a paint slot ([`gorgon_petra::token::SlotSchema`]):
    /// this names a place in the tree, that names a place on a rect.
    pub slot: String,
    /// The plugin's tree as the daemon accepted it, component references and
    /// all. The shell expands it; see [`Host::set_contributions`].
    pub tree: ViewNode,
}

/// What the shell did with one [`Contribution`] on the last frame it built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MountOutcome {
    /// Expanded, accepted by stage-2 `validate`, and spliced into its slot.
    Mounted,
    /// Expansion or stage-2 acceptance refused it, and the attributed error
    /// card is on screen in its place, in its own slot. The string is what
    /// the card says.
    Refused(String),
    /// No node in the application's tree carries that key, so there is
    /// nowhere to mount. The card goes to the root instead when the root can
    /// hold children; when it cannot, this report is the only record.
    NoSuchSlot,
    /// More than one node carries that key, so "the" slot does not exist.
    /// Mounting under the first one found would put a plugin's surface
    /// somewhere neither the plugin nor the shell author chose, so the shell
    /// refuses instead of guessing. Carries how many were found.
    AmbiguousSlot(usize),
}

/// One line of [`Host::mounts`]: what happened to one contribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountReport {
    /// The contribution's id.
    pub id: ContributionId,
    /// The slot it asked for.
    pub slot: String,
    /// What the shell did with it.
    pub outcome: MountOutcome,
}

/// A contribution after expansion and stage-2 acceptance, ready to splice.
///
/// Prepared once per change to the contribution set or to the registry, not
/// once per frame: expanding 161 registry rows and walking the result through
/// `validate` at 60 Hz would be paid on every frame for a set that changes
/// when a plugin loads. See [`Host::prepare_contributions`].
struct Prepared {
    id: ContributionId,
    slot: String,
    /// The tree as offered: the expansion when expansion worked, the raw
    /// contribution when it did not. Spliced only when nothing refused it;
    /// the declaration a fold re-runs against when a value it reads arrives
    /// late ([`Host::apply_slot_changes`]).
    node: ViewNode,
    /// Stage-2 acceptance refused it. This text is the card, and the tree is
    /// never folded — a tree `validate` refused has a defect that no slot
    /// value can repair.
    refused: Option<String>,
    /// The fold refused it: a slot with no value yet, a value of the wrong
    /// type. Same card treatment, but this one is re-folded by
    /// [`Host::apply_slot_changes`], which is what lets the card give way the
    /// moment the values arrive (design §8's snapshot-first order).
    fold_refused: Option<String>,
    /// Whether [`Self::node`] declares any property-value source
    /// (`ViewNode::bound`). False is the pre-binding behaviour exactly: no
    /// fold, and [`Self::drawn`] is `node` itself.
    binds: bool,
    /// The folded tree, kept across slot changes so
    /// [`Host::apply_slot_changes`] can land a change on exactly the
    /// properties the reverse index names instead of re-folding everything.
    /// `Some` exactly when `binds` and the fold landed.
    resolved: Option<ResolvedTree>,
    /// The expansion with its regrowable units — the component references
    /// whose bound parameters read slots. `Some` exactly when there is at
    /// least one; [`Host::apply_slot_changes`] re-expands the units a batch
    /// reaches and grafts them into [`Self::resolved`].
    expanded: Option<ExpandedTree>,
}

impl Prepared {
    /// Why a card stands in for this contribution, if one does.
    fn refused(&self) -> Option<&str> {
        self.refused.as_deref().or(self.fold_refused.as_deref())
    }

    /// What this frame places: the folded tree when the declaration binds
    /// slots, the declaration otherwise. Never a refusal card — the mount
    /// loop builds that where the vocabulary is reachable.
    fn drawn(&self) -> &ViewNode {
        self.resolved
            .as_ref()
            .map_or(&self.node, ResolvedTree::tree)
    }
}

/// Most passes a deferred Tab target is retried before it is dropped.
///
/// A Tab to a node that is not on screen scrolls toward it, and the scroll
/// moves as a transition over several passes, so the landing has to retry.
/// The longest shipped transition is 140 ms (`toggle-knob`), about 9 passes
/// at 60 Hz. 90 passes (1.5 s at 60 Hz) is ten times that: it never cuts a
/// real scroll short, and a target that never arrives (a layout that keeps it
/// off screen) still ends in bounded time instead of a repaint loop.
pub(crate) const PENDING_FOCUS_PASSES: u32 = 90;

/// Most frames a scroll request is corrected on after its first answer
/// scrolled ([`gorgon_petra::frame::PetrifiedFrame::correct_reveal`]).
///
/// A row off screen is first found by its collection's uniform estimate. The
/// frame the scroll places measures it, and one correction lands it. A
/// correction can move the window's first row, which moves the target again
/// by the difference between that row's estimate and its measure, so a
/// second is sometimes needed. Four bounds a list whose rows differ so much
/// that the corrections chase each other: the target is placed and in view
/// after the first, and the cap ends the chase in four frames.
const REVEAL_CORRECTIONS: u32 = 4;

/// Drives one Petra application inside an `eframe` window.
pub struct Host<A: App> {
    app: A,
    /// The one egui context this host is bound to for its life.
    ///
    /// The shaper already holds a clone and has since it was built, so this
    /// records a dependency that existed rather than adding one. It is here
    /// because [`Host::bind_theme`] has to reach egui — the glyph atlas's
    /// coverage curve is a function of the theme's `text.coverage-curve`
    /// token (see that method) — and it is reached from call sites that
    /// have no `&Context` to pass.
    ctx: Context,
    shaper: GalleyShaper,
    translator: EventTranslator,
    cache: MeasureCache,
    /// What every virtualized collection's rows measured, across frames
    /// (`gorgon_petra::layout::extents`). Not a cache: positions are read
    /// from it, so it is only ever changed through layout, which keeps the
    /// visible rows still when it does.
    extents: RowExtents,
    /// Where each contribution's tree last mounted, as the frame id of the
    /// node it hangs under, keyed by its mount key (`ui:<id>`).
    ///
    /// A reverse-index site is reported in its own tree's ids — the tail of
    /// the id the frame carries — while [`MeasureCache`] is keyed by full
    /// frame ids. This map is the join, rebuilt on every mount
    /// ([`Host::mount_contributions`]) and read by
    /// [`Host::apply_slot_changes`] before a site may invalidate anything.
    mounted_parents: BTreeMap<String, String>,
    counter: FrameCounter,
    state: LayoutState,
    presenter: Presenter,
    registry: Registry,
    /// Token names this application declares beyond the ones its theme
    /// defines, kept apart from `registry` because the registry's vocabulary
    /// is re-derived from the theme on every publication and would otherwise
    /// take them with it.
    extra_vocabulary: Vocabulary,
    /// The theme revision `registry`'s vocabulary and `shaper`'s typography
    /// were derived from. `Presenter::publish` takes `&self` and can be
    /// called from anywhere, so nothing tells the host a theme changed; this
    /// is what lets [`Host::pass`] notice.
    bound_revision: u64,
    /// Which egui font family draws each weight class, spent every time the
    /// typography map is rebuilt from a theme.
    faces: FontFaces,
    /// Host-supplied painters for registered `custom` kinds, and decoded
    /// image sources. Both start empty, which is the pre-FR-059 behaviour
    /// exactly: an unregistered name lands in `PaintReport::undrawn` rather
    /// than being drawn or being silently skipped.
    painters: CustomPainters,
    images: ImageSources,
    /// Host-supplied measurers for registered `custom` kinds — the
    /// measurement half of `painters`, consulted through [`HostedContent`]
    /// at every `petrify_frame` call. Starts empty, so a name with no
    /// registration measures exactly what [`GalleyShaper::custom`] answered
    /// before this field existed: `Size::ZERO`, recorded in
    /// `unsupported_customs`.
    measurers: CustomMeasurers,
    /// Every declared transition, the trajectories in flight, and the
    /// repaint decision. Held across passes because a trajectory that did not
    /// survive the frame that started it would restart every frame and never
    /// move.
    motion: FrameMotion,
    /// The binding table and its one in-flight chord sequence (spec 010's
    /// interpretation order, steps 3–4); synced to the frame by
    /// [`Host::place_frame`].
    dispatcher: Dispatcher,
    last_frame: Option<PetrifiedFrame>,
    last_scopes: BTreeMap<String, InputPolicy>,
    last_report: Option<PaintReport>,
    /// What the last pass's motion decided, including how many undeclared
    /// repaints the ambient ledger recorded on it (FR-062). Kept for the same
    /// reason `last_report` is: the pass computes an integrity fact that
    /// nothing on the frame path can act on, and dropping it would leave the
    /// shipped host deaf to the one failure Petra cannot prevent — a hosted
    /// painter that drives repaints without declaring `ambient`.
    last_motion: Option<FrameDecision>,
    focus: FocusTree,
    /// A `Host::step_focus` traversal target that was not yet in
    /// [`FocusTree::order`] when Tab moved to it, so the move was deferred:
    /// [`Host::apply_scroll`]'s sibling wrote a `scroll_offsets` entry meant
    /// to bring it on screen this pass, and [`Host::pass`] tries the actual
    /// [`FocusTree::focus`] call again once the new frame's `order` exists —
    /// the same "seat it after petrify" shape [`Host::enter_open_modal`]
    /// already uses for a modal taking focus, and for the same reason:
    /// nothing before petrify can promise the target will really be visible
    /// (`focus/mod.rs`'s `reachable` doc).
    pending_focus: Option<String>,
    /// Passes `pending_focus` has been retried without landing. Reset when a
    /// new target is set, and checked against [`PENDING_FOCUS_PASSES`].
    pending_focus_passes: u32,
    /// A system file dialog this host opened and has not yet heard back
    /// from.
    ///
    /// The dialog runs on its own thread and answers down a channel, so a
    /// pass never blocks on it. `None` means no dialog is open — and the
    /// receiver is dropped the moment it answers or its thread dies, so a
    /// cancelled dialog (rfd returns `None`, the thread exits) frees itself
    /// with no timeout and no bookkeeping.
    ///
    /// One at a time: while this is `Some`, a further [`App::file_request`]
    /// is refused rather than queued. Two portal dialogs over one window is
    /// a picture with no right answer, and an application that asks twice has
    /// a bug this makes visible instead of hiding.
    #[cfg(not(target_arch = "wasm32"))]
    picking: Option<std::sync::mpsc::Receiver<Vec<std::path::PathBuf>>>,
    /// Every focus-claiming overlay (`Props::takes_focus`) the previous pass
    /// placed, and the node focus was on at the moment each of them opened.
    ///
    /// The map is both halves of the rule at once. A key that is new this
    /// frame is an overlay that just opened, so focus moves into it; a key
    /// that is gone is one that just closed, so focus goes back to the id
    /// stored beside it. `None` beside a key means focus was nowhere when it
    /// opened, and there is nothing to hand back to.
    ///
    /// Diffing frames is what makes the move happen once. `enter_open_modal`
    /// gets that for free — "focus is already inside some blocking scope" is
    /// an idempotent test — but a menu declares no scope at all, so an
    /// unguarded rule would drag focus back to the first item after every
    /// Tab for as long as the menu stayed open.
    focus_taking: BTreeMap<String, Option<String>>,
    /// Where the pointer is, what it is over, and what it has captured. The
    /// pointer's peer of `focus`; see this module's doc.
    pointer: PointerState,
    /// The node the primary button last went down on, as the router named it.
    ///
    /// One event's worth of memory, for one decision:
    /// [`fired_behaviour`]'s `OnRelease` phase on a node that never took the
    /// capture. See the comment at its only write, in `deliver_input`, for
    /// why this is not [`PointerState::pressed`].
    pressed_on_node: Option<String>,
    /// Text this host itself wants on the clipboard, taken and cleared by
    /// the pass that runs after the input.
    ///
    /// Beside [`App::clipboard_request`] rather than through it: that channel
    /// is the *application* asking, and this is the host answering a chord
    /// over state the application does not own. See [`App::copy_selection`].
    pending_copy: Option<String>,
    /// The pointer's picture the last pass showed ([`App::pointer_icon`]).
    pointer_icon: gorgon_petra::input::PointerIcon,
    /// The application's last [`App::scroll_request`] that no frame has
    /// answered yet, or one that scrolled and is being corrected. See
    /// [`Host::reveal_pending`].
    pending_reveal: Option<gorgon_petra::frame::ScrollRequest>,
    /// Correction passes left for [`Self::pending_reveal`]: 0 while it has
    /// not scrolled yet, and counted down from [`REVEAL_CORRECTIONS`] once
    /// it has.
    reveal_corrections: u32,
    /// The scroll and the offset [`Self::pending_reveal`] last wrote, so a
    /// correction can tell that something else (the wheel, the scrollbar,
    /// the application) moved the scroll since, and yield to it.
    reveal_wrote: Option<(String, f32)>,
    /// The application's last [`App::focus_request`] that no frame has
    /// placed yet. See [`Host::land_app_focus`].
    pending_app_focus: Option<gorgon_petra::frame::FocusTarget>,
    /// Passes `pending_app_focus` has waited without landing. It is dropped
    /// at [`PENDING_FOCUS_PASSES`], as a Tab target is, so a request for a
    /// node that never comes cannot hold focus in transit for good.
    pending_app_focus_passes: u32,
    /// Whether the primary button is down on a run a selection anchored in.
    ///
    /// The half of a selection gesture no capture can hold: a paragraph
    /// declares no [`Interaction::Drag`], so it is never granted one. See
    /// [`App::apply_text_selection`].
    selection_drag: bool,
    /// The underline that interpolates between focus targets. Host-owned so
    /// it never enters petrify or the digest; see `focus_caret`.
    caret: FocusCaret,
    /// Whether the last choice was a key rather than a pointer press. After a
    /// press, a focused node that declares
    /// [`gorgon_petra::tree::Semantics::focus_quiet_on_press`] draws no
    /// indicator: its selection fill already marks it, and the pointer marks
    /// where the eye is. Every other node draws its figure as before.
    focus_visible: bool,
    /// Whether the operator has chosen anything yet: a key, text, a paste or
    /// a press since the host started. Until then no node draws a focus
    /// figure. Focus the engine seats on the first focusable at start-up,
    /// or that an application asks for before any input, is where a key
    /// *would* land, not a choice the operator made: the web's
    /// `:focus-visible` rule for a page nobody has touched, and the
    /// reference editors' fresh window, which marks no tab nobody picked.
    /// The node still holds focus, so the first key goes there and shows
    /// the figure on that pass. After the first input, the press rule
    /// ([`Self::focus_visible`]) decides as before.
    ///
    /// A focus move nobody chose by key clears it again
    /// ([`Self::unchosen_focus_move`]): the vanished-focus successor (the
    /// focused node left the frame) or an [`App::focus_request`] landing,
    /// while the last input was a press or nothing. That focus too is where
    /// the next key lands, not a choice, so it stays quiet until a key.
    keyed: bool,
    /// Tessellated picture of the last full paint, without the caret. A hop
    /// replays these meshes instead of walking every placement; eframe
    /// tessellates `Shape::Mesh` by pointer, not by rebuilding glyph verts.
    /// Headless tests and wasm stay on this path.
    scene: Vec<(egui::Rect, Arc<egui::Mesh>)>,
    /// Native wgpu state for the scene texture. Bound from `eframe::Frame`
    /// on the window path; `None` in lib tests.
    #[cfg(not(target_arch = "wasm32"))]
    gpu: Option<eframe::egui_wgpu::RenderState>,
    /// Offscreen gallery texture. `None` when there is no GPU or the last
    /// bake failed. A hop blits this and draws only the caret.
    #[cfg(not(target_arch = "wasm32"))]
    scene_tex: Option<crate::scene_cache::SceneCache>,
    /// How many times this host called [`paint_frame_with_caret`]. A hop
    /// that reuses a cached scene must not bump this.
    full_paints: u32,
    /// Passes in the hop that is still flying, including the Tab that started it.
    hop_passes: u32,
    /// Passes in the hop that just landed. Zero before the first hop.
    last_hop_passes: u32,
    /// This hop presents the scene texture, not CPU meshes. Set on the Tab
    /// that starts the hop and held until settle so a mesh→blit switch
    /// cannot pop mid-flight.
    hop_blit: bool,
    /// Every contributed surface this shell is currently showing, in the
    /// order the publisher gave them.
    ///
    /// The order is the publisher's and is never re-sorted here: ordering
    /// within a `list` slot is `TraceSeq` of the `contribute` call
    /// (`contracts/surface-contribution.md` §6), and `TraceSeq` is a fact the
    /// daemon owns. A shell that sorted by id would be inventing a second,
    /// disagreeing order out of a number that only looks monotonic.
    contributions: Vec<Contribution>,
    /// `contributions` after expansion and stage-2 acceptance. Rebuilt when
    /// `prepared_stale`, never per frame.
    prepared: Vec<Prepared>,
    /// Whether `prepared` was derived from the current contribution set *and*
    /// the current registry. Set by [`Host::set_contributions`] and by every
    /// path that can change the registry a contribution is accepted against.
    prepared_stale: bool,
    /// The tree [`App::view`] answered for the last frame petrified, before
    /// any contribution was mounted into it. A caret flight compares a new
    /// view against it ([`Host::flight_view`]).
    last_authored: Option<ViewNode>,
    /// The tree the last frame was placed from, contributions mounted. The
    /// next view is grafted onto it ([`graft_shared`]): what moved is named
    /// for invalidation, and every subtree that did not keeps this tree's
    /// allocation, which is what lets `memo` carry it over.
    last_tree: Option<Arc<ViewNode>>,
    /// The last petrified frame, taken apart for the next one to reuse
    /// (`gorgon_petra::layout::reuse`). The frame as petrified, before
    /// transitions rewrote it into what was painted: reuse copies placements,
    /// and an interpolated placement is not one the engine would produce.
    memo: Option<FrameMemo>,
    /// A measurement input outside the tree moved (fonts, the typography
    /// map, a custom measurer, an image source): the next pass treats the
    /// application's change set as [`ChangeSet::All`].
    content_stale: bool,
    /// The application's text-rendering override, when a user setting names
    /// one ([`Host::set_text_rendering`]). `None` draws with the theme's.
    text_override: Option<TextRendering>,
    /// The text rendering last written into the `Context`, so a write that
    /// would change nothing costs nothing and the atlas is rebuilt once per
    /// change, not once per pass.
    text_applied: TextRendering,
    /// Notices epaint rebuilding the glyph atlas, which strands every galley
    /// the shaper holds.
    atlas: AtlasWatch,
    /// Keeps the font stack tuned to [`Host::text_rendering`]'s hinting.
    fonts: FontTuner,
    /// [`ImageSources::revision`] as the last frame measured against it.
    images_seen: u64,
    /// The clock [`Host::pass_profile`] is measured with, if any.
    profile_clock: Option<fn() -> f64>,
    /// The split of the last pass that built a frame.
    profile: Option<PassProfile>,
    /// What the last petrify carried over.
    last_reuse: ReuseStats,
    /// Whether each incremental frame is checked against a full one
    /// ([`Host::set_reuse_audit`]).
    audit_reuse: bool,
    /// The audit's own measure cache, emptied before every full pass and
    /// kept between them: a bounded cache allocates its tables once, for its
    /// whole bound, so a fresh one per audited frame would allocate them on
    /// every frame of a debug journey.
    audit_cache: Option<MeasureCache>,
    /// What the last built frame did with each contribution.
    mounts: Vec<MountReport>,
    /// Host clock for the pass in progress, seconds. Written in [`Host::pass`]
    /// before contributions are spliced so ambient loading canvases can
    /// resubmit at this phase without the publisher republishing.
    pass_clock: f64,
    /// Every slot value delivered through [`Host::apply_slot_changes`], with
    /// the version each arrived at — this host's [`HeldValues`] table. The
    /// fold input: [`Prepared::resolved`] trees are folded against it, and so
    /// is a binding the application's own tree declares. A slot nothing
    /// delivered is an error naming it, never a defaulted value (design §8:
    /// the table's snapshot arrives before the first fold).
    ///
    /// The authority on what is stale: a tree folded after several changes
    /// hold was handed its values with no version history of its own
    /// ([`ResolvedTree::resolve`] counts them as 0), so the one table that
    /// has seen every [`Host::apply_slot_changes`] is what refuses a replay.
    slots: HeldValues,
    /// What [`Host::regrown_components`] answers: the components the last
    /// landed batch re-expanded.
    last_regrown: Vec<String>,
    /// The control size each slot's contributions are expanded under. See
    /// [`Host::set_slot_control_size`].
    slot_sizes: BTreeMap<String, gorgon_petra::tree::ControlSize>,
    /// The application's own tree, folded: the retained half of the design
    /// §5 pair for the tree the application owns. Empty index until the
    /// application's tree first declares a binding.
    retained_app: ResolvedTree,
    /// The application's own fold is refusing — its values have not arrived.
    /// What [`Host::apply_slot_changes`] watches so the refusal on screen
    /// gives way to the tree when they do, without waiting for an unrelated
    /// event (an idle shell is the normal state, SC-002).
    app_fold_refused: bool,
    /// A slot change landed since the frame on screen was built. The
    /// [`Host::can_reuse_frame`] twin of `prepared_stale`: a caret hop paints
    /// the last picture without asking for a tree, and a change that arrived
    /// mid-hop must not be left waiting out the hop.
    slots_stale: bool,
    /// One retained snapshot per live contribution, and whether each is
    /// behind (`contracts/surface-contribution.md` §8).
    ///
    /// **Owned here, and therefore never shared.** `ContributionLedger` has
    /// a `&mut` API and no interior lock, so a shell that took pushes on a
    /// wire thread and rendered on another would have to wrap it. This host
    /// answers that question by ownership instead: the ledger is reached only
    /// through `&mut Host`, the render thread owns the `Host`, and a
    /// transport hands pushes over by calling a method on it. No lock, and
    /// no second owner to disagree with.
    ledger: ContributionLedger,
}

/// Strip the interactions a contributed control cannot have honoured, and
/// say so on every node that had one.
///
/// # This is a truth-telling measure, and it has a removal date
///
/// A contributed checkbox is hit-tested, takes the focus ring, joins the Tab
/// order, and lights its `@hover` and `background@active` bindings under the
/// pointer. It performs every affordance of a live control. Pressing it does
/// nothing, and nothing anywhere reports that: the press routes to the
/// application's `App::handle`, which matches it against the keys of its
/// *own* widgets, finds none, and drops it. There is no wire for it to have
/// travelled on either — `gorgond::verbs_ui` serves one verb, `ui-surfaces`,
/// outbound only.
///
/// That is four absences, not one bug, and closing them is spec 010's Phase 4
/// (US-4, "intent delivery"): no component declares a
/// [`gorgon_petra::tree::Behaviour`] yet (`with_behaviour` is called from two
/// tests and nowhere else); this host never reads
/// `PlacementSemantics::behaviour` (T023); nothing delivers an intent to the
/// owning fiber (T024); and the daemon has no inbound verb to carry it. Both
/// tasks are unchecked in `specs/010-input-routing/tasks.md`.
///
/// Until they land, a contributed subtree is a **readout**. Declaring that is
/// the difference between a picture that is behind the feature and a picture
/// that lies about it. `Semantics::read_only` is the exact word for it, in
/// the exact sense its own doc gives: the node keeps its place in focus
/// order, keeps its focus ring, and keeps answering `Hover`; what it drops is
/// the interaction it will not honour.
///
/// # What survives
///
/// [`Interaction::Focus`], [`Interaction::Hover`] and [`Interaction::Scroll`]
/// stay. The first two are what `read_only` explicitly keeps, and the third
/// is honoured by the engine itself rather than by the contributing plugin —
/// a plugin's long list still scrolls, because scrolling never needed the
/// plugin's agreement.
///
/// # When to delete this
///
/// When T023 and T024 ship. The one-line test in this file's `tests` module
/// names them, so the deletion has a failing test waiting for it rather than
/// only a comment.
/// One declared [`Behaviour`] that a routed event has just satisfied.
///
/// The node's canonical id, plus the pair it declared. The application does
/// not have to hold the tree to read this: everything here is either the
/// route's own answer or a copy of what the node published into the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FiredIntent {
    /// Canonical id of the node whose behaviour fired.
    pub node: String,
    /// What the node said the interaction means.
    pub intent: Intent,
    /// Which moment of the gesture this is.
    pub phase: Phase,
    /// Normalised Adjust value in `[0, 1]`, when the intent is [`Intent::Adjust`]
    /// and the node sits inside a slider the frame placed. Never a pointer
    /// position — the host maps the pointer through
    /// [`gorgon_petra::component::slider_value_at`] before the wire.
    pub value: Option<f64>,
    /// Adjusted column weights, when the intent is [`Intent::Adjust`] and the
    /// node is a structured-list or data-table divider. Recovered from the
    /// frame the same way as [`Self::value`]; never a pointer position.
    pub weights: Option<Vec<f64>>,
}

/// The behaviour `event` satisfied, if it satisfied one.
///
/// Spec 010 T023. A node publishes a [`Behaviour`] into its placement, and
/// this is the one place that decides whether a routed event is the moment
/// that behaviour named. Everything it needs comes from the frame and the
/// route, so it is a free function with no host state and a test can call it
/// with a hand-built frame.
///
/// # The three phases, and how each is recognised
///
/// * [`Phase::OnPress`] — the primary button goes down on the node.
/// * [`Phase::OnChange`] — a move arrives while that node holds the capture.
///   `Route::Pointer` is unconditional under capture, so the routed id *is*
///   the holder; a move that merely passes over a node routes there too, and
///   `ended.is_none()` plus the capture's own routing is what separates
///   them. This is the phase a slider drag fires at, and the only one that
///   fires more than once per gesture.
/// * [`Phase::OnRelease`] — the gesture completed on the node. Two shapes,
///   because two kinds of control reach it:
///   - a node that took the capture, which reports
///     [`GestureOutcome::Completed`] through [`GestureEnd`];
///   - a node that never took one, where the release lands on the node the
///     press went down on. `pressed_before` carries that, snapshotted ahead
///     of the routing that clears it.
///
/// # Enter and Space fire an `OnRelease` behaviour off a key *press*
///
/// [`gorgon_petra::input::activates`] matches `pressed: true` only, and that
/// is not an oversight to work around here. A keyboard activation has no
/// release half worth waiting for: the operator's Enter *is* the completed
/// activation, and a control that waited for the key to come up would feel
/// broken against every other application. So an activation keystroke routed
/// to a node whose behaviour is `OnRelease` fires it, and a node declaring
/// `OnPress` or `OnChange` hears nothing from the keyboard — a press phase
/// exists to let a slider jump to a click point, which no keystroke has.
#[must_use]
fn fired_behaviour(
    event: &InputEvent,
    route: &Route,
    ended: Option<&gorgon_petra::input::GestureEnd>,
    pressed_before: Option<&str>,
    frame: Option<&PetrifiedFrame>,
) -> Option<FiredIntent> {
    let frame = frame?;
    let declared = |node: &str| -> Option<Behaviour> { frame.placement(node)?.semantics.behaviour };
    let fire = |node: &str, want: Phase| {
        let behaviour = declared(node)?;
        if behaviour.phase != want {
            return None;
        }
        let (value, weights) = if behaviour.intent == Intent::Adjust {
            adjust_from_frame(frame, node, event)
        } else {
            (None, None)
        };
        Some(FiredIntent {
            node: node.to_owned(),
            intent: behaviour.intent,
            phase: behaviour.phase,
            value,
            weights,
        })
    };

    // A completed capture is the strongest signal there is, and it arrives
    // on the same event as the release that produced it, so it is asked
    // first: a node that took the capture must not also be judged by the
    // uncaptured rule below.
    if let Some(ended) = ended {
        return ended
            .outcome
            .is_completed()
            .then(|| fire(&ended.node, Phase::OnRelease))
            .flatten();
    }
    let Route::Pointer { node } = route else {
        // A keyboard route reaches the focused node, and only an activation
        // keystroke means anything to a behaviour.
        if let Route::Keyboard { node } = route
            && gorgon_petra::input::activates(event)
        {
            return fire(node, Phase::OnRelease);
        }
        return None;
    };
    match event {
        InputEvent::PointerPressed {
            button: PointerButton::Primary,
            ..
        } => fire(node, Phase::OnPress),
        InputEvent::PointerReleased {
            button: PointerButton::Primary,
            ..
        } if pressed_before == Some(node.as_str()) => fire(node, Phase::OnRelease),
        InputEvent::PointerMoved { .. } => fire(node, Phase::OnChange),
        _ => None,
    }
}

/// Map a pointer event on an Adjust node to the value or weights the frame
/// can name — never the pointer position itself.
fn adjust_from_frame(
    frame: &PetrifiedFrame,
    node: &str,
    event: &InputEvent,
) -> (Option<f64>, Option<Vec<f64>>) {
    let Some(pos) = event.pointer_pos() else {
        return (None, None);
    };
    if let Some(v) = gorgon_petra::component::slider_value_at(frame, node, pos) {
        return (Some(f64::from(v)), None);
    }
    if let Some(current) = gorgon_petra::component::structured_list_placed_weights(frame, node)
        && let Some(next) =
            gorgon_petra::component::structured_list_weights_at(frame, node, pos, &current)
    {
        return (None, Some(next.into_iter().map(f64::from).collect()));
    }
    if let Some(current) = gorgon_petra::component::data_table_placed_weights(frame, node)
        && let Some(next) =
            gorgon_petra::component::data_table_weights_at(frame, node, pos, &current)
    {
        return (None, Some(next.into_iter().map(f64::from).collect()));
    }
    (None, None)
}

impl<A: App> Host<A> {
    /// A host over `app`, using `ctx` for fonts and `presenter` for the theme.
    ///
    /// # Fonts
    ///
    /// This installs the embedded design-system faces on `ctx`
    /// ([`crate::fonts::install_design_system`]) and binds the weight axis to
    /// them. It is not optional and it is not conditional: the shipped face
    /// is what every extent in this engine is measured against, and a host
    /// that drew in whatever face happened to be lying around would make
    /// SC-004's cross-target digest equality an accident of two machines
    /// having the same fonts installed.
    ///
    /// It costs no I/O — the faces are `include_bytes!` — which is the whole
    /// reason it can live here. The *script* fallbacks
    /// ([`crate::fonts::install_desktop_fallbacks`]) do read files and stay
    /// opt-in for exactly that reason.
    ///
    /// egui applies new definitions at the start of the next pass, so the
    /// first `Host::pass` after construction is the first frame drawn in the
    /// shipped face. An application that wants its own stack calls
    /// `Context::set_fonts` *after* this and takes responsibility for the
    /// consequence; the host retunes that stack to the hinting in force on
    /// the pass after it loads ([`crate::text_rendering::tune_definitions`]
    /// saves the extra atlas rebuild).
    pub fn new(ctx: &Context, app: A, presenter: Presenter) -> Self {
        // The registry that accepts a tree and the theme that resolves it
        // must agree about what token names exist (contract C6): a `Host`
        // has a theme from the moment it is built (`presenter`), so its
        // registry starts with that theme's own vocabulary rather than an
        // empty one an application would otherwise have no way to populate
        // for the names this crate's own shipped views need
        // (`refusal_view`'s `surface.base`/`status.down` among them). An
        // application declares anything its own trees need beyond the
        // presenter's theme through `Host::declare_token`, which keeps the
        // declaration where a later theme publication cannot take it away.
        // The shaper's typography map is the other half of the theme a frame
        // reads, so it is bound from the same theme here, and re-bound from
        // the same place.
        let snapshot = presenter.current();
        // Before the first pass rasterises anything: the curve and the
        // hinting below are inputs to the atlas, and egui rebuilds the atlas
        // when they change. Setting them here means the first frame is drawn
        // through the right ones rather than through one frame of the wrong
        // ones, and the faces arrive already tuned.
        let rendering = TextRendering::from_theme(snapshot.theme());
        let mut fonts = FontTuner::default();
        fonts.install(
            ctx,
            crate::fonts::design_system_definitions(),
            rendering.hinting,
        );
        bind_text_options(ctx, &rendering);
        // Not `FontFaces::default()`: that points all three weight classes at
        // one family because egui's default stack has one proportional face.
        // The embedded stack has three, so `Bold` finally paints bold.
        let faces = crate::fonts::design_system_faces();
        let extra_vocabulary = Vocabulary::new();
        let mut registry =
            Registry::with_vocabulary(composed_vocabulary(snapshot.theme(), &extra_vocabulary));
        let definitions = gorgon_petra::anim::shipped_registry();
        definitions.declare_into(&mut registry);
        let mut shaper = GalleyShaper::new(ctx.clone());
        *shaper.typography_mut() = Typography::from_theme(snapshot.theme(), &faces);
        let bound_revision = snapshot.revision();
        drop(snapshot);
        Self {
            app,
            ctx: ctx.clone(),
            shaper,
            translator: EventTranslator::new(),
            cache: MeasureCache::new(),
            extents: RowExtents::new(),
            mounted_parents: BTreeMap::new(),
            counter: FrameCounter::new(),
            state: LayoutState::default(),
            presenter,
            registry,
            extra_vocabulary,
            bound_revision,
            faces,
            painters: CustomPainters::new(),
            images: ImageSources::new(),
            measurers: CustomMeasurers::new(),
            // The component library names `toggle-knob`. Installing the
            // shipped registry here is what makes a tree of library
            // constructors validate without every application repeating the
            // slide. `set_transitions` merges on top and does not drop it.
            motion: FrameMotion::new(definitions),
            dispatcher: Dispatcher::new(),
            last_frame: None,
            last_scopes: BTreeMap::new(),
            last_report: None,
            last_motion: None,
            focus: FocusTree::default(),
            pending_focus: None,
            pending_focus_passes: 0,
            #[cfg(not(target_arch = "wasm32"))]
            picking: None,
            focus_taking: BTreeMap::new(),
            // The shell is the caller the escape-hatch design exists for.
            // `PointerState::new()` can never produce `Route::Raw`, so a host
            // built that way would leave raw pass-through unreachable in a
            // real window no matter how much of it is implemented below.
            // The default set is `shift-esc` (spec 010 FR-021a);
            // `set_reserved_chords` replaces it from operator configuration.
            pointer: PointerState::with_reserved(gorgon_petra::keymap::ReservedChords::default()),
            pressed_on_node: None,
            pending_copy: None,
            pointer_icon: gorgon_petra::input::PointerIcon::Default,
            pending_reveal: None,
            reveal_corrections: 0,
            reveal_wrote: None,
            pending_app_focus: None,
            pending_app_focus_passes: 0,
            selection_drag: false,
            caret: FocusCaret::new(),
            focus_visible: true,
            keyed: false,
            scene: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            gpu: None,
            #[cfg(not(target_arch = "wasm32"))]
            scene_tex: None,
            full_paints: 0,
            hop_passes: 0,
            last_hop_passes: 0,
            hop_blit: false,
            contributions: Vec::new(),
            prepared: Vec::new(),
            // `true` rather than `false` on an empty set, so the one place
            // that clears it is the one place that fills `prepared`. A
            // `false` here would be a second claim about the same fact.
            prepared_stale: true,
            last_authored: None,
            last_tree: None,
            memo: None,
            content_stale: false,
            text_override: None,
            text_applied: rendering,
            atlas: AtlasWatch::default(),
            fonts,
            images_seen: 0,
            profile_clock: None,
            profile: None,
            last_reuse: ReuseStats::default(),
            audit_reuse: false,
            audit_cache: None,
            mounts: Vec::new(),
            pass_clock: 0.0,
            slots: HeldValues::default(),
            last_regrown: Vec::new(),
            slot_sizes: BTreeMap::new(),
            retained_app: ResolvedTree::new(),
            app_fold_refused: false,
            slots_stale: false,
            ledger: ContributionLedger::new(),
        }
    }

    /// Bound the two caches this host keeps: measured sizes and shaped
    /// galleys, in entries.
    ///
    /// Both default to a bound well above one frame's working set
    /// ([`MeasureCache::DEFAULT_CAPACITY`], [`GalleyShaper::DEFAULT_CAPACITY`]);
    /// a host with a denser tree than that raises them here. Shrinking evicts
    /// at once.
    pub fn set_cache_capacities(&mut self, measured_sizes: usize, galleys: usize) {
        self.cache.set_capacity(measured_sizes);
        self.shaper.set_capacity(galleys);
    }

    /// The registry tree acceptance validates against — register custom kinds
    /// and transition names here before the first frame.
    ///
    /// **Not the place to declare token names.** The vocabulary inside this
    /// registry is a projection of the published theme and is overwritten
    /// whole every time a new revision is published, so a name declared
    /// through `registry_mut().vocabulary_mut()` survives only until the
    /// next theme swap. Use [`Host::declare_token`] and
    /// [`Host::declare_status`], which are kept and re-applied on top of
    /// every theme.
    pub fn registry_mut(&mut self) -> &mut Registry {
        // Conservative on purpose: this hands out `&mut Registry`, so a
        // caller may register a custom kind or a transition that decides
        // whether a contribution is acceptable, and nothing here can tell
        // whether one did. Re-preparing costs one expand and one walk per
        // contribution, and only on a call a host makes at startup.
        self.prepared_stale = true;
        &mut self.registry
    }

    /// Declare a token name this application's own trees use beyond the ones
    /// its theme defines, and re-derive the registry so it takes effect now.
    ///
    /// A name declared here outlives every theme publication. A name
    /// declared straight into `registry_mut().vocabulary_mut()` does not —
    /// see [`Host::registry_mut`].
    pub fn declare_token(&mut self, token: DesignToken) -> &mut Self {
        self.extra_vocabulary.declare(token);
        self.rebind_current_theme();
        self
    }

    /// Declare a status beyond the theme's own, with the same lifetime rule
    /// as [`Host::declare_token`].
    pub fn declare_status(&mut self, status: StatusToken) -> &mut Self {
        self.extra_vocabulary.declare_status(status);
        self.rebind_current_theme();
        self
    }

    /// Point each [`gorgon_petra::token::TypographyWeight`] class at the egui
    /// font family that draws it, and re-shape everything through the new
    /// mapping.
    ///
    /// The default maps all three classes to `Proportional`, because egui's
    /// built-in fonts install one proportional face — under it a `Bold`
    /// token paints at regular weight. A host that installs a bold face
    /// through `egui::Context::set_fonts` names it here.
    pub fn set_font_faces(&mut self, faces: FontFaces) {
        self.faces = faces;
        self.rebind_current_theme();
    }

    /// Install the host machine's script fallback faces on top of the
    /// embedded ones, and re-shape everything through the new stack.
    ///
    /// The design-system faces are already in force —
    /// [`Host::new`] installs them, they are embedded, and they cost no I/O.
    /// This is the other half: CJK, Arabic, Devanagari and Hebrew, read from
    /// the host's filesystem, which is why it is a call a desktop product
    /// makes rather than something that happens by itself. It cannot work on
    /// wasm, and it is roughly 32 MiB of Noto that this crate deliberately
    /// does not embed — see `fonts`'s module documentation for both.
    ///
    /// Call it once, at startup, and **read the report**.
    /// [`crate::fonts::FontStackReport::is_complete`] answers whether the
    /// machine had every required face, and
    /// [`crate::fonts::FontStackReport::summary`] names the ones it did not
    /// and every path that was tried. A product that drops it has chosen to
    /// find out about a missing face by seeing boxes on screen.
    ///
    /// Two chores a caller must not forget are done here rather than left to
    /// be rediscovered: every cached galley was shaped against the old stack
    /// and is dropped, and the caller is spared having to know that egui
    /// applies new definitions at the start of the *next* pass — which it
    /// still does, so the first frame after this call is the first one drawn
    /// with the new faces.
    pub fn install_script_fallbacks(&mut self, ctx: &Context) -> crate::fonts::FontStackReport {
        let (definitions, report) = crate::fonts::desktop_fallback_definitions();
        self.fonts
            .install(ctx, definitions, self.text_applied.hinting);
        self.shaper.clear();
        self.cache.clear();
        self.content_stale = true;
        report
    }

    /// The shaper, for its cache statistics and its bound typography map.
    #[must_use]
    pub fn shaper(&self) -> &GalleyShaper {
        &self.shaper
    }

    /// The presenter this host reads its theme from — the way an application
    /// publishes a new one.
    ///
    /// A shared reference is enough because `Presenter::publish` takes
    /// `&self`; the host is not told, and does not need to be. The next
    /// [`Host::pass`] sees a revision it has not bound and re-derives
    /// everything that depends on the theme before a tree is accepted
    /// against it.
    #[must_use]
    pub fn presenter(&self) -> &Presenter {
        &self.presenter
    }

    /// Draw text with `rendering` instead of the theme's, or go back to the
    /// theme's with `None`.
    ///
    /// This is how a user setting reaches the glyphs: the theme's
    /// `text.coverage-curve` and the default hinting are the defaults, and an
    /// application that has a per-machine preference replaces them whole.
    /// Nothing is cleared or rebuilt when the value in force does not change,
    /// so an application may call this every pass. A real change rebuilds
    /// the glyph atlas once, on the next pass, and re-shapes every galley.
    ///
    /// # Errors
    ///
    /// [`PassesOutOfRange`] when `passes` is not finite or falls outside the
    /// range a theme's token is held to. The override in force is left as
    /// it was.
    pub fn set_text_rendering(
        &mut self,
        rendering: Option<TextRendering>,
    ) -> Result<(), PassesOutOfRange> {
        if let Some(rendering) = &rendering {
            rendering.check()?;
        }
        self.text_override = rendering;
        let snapshot = self.presenter.current();
        self.apply_text_rendering(snapshot.theme());
        Ok(())
    }

    /// The text rendering in force: the application's override, or the
    /// theme's.
    #[must_use]
    pub fn text_rendering(&self) -> TextRendering {
        self.text_applied
    }

    /// How many times this host has seen epaint rebuild the glyph atlas. A
    /// text-rendering change costs exactly one; so does the atlas filling
    /// past epaint's own threshold.
    #[must_use]
    pub fn atlas_rebuilds(&self) -> u64 {
        self.atlas.rebuilds()
    }

    /// Ask the window for one more pass. For an application that learns
    /// after a pass, from the frame it placed, that it needs another: a
    /// reveal measured off placed rows waits in the application until a pass
    /// takes it, and an idle window runs none until the next input.
    pub fn request_pass(&self) {
        self.ctx.request_repaint();
    }

    /// Write the text rendering in force into the `Context` when it differs
    /// from what was last written.
    fn apply_text_rendering(&mut self, theme: &Theme) {
        let rendering = self
            .text_override
            .unwrap_or_else(|| TextRendering::from_theme(theme));
        if rendering == self.text_applied {
            return;
        }
        bind_text_options(&self.ctx, &rendering);
        if rendering.hinting != self.text_applied.hinting {
            self.fonts.retune(&self.ctx, rendering.hinting);
        }
        self.text_applied = rendering;
        // The atlas rebuilds at the start of the next egui pass, and
        // `watch_atlas` drops the galleys then. Asking for that pass here
        // is what makes a settings change show without the operator moving
        // the mouse.
        self.ctx.request_repaint();
    }

    /// At the top of every pass: drop whatever the last atlas rebuild
    /// stranded, and retune a font stack that arrived untuned (an
    /// application's own `Context::set_fonts`).
    fn watch_atlas(&mut self, ctx: &Context) {
        if self.atlas.observe(ctx) {
            self.shaper.clear();
            self.scene.clear();
            self.content_stale = true;
        }
        if self.fonts.retune(ctx, self.text_applied.hinting) {
            ctx.request_repaint();
        }
    }

    /// Re-derive everything that is a function of the theme, from whatever
    /// the presenter currently holds.
    fn rebind_current_theme(&mut self) {
        let snapshot = self.presenter.current();
        self.bound_revision = snapshot.revision();
        self.bind_theme(snapshot.theme());
    }

    /// Re-derive the registry's vocabulary and the shaper's typography when
    /// the published revision has moved since they were last derived.
    ///
    /// Contract C6 makes validation theme-independent, and *because* of that
    /// resolution is total: `tree::props::resolve_spacing` panics on a name
    /// the snapshot does not define, deliberately, so that no container
    /// carries a fallback branch. That totality holds only while the
    /// registry a tree is accepted against and the theme the frame resolves
    /// against name the same tokens. Deriving the registry once, in
    /// [`Host::new`], held it only until the first publication: a theme with
    /// a different vocabulary left the registry accepting trees that named
    /// tokens the new theme does not define, and the panic — the assertion
    /// holding C6 — fired mid-frame.
    ///
    /// `Presenter::publish` takes `&self` and can be called from any thread
    /// at any time, so nothing can tell the host it happened. Comparing
    /// revisions at the top of the one pass that reads the snapshot anyway
    /// is the check that needs no cooperation from the publisher, and the
    /// revision is the right key: it moves on *every* publication, even one
    /// that republishes an identical theme.
    fn rebind_theme_if_stale(&mut self, snapshot: &ThemeSnapshot) {
        if snapshot.revision() == self.bound_revision {
            return;
        }
        self.bound_revision = snapshot.revision();
        self.bind_theme(snapshot.theme());
    }

    fn bind_theme(&mut self, theme: &Theme) {
        *self.registry.vocabulary_mut() = composed_vocabulary(theme, &self.extra_vocabulary);
        // Every contribution was accepted against the vocabulary this line
        // just replaced. A tree that named a token the old theme defined and
        // this one does not is no longer acceptable, and one refused for a
        // name the new theme *does* define deserves its second chance. The
        // one funnel every registry vocabulary change goes through, so this
        // covers a theme publication, `declare_token` and `declare_status`
        // alike.
        self.prepared_stale = true;
        *self.shaper.typography_mut() = Typography::from_theme(theme, &self.faces);
        self.apply_text_rendering(theme);
        // Every cached galley was shaped through the old map. The key
        // carries size, family and line height, so a stale entry could not
        // be *served* — but it can no longer be asked for either, and would
        // sit in the bound taking a slot from a live run.
        self.shaper.clear();
        // The measure cache is keyed by theme revision, which a typography
        // change from `set_font_faces` does not move. Every size a carried
        // subtree holds was taken through the old map.
        self.content_stale = true;
    }

    /// The painter registry for `custom` kinds — register a painter before the
    /// first pass, the same way `registry_mut` registers the kind itself.
    ///
    /// Registering the *kind* makes a tree acceptable; registering the
    /// *painter* makes it visible. They are deliberately separate: a kind with
    /// no painter is a reported gap (`PaintReport::undrawn`), not a refusal,
    /// because a host that measures a region it cannot yet draw is a real and
    /// honest state (FR-059).
    pub fn painters_mut(&mut self) -> &mut CustomPainters {
        &mut self.painters
    }

    /// The measurer registry for `custom` kinds — the measurement mirror of
    /// [`Host::painters_mut`], and the reason a hosted node can be sized
    /// instead of merely drawn.
    ///
    /// Registering a measurer here is what gives a `custom` node real
    /// extent through ordinary layout negotiation; without it, the node
    /// measures to [`Size::ZERO`] and lands in
    /// [`GalleyShaper::unsupported_customs`], exactly as before this
    /// registry existed. A kind still needs [`Registry::register_custom_kind`]
    /// to validate at all — that call and this one are as deliberately
    /// separate as `registry_mut` and `painters_mut` already are: one makes
    /// a tree acceptable, the other makes it take room.
    pub fn measurers_mut(&mut self) -> &mut CustomMeasurers {
        // A measurer registered or replaced answers differently for nodes
        // whose tree did not move, so the next pass measures everything.
        self.content_stale = true;
        &mut self.measurers
    }

    /// The image source registry.
    pub fn images_mut(&mut self) -> &mut ImageSources {
        // No staleness flag here: hosts call this every pass to sync their
        // registrations, and most passes change nothing. `Host::pass`
        // compares `ImageSources::revision` instead.
        &mut self.images
    }

    /// Check every frame that carried subtrees over against a full petrify
    /// of the same tree from a cold cache, and panic naming the first
    /// placement that differs.
    ///
    /// For tests. It doubles the cost of every incremental frame, and it is
    /// the one check that sees a stale carry-over: the digest of a wrong
    /// incremental frame is internally consistent, because the engine agrees
    /// with itself. A suite that runs real journeys with this on is a
    /// differential test of reuse against the full negotiation on every
    /// frame those journeys produce.
    pub fn set_reuse_audit(&mut self, on: bool) {
        self.audit_reuse = on;
        if !on {
            self.audit_cache = None;
        }
    }

    /// Measure every pass that builds a frame against `clock` (seconds since
    /// any fixed origin), and keep the split for [`Host::pass_profile`].
    /// `None` stops measuring; nothing is read while it is off.
    pub fn set_profile_clock(&mut self, clock: Option<fn() -> f64>) {
        self.profile_clock = clock;
        if clock.is_none() {
            self.profile = None;
        }
    }

    /// Where the last pass that built a frame spent its time, when a clock
    /// is installed ([`Host::set_profile_clock`]).
    #[must_use]
    pub fn pass_profile(&self) -> Option<&PassProfile> {
        self.profile.as_ref()
    }

    /// What the last petrify carried over from the frame before it, and what
    /// it placed itself. All zero when it had nothing to reuse.
    #[must_use]
    pub fn reuse_stats(&self) -> ReuseStats {
        self.last_reuse
    }

    /// The application.
    pub fn app(&self) -> &A {
        &self.app
    }

    /// The pointer's picture the last pass showed: what
    /// [`App::pointer_icon`] named, or the arrow.
    #[must_use]
    pub fn pointer_icon(&self) -> gorgon_petra::input::PointerIcon {
        self.pointer_icon
    }

    /// The application, mutably.
    pub fn app_mut(&mut self) -> &mut A {
        &mut self.app
    }

    /// The layout state this host negotiates against: focus and scroll offsets.
    ///
    /// Public because scrolling is driven from outside the engine — by the
    /// scroll gesture handler and by the driver's synthetic input — and
    /// neither lives here. `focused` is **not** a field to write through this
    /// handle: [`Host::pass`] overwrites it from [`Host::focus`] every frame,
    /// so a value poked in here survives only until the next pass. Move focus
    /// with [`Host::focus_mut`] instead, which goes through the focus tree and
    /// therefore respects a modal's scope.
    pub fn state_mut(&mut self) -> &mut LayoutState {
        &mut self.state
    }

    /// The pointer snapshot this host derives hover, press and capture from.
    ///
    /// Read-only on purpose, and there is no `pointer_mut`. Hover is the
    /// engine's to derive (FR-009) and a capture is the engine's to grant
    /// ([`PointerState::route`] hit-tests for `Interaction::Drag` before it
    /// hands one out); an application that could write either would be able
    /// to light a control the router will not click.
    pub fn pointer(&self) -> &PointerState {
        &self.pointer
    }

    /// The focus tree this host traverses: order, current focus, active scope.
    pub fn focus(&self) -> &FocusTree {
        &self.focus
    }

    /// The focus tree, mutably — the way a driver or an application moves
    /// focus programmatically ([`FocusTree::focus`] refuses a move that would
    /// leave an open modal). The move reaches `LayoutState::focused` at the
    /// start of the next [`Host::pass`].
    pub fn focus_mut(&mut self) -> &mut FocusTree {
        // A programmatic move wins over a Tab still travelling.
        self.drop_pending_focus();
        &mut self.focus
    }

    /// Move focus to `id` on the operator's behalf: what an assistive
    /// technology's focus action or a test driver's `Action::Focus` does.
    /// Unlike [`Self::focus_mut`], an application's own move, this counts
    /// as the operator's first input ([`Self::keyed`]), so the focus figure
    /// shows.
    ///
    /// # Errors
    ///
    /// What [`FocusTree::focus`] refuses: an unknown id, or a move out of an
    /// open modal.
    pub fn operator_focus(&mut self, id: &str) -> Result<(), gorgon_petra::focus::FocusError> {
        self.focus_mut().focus(id)?;
        self.keyed = true;
        Ok(())
    }

    /// The layout state this host negotiates against.
    pub fn state(&self) -> &LayoutState {
        &self.state
    }

    /// The most recent petrified frame, or `None` before the first pass.
    pub fn frame(&self) -> Option<&PetrifiedFrame> {
        self.last_frame.as_ref()
    }

    /// What the most recent paint pass did.
    pub fn report(&self) -> Option<&PaintReport> {
        self.last_report.as_ref()
    }

    /// What the most recent pass's motion decided, or `None` before the first
    /// pass.
    ///
    /// [`FrameDecision::undeclared`] is the live FR-062 signal. Non-zero means
    /// a hosted surface is driving repaints without declaring `ambient`, so
    /// idle is unreachable and SC-002 is already broken — Petra refuses to
    /// count such a request as motion, but it cannot stop egui from repainting
    /// on someone else's behalf, so reporting is the only remaining defence.
    ///
    /// **It is an edge, not a level.** The count is how many *new*
    /// `(surface, source)` pairs the ledger had never seen before, so one
    /// painter asking on six hundred consecutive frames reads `1` on the first
    /// and `0` on the rest. Polling this and seeing zero therefore does not
    /// mean the run is clean. The level is
    /// [`Host::motion`]`().scheduler().ledger().is_clean()`, which is O(1) and
    /// safe to read every frame; the named, human-readable form — every
    /// offending surface, the `file:line` that asked, the counts and the
    /// window — is `.idle_audit(window)`, asked once at the end of the span
    /// being judged.
    ///
    /// All three are exercised against this accessor in
    /// `tests/idle_audit.rs`.
    #[must_use]
    pub fn decision(&self) -> Option<FrameDecision> {
        self.last_motion
    }

    /// Bind the window's wgpu state so a hop can blit a scene texture.
    ///
    /// Headless tests never call this. wasm is a no-op: the CPU mesh replay
    /// stays the picture.
    pub fn pass_in_window(&mut self, ctx: &Context, frame: &eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.gpu = frame.wgpu_render_state().cloned();
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = frame;
        }
        self.pass(ctx);
    }

    /// Measure and place `tree` against `viewport`, under `theme`.
    ///
    /// Split out of [`Self::pass`] so its stationary-focus reconciliation
    /// can ask for a second petrify against the same `tree` — cheap,
    /// `ValidatedTree` is `Copy` — once it has corrected `self.state`
    /// (a scroll offset, or which node is focused) rather than paint a
    /// frame that still names an off-screen node as focused.
    ///
    /// `changes` is this pass's change set when the frame may carry subtrees
    /// over from `memo`, and `None` when it may not (a refused tree, which
    /// is not the tree the memo's placements came from). `profile` collects
    /// the engine's own split when the pass is being measured.
    fn petrify_frame(
        &mut self,
        tree: ValidatedTree<'_>,
        viewport: Viewport,
        theme: &ThemeSnapshot,
        changes: Option<&ChangeSet>,
        profile: &mut Option<PassProfile>,
    ) -> PetrifiedFrame {
        // The shaper stays a concrete field — `Host::shaper`'s cache-stats
        // and typography-map callers, and every internal caller that binds
        // the theme into it, all want a `GalleyShaper`, not a trait object —
        // so the pluggable half of `ContentMeasure` is this borrow, built
        // fresh per call rather than stored: `measurers` never changes
        // mid-pass, and a stored trait object would either alias
        // `self.shaper` a second time or force `measurers` behind the same
        // indirection for no benefit.
        let mut content = HostedContent::new(&mut self.shaper, &self.measurers, &self.images);
        let mut ctx_layout = LayoutCtx {
            content: &mut content,
            rows: &mut self.app,
            cache: &mut self.cache,
            extents: &mut self.extents,
            state: &self.state,
            theme,
            theme_rev: viewport.theme_rev,
            scale: viewport.scale,
            text_scale: gorgon_petra::geom::Scale::ONE,
            scroll: ScrollStack::new(),
            reuse: None,
            anchors: AnchorRects::new(),
            profile: profile.as_ref().map(|p| PhaseProfile::new(p.petrify.clock)),
            holding: gorgon_petra::layout::hold::Holding::default(),
        };
        // The dirty set is derived per call, not per pass: a focus
        // correction moved `self.state` since the last call, and the memo
        // has to see that move to re-place both ends of it.
        let dirty = self
            .memo
            .as_ref()
            .zip(changes)
            .and_then(|(memo, changes)| memo.dirty_ids(changes, &self.state));
        let seq = self.counter.take();
        // The ledger as this petrify finds it, for the audit's full pass to
        // start from: the incremental pass records into the real one.
        let audit_extents =
            (self.audit_reuse && dirty.is_some()).then(|| ctx_layout.extents.clone());
        // The real count is not known until the transitions have been
        // advanced, and they are advanced against the placements this call
        // produces. So the frame is petrified settled and
        // `FrameMotion::advance` writes the measured activity onto it below,
        // along with the placements that are actually on screen and the
        // digest of them.
        let settled = TransitionActivity::default();
        let frame = match (self.memo.as_ref(), dirty.as_ref()) {
            (Some(memo), Some(dirty)) => {
                let (frame, stats) =
                    petrify_with_memo(seq, tree, &mut ctx_layout, memo, dirty, viewport, settled);
                self.last_reuse = stats;
                frame
            }
            _ => {
                self.last_reuse = ReuseStats::default();
                petrify(seq, tree, &mut ctx_layout, viewport, settled)
            }
        };
        // The context's borrows of the shaper, the cache and the extents end
        // here, which is what lets the audit below borrow them again.
        let phases = ctx_layout.profile;
        if let Some(mut extents) = audit_extents {
            self.audit_against_full(&frame, tree, viewport, theme, &mut extents);
        }
        if let (Some(pass), Some(phases)) = (profile.as_mut(), phases) {
            pass.petrify.docks += phases.docks;
            pass.petrify.measure += phases.measure;
            pass.petrify.place += phases.place;
            pass.petrify.resolve += phases.resolve;
            pass.petrify.digest += phases.digest;
            pass.petrifies += 1;
            pass.reused_nodes = self.last_reuse.reused_nodes;
            pass.replaced_nodes = self.last_reuse.replaced_nodes;
        }
        frame
    }

    /// Place `tree` again from nothing (a cold measure cache, `extents` as
    /// the incremental pass found it, no memo) and panic naming the first
    /// placement where `frame` differs. See [`Host::set_reuse_audit`].
    fn audit_against_full(
        &mut self,
        frame: &PetrifiedFrame,
        tree: ValidatedTree<'_>,
        viewport: Viewport,
        theme: &ThemeSnapshot,
        extents: &mut RowExtents,
    ) {
        let capacity = self.cache.capacity();
        let cache = self
            .audit_cache
            .get_or_insert_with(|| MeasureCache::with_capacity(capacity));
        cache.clear();
        cache.set_capacity(capacity);
        let mut content = HostedContent::new(&mut self.shaper, &self.measurers, &self.images);
        let mut ctx_layout = LayoutCtx {
            content: &mut content,
            rows: &mut self.app,
            cache,
            extents,
            state: &self.state,
            theme,
            theme_rev: viewport.theme_rev,
            scale: viewport.scale,
            text_scale: gorgon_petra::geom::Scale::ONE,
            scroll: ScrollStack::new(),
            reuse: None,
            anchors: AnchorRects::new(),
            profile: None,
            holding: gorgon_petra::layout::hold::Holding::default(),
        };
        let full = petrify(
            frame.seq,
            tree,
            &mut ctx_layout,
            viewport,
            TransitionActivity::default(),
        );
        if let Some(defect) = first_difference(frame, &full) {
            panic!(
                "reuse audit: the incremental frame is not the frame a full petrify places                  ({} reused, {} placed): {defect}",
                self.last_reuse.reused_nodes, self.last_reuse.replaced_nodes
            );
        }
    }

    /// Graft this pass's mounted tree onto the last one and fold what moved
    /// into the application's change set.
    ///
    /// The application rebuilds its tree from its state every pass (D-075),
    /// so a node it did not touch still arrives as a new allocation. The
    /// graft compares each node with its counterpart by key, hands back the
    /// old `Arc` for every subtree that is equal, and names the nodes whose
    /// own fields or child lists differ. Those names invalidate the measure
    /// cache here, and join the application's own set so `FrameMemo` re-places
    /// them. Everything else is measured from the cache and carried over.
    ///
    /// [`ChangeSet::All`] skips the graft: it already clears everything, and
    /// there is nothing to carry.
    fn graft_view(&mut self, tree: ViewNode, changes: ChangeSet) -> (Arc<ViewNode>, ChangeSet) {
        let tree = Arc::new(tree);
        if matches!(changes, ChangeSet::All) {
            return (tree, ChangeSet::All);
        }
        let mut moved = Vec::new();
        let tree = graft_shared(
            self.last_tree.as_ref(),
            tree,
            &mut KeyPath::root(),
            &mut moved,
        );
        if moved.is_empty() {
            return (tree, changes);
        }
        let moved: BTreeSet<String> = moved.into_iter().collect();
        let mut ids = match changes {
            ChangeSet::Nodes(ids) => ids,
            ChangeSet::None | ChangeSet::All => BTreeSet::new(),
        };
        let moved = ChangeSet::Nodes(moved);
        self.cache.apply(&moved);
        if let ChangeSet::Nodes(moved) = moved {
            ids.extend(moved);
        }
        (tree, ChangeSet::Nodes(ids))
    }

    /// Run one whole pass: input, view, petrify, paint, schedule.
    ///
    /// A caret already in flight, with no new input and no change to the
    /// viewport, skips view and petrify and paints the last picture with a
    /// new bar. Rebuilding the tree to move a 3 px underline is what made a
    /// 160 ms hop show three frames on a full page.
    ///
    /// Public and independent of `eframe` so a test or the driver can step the
    /// host without a window. Interactive windows call [`Self::pass_in_window`]
    /// so the GPU cache can attach.
    pub fn pass(&mut self, ctx: &Context) {
        let mut watch = Stopwatch::start(self.profile_clock);
        let mut profile = self.profile_clock.map(PassProfile::new);
        let (hits_before, misses_before) = self.cache.stats();
        // First, before the application is asked anything: a font install it
        // queues later in this pass must not be read back and overwritten.
        self.watch_atlas(ctx);
        // Before the snapshot is read, not after: a theme asked for on the
        // last pass has to be in force for this one, or the frame the
        // operator sees is one behind his own click.
        if let Some(theme) = self.app.theme_request() {
            self.presenter.publish(theme);
        }
        // The window zoom is the application's, through `zoom_request`.
        // egui's own Ctrl+Plus, Ctrl+Minus and Ctrl+0 change the same zoom
        // factor at the end of every pass, behind the application's back,
        // so a setting that names the zoom would no longer say what the
        // window shows, and a chord the application binds to those keys
        // would act twice. The keystrokes still reach the application.
        if ctx.options(|o| o.zoom_with_keyboard) {
            ctx.options_mut(|o| o.zoom_with_keyboard = false);
        }
        if let Some(zoom) = self.app.zoom_request()
            && zoom.is_finite()
            && zoom > 0.0
            && zoom != ctx.zoom_factor()
        {
            ctx.set_zoom_factor(zoom);
        }
        if let Some(rendering) = self.app.text_rendering_request() {
            let applied = self.set_text_rendering(Some(rendering));
            debug_assert!(
                applied.is_ok(),
                "the application asked for a text rendering out of range: {applied:?}"
            );
        }
        let snapshot = self.presenter.current();
        // Before anything reads the registry: a theme published since the
        // last pass may name a different set of tokens, and a tree accepted
        // against the old set would panic when this one resolved it.
        self.rebind_theme_if_stale(&snapshot);
        let scale = Scale::new(ctx.pixels_per_point()).unwrap_or(Scale::ONE);
        let screen = ctx.content_rect();
        let viewport = Viewport {
            size: Size::new(screen.width(), screen.height()),
            scale,
            theme_rev: snapshot.revision(),
            theme_mode: snapshot.mode(),
        };

        let had_input = self.deliver_input(ctx);
        // The window's close, after this pass's input so a press that
        // answered a quit question closes on the pass that heard it.
        if ctx.input(|i| i.viewport().close_requested()) && !self.app.close_requested() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.app.close_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.app.paste_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        // Every pass: egui starts each frame on the arrow, so a hand the
        // application still wants has to be named again.
        self.pointer_icon = self.app.pointer_icon().unwrap_or_default();
        if self.pointer_icon != gorgon_petra::input::PointerIcon::Default {
            ctx.set_cursor_icon(egui_cursor(self.pointer_icon));
        }
        // After the input, like the clipboard: a key handled this pass may be
        // the one that asked for the scroll. Resolved against the frame on
        // screen now, so a target already placed moves on this pass; one that
        // is not placed yet is tried again once this pass has placed its own.
        if let Some(request) = self.app.scroll_request() {
            self.pending_reveal = Some(request);
            self.reveal_corrections = 0;
        }
        let had_input = self.reveal_pending() || had_input;
        let had_input = self.scroll_by_pending() || had_input;
        if let Some(target) = self.app.focus_request() {
            self.pending_app_focus = Some(target);
            self.pending_app_focus_passes = 0;
        }
        // Before `publish_focus` below, so a target already on screen is
        // focused in the frame this pass places.
        let had_input = self.land_app_focus() || had_input;
        // After the input, not before: a press handled by this pass has to be
        // able to copy on this pass, or the operator's second press is what
        // copies what his first one selected.
        // Taken before the branch, never inside it: a request left sitting
        // here would be answered by whatever the *next* pass copied.
        let mine = self.pending_copy.take();
        // The application's request wins. It is the more specific answer, and
        // the two are different events anyway — the copy button is a press
        // and the chord is a keystroke.
        if let Some(text) = self.app.clipboard_request().or(mine) {
            ctx.copy_text(text);
        }
        // Same pass, same reason. A drop is input the window took before this
        // pass began, so the application sees it before it builds the view it
        // will be judged on.
        let dropped = dropped_paths(ctx);
        if !dropped.is_empty() {
            self.app.files_dropped(&dropped);
        }
        self.serve_file_dialog(ctx);
        // Input may have moved focus or the pointer; the negotiation below
        // reads `LayoutState`, so publish both before the frame is measured
        // rather than after it is painted. A move published here needs no
        // repaint request: this pass's own frame is placed from it, ring,
        // hover and all.
        let _ = self.publish_focus();
        let _ = self.publish_pointer();

        // The clock goes to the application before its change set is read,
        // so a view that depends on the clock can name what the clock moved.
        // Kept on the host too: contributed ambient spinners resubmit from
        // this value at mount time without the publisher republishing.
        let now = ctx.input(|input| input.time);
        self.pass_clock = now;
        self.app.tick(now);
        // The pending-sequence timeout (FR-013) runs on the same clock in the
        // same breath: an in-flight chord sequence that has expired is gone
        // before this pass's frame is built, so the indicator leaves on time
        // rather than on the next keystroke.
        let _ = self.dispatcher.tick(now);
        // Immediately after the clock and not later: the application has just
        // been told what time it is, so this is the first moment it can name
        // a deadline measured against it.
        if let Some(at) = self.app.wake_at()
            && at.is_finite()
        {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).max(0.0)));
        }
        // Read before the reuse check, not after it: a change set is the
        // application saying its view may differ, which a pass that paints
        // the last picture would never show. A shell that applied an undo
        // from its daemon while the caret flew kept the pre-undo divider
        // value on screen and in the semantic tree for the rest of the
        // flight.
        let changes = self.app.take_changes();
        // A measurement input that lives outside the tree moved since the
        // last frame: whatever the application says, every size and every
        // carried placement may be stale.
        let images = self.images.revision();
        let changes = if std::mem::take(&mut self.content_stale) || images != self.images_seen {
            self.images_seen = images;
            ChangeSet::All
        } else {
            changes
        };
        if matches!(changes, ChangeSet::All) {
            self.memo = None;
        }
        // Theme and scale are global inputs to every measurement, so a change
        // to either invalidates wholesale; content changes are the
        // application's change set, applied here so no host wiring can skip
        // the ancestor walk it requires. Applied before the reuse check and
        // on every pass that read the set: reading it consumed it, so a
        // flight pass that paints the last picture and drops the set would
        // leave the measurements it names standing for every later frame. A
        // contribution's regrown component is named only by such a set (its
        // authored tree does not move), and an accordion body mounted during
        // a caret flight then laid out inside its collapsed item's cached
        // height, at zero height, for good.
        self.cache
            .retain_theme_and_scale(viewport.theme_rev, viewport.scale);
        self.cache.apply(&changes);
        let mut authored = None;
        if self.can_reuse_frame(&viewport, had_input) {
            match self.flight_view(&changes) {
                None => {
                    // A declared id this pass consumed and no frame placed
                    // would never reach the memo: the next frame could carry
                    // that node over. An empty set declared nothing beyond
                    // the tree, and the tree did not move.
                    if matches!(&changes, ChangeSet::Nodes(ids) if !ids.is_empty()) {
                        self.memo = None;
                    }
                    let tokens = WithCoverage::new(snapshot.as_ref(), self.text_applied.coverage);
                    self.paint_caret_on_last_frame(ctx, &tokens);
                    return;
                }
                Some(changed) => authored = Some(changed),
            }
        }

        // The application's tree, then every contributed surface spliced into
        // it. In this order and not the other: a contribution mounts *into* a
        // node the application declares, so there is nothing to mount into
        // until the application has answered. Each contribution was expanded
        // and accepted when it was set; this splices the results.
        if let Some(p) = profile.as_mut() {
            p.input = watch.lap();
        }
        let authored = authored.unwrap_or_else(|| self.app.view());
        if let Some(p) = profile.as_mut() {
            p.view = watch.lap();
        }
        self.last_authored = Some(authored.clone());
        let app_tree = self.mount_contributions(authored);
        if let Some(p) = profile.as_mut() {
            p.mount = watch.lap();
        }
        let (app_tree, changes) = self.graft_view(app_tree, changes);
        if let Some(p) = profile.as_mut() {
            p.diff = watch.lap();
        }
        // `refusal_view` only exists to be assigned into on the error arm
        // below; the `let` with no initializer is what lets the borrow
        // minted there outlive the `match` (a binding declared outside the
        // arm that assigns it). Both arms mint through the same `validate`
        // call that decided Ok/Err — the happy path pays for exactly one
        // walk of the tree, not two.
        let refusal_tree;
        let mut refused = false;
        let tree = match validate(&app_tree, &self.registry) {
            Ok(validated) => validated,
            // A refused tree is a bug in the application, and the operator
            // has to be able to see which node. Painting the violations is
            // louder than a log line and does not take the window down.
            // `refusal_view` is authored by this crate, not the application,
            // so it is expected to validate; a violation in the view built to
            // report violations would be this crate's own bug, and the
            // `expect` says so by name rather than laying out a tree nothing
            // ever accepted.
            //
            // Validated against the shipped vocabulary, not `self.registry`:
            // `refusal_view` references this crate's own shipped names
            // (`surface.base`, `status.down`), and an application's registry
            // is under no obligation to have declared them — its vocabulary
            // is its own design system, which may not ship either name. The
            // fallback view this crate paints when *that* vocabulary refuses
            // a tree must not itself depend on it.
            Err(errors) => {
                refused = true;
                refusal_tree = refusal_view(&errors.to_string());
                validate(
                    &refusal_tree,
                    &Registry::with_vocabulary(standard_vocabulary()),
                )
                .expect("gorgon-petra-egui's own refusal_view must validate")
            }
        };

        if let Some(p) = profile.as_mut() {
            p.validate = watch.lap();
        }
        // A refused tree is not the one the memo or the graft base describe,
        // and the refusal view is not the application's tree: the next pass
        // starts both from nothing rather than carry a frame across it.
        let reuse = (!refused).then_some(&changes);
        if refused {
            self.memo = None;
        }
        let scopes = surface_scopes(&tree);
        let taking = focus_taking_surfaces(&tree);
        // Read before any reconciliation below can move it: this is where
        // focus stood while the *previous* frame's overlays were still
        // mounted, which is the only moment that can answer "was focus
        // inside the overlay that just closed" —
        // `reseat_focus_taking_surfaces` needs that answer and
        // `FocusTree::update`'s vanished-focus rule has already destroyed it
        // by the time that call runs.
        let focus_before = self.focus.current().map(str::to_owned);
        let extents_before = self.extents.revision();
        // One pass mark per petrified frame, not per egui pass: a caret
        // flight that returned above paints the last picture and asks for no
        // measurement, so counting it would age this frame's working set out
        // of the live set while the window blinks. Here, and not inside
        // `petrify_frame`, because the focus reconciliation below petrifies
        // the same frame again.
        self.cache.begin_pass();
        self.shaper.begin_pass();
        let mut frame = self.petrify_frame(tree, viewport, snapshot.as_ref(), reuse, &mut profile);

        // `state.focused` was set from the *last* pass's reconciliation,
        // against the *last* pass's geometry. Nothing about this pass's own
        // layout was known then, so a stationary focus (no Tab, no pointer
        // move — `pending_focus` is the in-flight case those two already
        // handle, and a frame mid-transition to a *new* target already
        // tolerates one stale-but-visible frame, see `publish_focus`'s
        // caller below) can still come out the other side of *this*
        // petrify sitting somewhere its own clip no longer reaches: a
        // fiber list gaining a row while `ticker` stayed selected, a panel
        // that used to fit its window and no longer does. Painting that is
        // exactly the one thing `blind_focus` exists to catch, so it has
        // to be corrected before paint, not after.
        //
        // Try the same fix `step_focus` already applies for Tab first —
        // scroll the focused node's own `Scroll` ancestor back into view,
        // keeping the operator's selection — and only fall back to
        // `FocusTree::update`'s vanished-focus rule (moving focus to
        // whatever is reachable instead) when there is no ancestor to
        // scroll, or the scroll did not reach (`write_scroll_offset`'s
        // clamp is one frame stale by construction, so it can fall short).
        // `ValidatedTree` is `Copy`, so a second `petrify` against the same
        // tree is the cost of re-checking, and it only runs on the rare
        // frame this reconciliation finds something to fix.
        if !self.focus_in_flight()
            && frame
                .placements
                .iter()
                .any(|p| p.semantics.focused && !p.is_visible())
        {
            if let Some(id) = self.state.focused.clone()
                && self.scroll_into_view(&frame, &id)
            {
                frame = self.petrify_frame(tree, viewport, snapshot.as_ref(), reuse, &mut profile);
            }
            if frame
                .placements
                .iter()
                .any(|p| p.semantics.focused && !p.is_visible())
            {
                self.reconcile_focus(&frame, &scopes);
                if self.publish_focus() {
                    frame =
                        self.petrify_frame(tree, viewport, snapshot.as_ref(), reuse, &mut profile);
                }
            }
        }
        // The frame as petrified, against the state it read, is what the
        // next pass compares against. Kept before transitions rewrite it.
        self.memo = (!refused).then(|| {
            FrameMemo::adopt(
                Arc::clone(&app_tree),
                frame.clone(),
                self.state.clone(),
                viewport.theme_rev,
                viewport.scale,
            )
        });
        self.last_tree = (!refused).then(|| Arc::clone(&app_tree));
        if let Some(p) = profile.as_mut() {
            // The petrify calls ran inside this lap and are counted on their
            // own; what is left is the walks around them.
            p.around = watch.lap() - p.petrify.total();
        }

        // Layout negotiated the targets; this interpolates the result and
        // rewrites the frame into what is actually painted, activity, digest
        // and all (`gorgon_petra::anim::engine`). A frame with nothing moving
        // comes back untouched, so an idle window's frame is byte-identical
        // to what `petrify` produced.
        // A collection that measured rows above its first visible row moved
        // that row in its ledger; move the scroll by the same distance so
        // the row stays where the operator sees it on the next frame. This
        // frame already shows it there. Any new measurement also changed a
        // content extent this frame measured before it, so one more frame
        // shows the extent the rows now add up to.
        if self.apply_extent_shifts() | (self.extents.revision() != extents_before) {
            ctx.request_repaint();
        }

        let decision = self.motion.advance(ctx, &mut frame, &tree);
        if let Some(p) = profile.as_mut() {
            p.motion = watch.lap();
        }

        // Tick against the frame about to be painted, not the post-petrify
        // reconciliation: Tab is published before petrify, so this pass
        // already names the new node and the bar can leave on the same frame.
        let now = ctx.input(|input| input.time);
        self.tick_caret(&frame, now);
        let tokens = WithCoverage::new(snapshot.as_ref(), self.text_applied.coverage);
        let mut report = self.paint_and_bake_scene(ctx, &frame, &tokens);
        if let Some(p) = profile.as_mut() {
            p.paint = watch.lap();
        }
        // A Tab or an application focus request scrolling toward an
        // off-screen target leaves the old focus off screen for the passes
        // the scroll takes. Say so in the report instead of failing the
        // pass, and only while that move is in flight.
        if self.focus_in_flight()
            && report.blind_focus > 0
            && frame
                .placements
                .iter()
                .any(|p| p.semantics.focused && !p.is_visible())
        {
            report.mark_focus_in_transit();
        }
        // Every field `PaintReport::is_complete` reads, including the two
        // this message used to omit. A failure that printed "0 silent" and
        // counts that summed correctly could not explain itself: the reader
        // was left to rediscover that `blind_focus` and `missing_assets`
        // are also part of the predicate.
        debug_assert!(
            report.is_complete(),
            "a paint pass must account for every placement and leave none \
             silent: {} drawn + {} clipped + {} empty + {} silent of {} \
             placement(s), desynced={}, blind_focus={}, missing_assets={}",
            report.drawn,
            report.skipped_clipped,
            report.empty,
            report.silent,
            report.placements,
            report.desynced,
            report.blind_focus,
            report.missing_assets
        );

        // The frame is placed, so this is the reconciliation point for
        // everything the block above does not already cover: `update`
        // carries the focused node forward, or applies the vanished-focus
        // rule when it is gone. Doing it here rather than at the top of the
        // next pass is what keeps an event arriving between two frames
        // aimed at a node that still exists.
        self.reconcile_focus(&frame, &scopes);
        // A `step_focus` that deferred its move (the target was not visible
        // yet, only scrolled toward) tries again here, now that `order` is
        // built from the frame the scroll actually reached. A target the
        // scroll fell short of (see `write_scroll_offset`'s clamp doc) is
        // left to whatever `update` above already chose, rather than erred
        // on — the same "best effort, never broken" choice
        // `seat_pointer_focus` makes for a press that names no focusable
        // ancestor.
        if let Some(target) = self.pending_focus.take() {
            self.land_pending_focus(ctx, &frame, target, decision.activity.running > 0);
        }
        // An application focus request this frame placed the target for.
        // The frame just painted shows the old ring, so one more pass.
        if self.land_app_focus_on(&frame) && self.publish_focus() {
            ctx.request_repaint();
        }
        if self.pending_app_focus.is_some() {
            self.pending_app_focus_passes += 1;
            if self.pending_app_focus_passes >= PENDING_FOCUS_PASSES {
                self.pending_app_focus = None;
                self.pending_app_focus_passes = 0;
            }
        }
        self.enter_open_modal(&frame, &scopes);
        self.reseat_focus_taking_surfaces(&frame, &taking, focus_before.as_deref());
        // The pointer's half of the same reconciliation, and it needs the new
        // placements for the same reason focus does: a captured node that is
        // gone has no successor, and hover is a fact about the picture on
        // screen rather than about the last event — a node that moved out
        // from under a stationary pointer stops being hovered here, without
        // waiting for a move that may never come.
        if let Some(ended) = self.pointer.reconcile(&frame, &scopes) {
            self.app
                .handle(&ended.event(), &ended.route(), Some(&frame));
        }
        let moved_focus = self.publish_focus();
        // `|`, not `||`: both have to run. Publishing is what writes the
        // projection, so short-circuiting the second would leave `hovered`
        // stale on every frame that also moved focus.
        if moved_focus | self.publish_pointer() {
            // The frame just painted was placed from the *previous* focus and
            // the *previous* pointer snapshot, so its ring is on the wrong
            // node, or a hovered control is lit that is no longer under the
            // pointer. Every move that reaches here happens after petrify by
            // necessity — the vanished-focus rule, a modal taking focus, and
            // hover re-derivation all need the new placements to decide — so
            // the only honest fix is to ask for one more frame. Without this
            // the indicator waits for the next unrelated event, which on an
            // idle window is forever.
            //
            // **Exactly one** extra frame, which is what keeps SC-002 intact
            // (`tests/idle_audit.rs`): the next pass reconciles against a
            // frame placed from the snapshot it is reconciling, both
            // `publish` calls report no move, and nothing more is requested.
            ctx.request_repaint();
        }

        // The screen reader hears the frame that was just painted, not the
        // tree the application described (FR-027): one projection, from the
        // placements, so a divergence between what an assistive technology
        // announces and what a driver asserts is impossible by construction
        // rather than by discipline.
        //
        // After the focus reconciliation above on purpose. `frame` was placed
        // from the *previous* focus, so its `focused` flags describe the ring
        // that is on screen — which is the thing a reader should announce. The
        // `publish_focus` branch above already asks for one more frame when
        // that ring moved, and this publishes again on that frame.
        //
        // `publish` self-registers its plugin, and the plugin is what makes
        // this survive: `egui::Context::end_pass` writes its own AccessKit
        // update — one `Role::Window` root, since Petra builds no `Ui` — and
        // only `Plugin::output_hook` runs late enough to replace it. Assigning
        // the field from here would be silently undone the moment a real
        // screen reader attached and eframe turned egui's generation on.
        if let Some(tree) = gorgon_petra::semantic::project(&frame) {
            crate::accesskit::publish(ctx, &tree);
        }

        self.schedule(ctx, &frame);
        if self.caret.is_moving() {
            ctx.request_repaint();
        }
        self.place_frame(frame);
        // A request this frame placed the target for: write the offset and
        // ask for exactly one more frame to show it.
        if self.reveal_pending() {
            ctx.request_repaint();
        }
        // Input for the *next* pass is routed against this frame, so the
        // policies it was placed with have to survive with it. Recomputing
        // `surface_scopes` at input time would read the tree the application
        // has since changed, and hit-test the frame on screen against scopes
        // that no longer describe it.
        self.last_scopes = scopes;
        self.last_report = Some(report);
        // The pass already paid for this and nothing on the frame path can
        // act on it, so the only question left is whether it survives the
        // pass. It must: a repaint Petra did not make is the one way SC-002
        // breaks that Petra cannot prevent, and an operator who cannot read
        // the count has no way to find out. See `Host::decision`.
        self.last_motion = Some(decision);
        if let Some(mut p) = profile {
            p.after = watch.lap();
            p.total = watch.since_start();
            let (hits, misses) = self.cache.stats();
            p.measure_hits = hits - hits_before;
            p.measure_misses = misses - misses_before;
            self.profile = Some(p);
        }
    }

    /// Whether this pass can paint the last petrified picture with a new
    /// caret instead of asking the application for a tree.
    ///
    /// Input, a viewport change, a running transition and an application
    /// change set each need a new petrify. A caret in flight does not: the
    /// bar is not a placement.
    fn can_reuse_frame(&self, viewport: &Viewport, had_input: bool) -> bool {
        if had_input || !self.caret.is_moving() {
            return false;
        }
        // A contribution set that changed since the last frame has to reach
        // the screen on this pass. Without this a surface mounted while the
        // focus caret happened to be mid-hop would wait out the hop before
        // appearing, because this path paints the last picture and never asks
        // for a tree.
        if self.prepared_stale {
            return false;
        }
        // A slot change after the last petrify means the picture on screen is
        // outdated; the hop must not paint it again. The next pass folds the
        // new slot values.
        if self.slots_stale {
            return false;
        }
        if self.app.view_is_stale() {
            return false;
        }
        let Some(frame) = self.last_frame.as_ref() else {
            return false;
        };
        frame.viewport == *viewport && !wants_frame(frame.transitions)
    }

    /// The tree a pass that could fly the caret over the last picture has to
    /// build instead, or [`None`] when the application has not changed.
    ///
    /// [`ChangeSet::None`] is the application saying nothing moved, and is
    /// believed without a view. Any other set is checked against the tree
    /// the last frame was built from: most applications cannot name the
    /// nodes that moved and answer [`ChangeSet::All`] on every pass, and a
    /// view that equals the last one keeps the cheap flight, which skips
    /// petrify and paint. A view that differs is returned so the pass builds
    /// it without asking twice.
    fn flight_view(&mut self, changes: &ChangeSet) -> Option<ViewNode> {
        if matches!(changes, ChangeSet::None) {
            return None;
        }
        let tree = self.app.view();
        (self.last_authored.as_ref() != Some(&tree)).then_some(tree)
    }

    /// Tick the caret against the last petrified frame and paint that
    /// picture. The application is not asked for a view; the hop is paint
    /// only.
    fn paint_caret_on_last_frame(&mut self, ctx: &Context, colors: &dyn crate::paint::TokenSource) {
        let frame = self
            .last_frame
            .take()
            .expect("can_reuse_frame required a petrified frame");
        let now = ctx.input(|input| input.time);
        self.tick_caret(&frame, now);
        let report = if self.hop_blit {
            self.paint_scene_texture(ctx, &frame, colors)
        } else if self.scene.is_empty() {
            self.paint_and_bake_scene(ctx, &frame, colors)
        } else {
            self.paint_cached_scene(ctx, &frame, colors)
        };
        debug_assert!(
            report.is_complete(),
            "a reused paint pass must still account for every placement: \
             {} drawn + {} clipped + {} empty + {} silent of {} \
             placement(s), desynced={}",
            report.drawn,
            report.skipped_clipped,
            report.empty,
            report.silent,
            report.placements,
            report.desynced
        );
        self.note_hop_pass();
        if self.caret.is_moving() {
            ctx.request_repaint();
        } else {
            self.scene.clear();
            self.hop_blit = false;
        }
        self.place_frame(frame);
        self.last_report = Some(report);
    }

    /// Whether the focus indicator is withheld this frame: no input has
    /// arrived yet ([`Self::keyed`]), or the last choice was a press and the
    /// focused node asked for quiet after one.
    fn focus_quiet(&self, frame: &PetrifiedFrame) -> bool {
        if !self.keyed {
            return true;
        }
        !self.focus_visible
            && frame
                .placements
                .iter()
                .find(|p| p.semantics.focused)
                .is_some_and(|p| p.semantics.focus_quiet_on_press)
    }

    fn caret_overlay(&self, frame: &PetrifiedFrame) -> Option<CaretOverlay> {
        let scale = frame.viewport.scale;
        let page = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(frame.viewport.size.w, frame.viewport.size.h),
        );
        if self.focus_quiet(frame) {
            // Hidden, not absent: an absent overlay tells the painter to
            // jump onto the focused node itself.
            return Some(CaretOverlay {
                picture: CaretPicture::Hidden,
                clip: page,
            });
        }
        let clip = caret_clip_limit(self.caret.clip(), self.caret.is_moving(), page, scale);
        let bands = self.caret.bands()?;
        let picture = if self.caret.is_moving() {
            CaretPicture::Flying(bands)
        } else {
            CaretPicture::Settled {
                mark: self.caret.mark(),
                figure: self.caret.figure(),
                radius: self.caret.radius().map(str::to_owned),
            }
        };
        Some(CaretOverlay { picture, clip })
    }

    fn tick_caret(&mut self, frame: &PetrifiedFrame, now: f64) {
        let scale = frame.viewport.scale;
        // A hidden indicator has no position to keep, so the first key after
        // a press shows it where focus is instead of flying in from the last
        // keyboard stop.
        let target = if self.focus_quiet(frame) {
            None
        } else {
            focused_caret_target(frame)
        };
        match target {
            Some(target) => {
                self.caret.tick(
                    Some(crate::focus_caret::CaretDest {
                        id: target.id,
                        mark: target.mark,
                        bands: caret_bands(target.mark, target.figure, scale),
                        figure: target.figure,
                        radius: target.radius,
                        clip: target.clip,
                        // Only a key flies the caret. After a press the
                        // eye is on the pointer, and a flight from the last
                        // stop streaks across the window to get there.
                        fly: self.focus_visible,
                    }),
                    now,
                );
            }
            None => self.caret.tick(None, now),
        }
    }

    /// Paint the petrified picture, tessellate it once, and keep the meshes
    /// so a hop can replay them. When a wgpu state is bound, also render
    /// those primitives into an offscreen texture. The caret is drawn after
    /// the bake so it is not frozen into the cache.
    fn paint_and_bake_scene(
        &mut self,
        ctx: &Context,
        frame: &PetrifiedFrame,
        colors: &dyn crate::paint::TokenSource,
    ) -> PaintReport {
        let overlay = self.caret_overlay(frame);
        let page = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(frame.viewport.size.w, frame.viewport.size.h),
        );
        let mut report = paint_frame_with_caret(
            &ctx.layer_painter(petra_layer()),
            frame,
            &mut self.shaper,
            colors,
            &self.painters,
            &mut self.images,
            // An empty overlay: the frame painter draws no settled ring,
            // because the caret is drawn below, after the bake.
            Some(CaretOverlay {
                picture: CaretPicture::Hidden,
                clip: page,
            }),
        );
        self.full_paints = self.full_paints.saturating_add(1);
        if self.caret.is_moving() {
            let primitives = self.tessellate_layer(ctx);
            self.store_cpu_meshes(&primitives);
            let ready = self.capture_scene_texture(ctx, &primitives, colors);
            self.hop_blit = ready;
            if ready {
                // Bake waited; the front holds this pass's picture. Blit it
                // now so the hop never switches from meshes to a texture.
                self.replace_layer_with_blit(ctx, page);
            } else {
                self.replace_layer_with_meshes(ctx);
            }
        } else {
            self.scene.clear();
            self.hop_blit = false;
        }
        if let Some(overlay) = overlay
            && paint_caret_overlay(
                &ctx.layer_painter(petra_layer()),
                &overlay,
                colors,
                frame.viewport.scale,
                &mut report,
            )
        {
            report.focus_rings += 1;
        }
        self.note_hop_pass();
        report
    }

    fn note_hop_pass(&mut self) {
        if self.caret.is_moving() {
            self.hop_passes = self.hop_passes.saturating_add(1);
        } else if self.hop_passes > 0 {
            self.last_hop_passes = self.hop_passes;
            self.hop_passes = 0;
        }
    }

    fn paint_cached_scene(
        &mut self,
        ctx: &Context,
        frame: &PetrifiedFrame,
        colors: &dyn crate::paint::TokenSource,
    ) -> PaintReport {
        let painter = ctx.layer_painter(petra_layer());
        for (clip, mesh) in &self.scene {
            painter
                .with_clip_rect(*clip)
                .add(egui::Shape::mesh(Arc::clone(mesh)));
        }
        self.finish_cached_paint(&painter, frame, colors)
    }

    fn paint_scene_texture(
        &mut self,
        ctx: &Context,
        frame: &PetrifiedFrame,
        colors: &dyn crate::paint::TokenSource,
    ) -> PaintReport {
        let painter = ctx.layer_painter(petra_layer());
        let page = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(frame.viewport.size.w, frame.viewport.size.h),
        );
        if let Some(shape) = self.scene_blit_shape(page) {
            painter.add(shape);
        }
        self.finish_cached_paint(&painter, frame, colors)
    }

    fn finish_cached_paint(
        &self,
        painter: &egui::Painter,
        frame: &PetrifiedFrame,
        colors: &dyn crate::paint::TokenSource,
    ) -> PaintReport {
        let mut report = self.last_report.clone().unwrap_or_else(|| PaintReport {
            placements: frame.placements.len(),
            drawn: frame.placements.len(),
            desynced: frame.placements.len() != frame.content.len(),
            ..PaintReport::default()
        });
        report.focus_rings = 0;
        report.blind_focus = 0;
        report.focus_in_transit = 0;
        if let Some(overlay) = self.caret_overlay(frame)
            && paint_caret_overlay(painter, &overlay, colors, frame.viewport.scale, &mut report)
        {
            report.focus_rings += 1;
        }
        report
    }

    fn tessellate_layer(&self, ctx: &Context) -> Vec<egui::epaint::ClippedPrimitive> {
        let layer = petra_layer();
        let ppp = ctx.pixels_per_point();
        let shapes: Vec<egui::epaint::ClippedShape> = ctx.graphics(|g| {
            g.get(layer)
                .map(|list| list.all_entries().cloned().collect())
                .unwrap_or_default()
        });
        ctx.tessellate(shapes, ppp)
    }

    fn store_cpu_meshes(&mut self, primitives: &[egui::epaint::ClippedPrimitive]) {
        self.scene.clear();
        self.scene.reserve(primitives.len());
        for primitive in primitives {
            if let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive {
                self.scene
                    .push((primitive.clip_rect, Arc::new(mesh.clone())));
            }
        }
    }

    fn replace_layer_with_meshes(&self, ctx: &Context) {
        let layer = petra_layer();
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let n = list.all_entries().len();
            for i in 0..n {
                list.reset_shape(egui::layers::ShapeIdx(i));
            }
            for (clip, mesh) in &self.scene {
                list.add(*clip, egui::Shape::mesh(Arc::clone(mesh)));
            }
        });
    }

    fn replace_layer_with_blit(&self, ctx: &Context, page: egui::Rect) {
        let Some(shape) = self.scene_blit_shape(page) else {
            return;
        };
        let layer = petra_layer();
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let n = list.all_entries().len();
            for i in 0..n {
                list.reset_shape(egui::layers::ShapeIdx(i));
            }
            list.add(page, shape);
        });
    }

    fn capture_scene_texture(
        &mut self,
        ctx: &Context,
        primitives: &[egui::epaint::ClippedPrimitive],
        colors: &dyn crate::paint::TokenSource,
    ) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(gpu) = self.gpu.clone() else {
                return false;
            };
            let size = physical_window_px(ctx);
            let clear = colors.color("surface.base").unwrap_or(egui::Color32::BLACK);
            crate::scene_cache::SceneCache::capture(
                &mut self.scene_tex,
                &gpu,
                ctx,
                primitives,
                size,
                ctx.pixels_per_point(),
                clear,
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (ctx, primitives, colors);
            false
        }
    }

    fn scene_texture_has_front(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.scene_tex
                .as_ref()
                .is_some_and(|cache| cache.has_front())
        }
        #[cfg(target_arch = "wasm32")]
        false
    }

    fn scene_blit_shape(&self, page: egui::Rect) -> Option<egui::Shape> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.scene_tex
                .as_ref()
                .filter(|cache| cache.has_front())
                .map(|cache| cache.blit_shape(page))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = page;
            None
        }
    }

    /// Seat focus inside the frontmost blocking surface when it is outside
    /// every one of them.
    ///
    /// [`FocusTree`] traps traversal inside a modal's scope, but only once
    /// focus is *in* it: `next`/`previous` cycle within the current scope, so
    /// a modal that opens while focus sits on the page behind it would never
    /// be reached by Tab at all. Deciding that a modal takes focus when it
    /// opens is a host policy, which is why it lives here and not in the focus
    /// module.
    ///
    /// Two deliberate no-ops: focus already inside *some* blocking scope is
    /// left alone (a second modal opening over an open one does not steal it —
    /// stacked modals need a rule this spec does not have yet), and a modal
    /// with nothing focusable in it does not empty the focus tree.
    fn enter_open_modal(&mut self, frame: &PetrifiedFrame, scopes: &BTreeMap<String, InputPolicy>) {
        if self.focus.active_scope().is_some() {
            return;
        }
        let Some(modal) = frame
            .paint_order()
            .into_iter()
            .rev()
            .find(|p| scopes.get(&p.id) == Some(&InputPolicy::Block))
            .map(|p| p.id.clone())
        else {
            return;
        };
        let Some(target) = self
            .focus
            .order()
            .iter()
            .find(|id| self.focus.scope_of(id) == Some(modal.as_str()))
            .cloned()
        else {
            return;
        };
        if let Err(err) = self.focus.focus(&target) {
            debug_assert!(
                false,
                "a node this frame's own focus order lists was refused focus: {err}"
            );
        }
    }

    /// Move focus into a focus-claiming overlay that just opened, and back
    /// out of one that just closed.
    ///
    /// [`gorgon_petra::tree::Props::takes_focus`] is the declaration; this is
    /// the timing, which is the host's half of the split this module's doc
    /// draws ("`gorgon-petra` decides *what* focus does, this crate decides
    /// *when*"). Carbon's `Menu` is the component that asks for it:
    /// `Menu.js`'s `handleOpen` stores `document.activeElement` and focuses
    /// the list, an effect seats item 0, and `handleClose` calls
    /// `returnFocus`.
    ///
    /// `focus_before` is where focus stood before this pass's reconciliation
    /// touched it — [`Host::pass`] reads it before petrify. It is what the
    /// return half tests: focus goes back to the opener **only when it was
    /// still inside the overlay that closed**. Without that test a press on
    /// some other control would open with that control focused (the press
    /// seats focus before petrify) and then be yanked back to a trigger the
    /// operator had already left.
    ///
    /// Three deliberate no-ops. An overlay with nothing focusable inside is
    /// still recorded as open, so it does not try again every frame, and it
    /// hands nothing back when it goes. A refused
    /// [`FocusTree::focus`] — the opener has since been disabled or
    /// unmounted, or a blocking scope has opened over it — leaves focus
    /// wherever the vanished-focus rule already put it, which is the same
    /// "best effort, never broken" choice [`Host::seat_pointer_focus`] makes.
    /// And an overlay that is placed but clipped out of sight is not open for
    /// this purpose: [`Placement::is_visible`] is the same test
    /// [`FocusTree`] uses to decide what is reachable at all.
    fn reseat_focus_taking_surfaces(
        &mut self,
        frame: &PetrifiedFrame,
        taking: &BTreeSet<String>,
        focus_before: Option<&str>,
    ) {
        let present: BTreeSet<&str> = frame
            .placements
            .iter()
            .filter(|p| p.is_visible() && taking.contains(&p.id))
            .map(|p| p.id.as_str())
            .collect();
        let closed: Vec<(String, Option<String>)> = self
            .focus_taking
            .iter()
            .filter(|(id, _)| !present.contains(id.as_str()))
            .map(|(id, opener)| (id.clone(), opener.clone()))
            .collect();
        for (id, opener) in closed {
            self.focus_taking.remove(&id);
            let was_inside = focus_before.is_some_and(|f| f.starts_with(&format!("{id}/")));
            if was_inside && let Some(target) = opener {
                let _ = self.focus.focus(&target);
            }
        }
        let opened: Vec<String> = present
            .iter()
            .filter(|id| !self.focus_taking.contains_key(**id))
            .map(|id| (*id).to_owned())
            .collect();
        for id in opened {
            let opener = self.focus.current().map(str::to_owned);
            let inside = format!("{id}/");
            if let Some(first) = self
                .focus
                .order()
                .iter()
                .find(|node| node.starts_with(&inside))
                .cloned()
            {
                let _ = self.focus.focus(&first);
            }
            self.focus_taking.insert(id, opener);
        }
    }

    /// Copy the focus tree's current node into the state the engine reads and
    /// the router aims with, and report whether that moved it. The one
    /// direction the copy runs is deliberate: [`FocusTree`] is the owner,
    /// `LayoutState::focused` is the projection.
    ///
    /// The answer matters because the projection is also what the focus ring
    /// is painted from: a move published *after* this pass petrified is a move
    /// this pass's picture does not show.
    fn publish_focus(&mut self) -> bool {
        let current = self.focus.current().map(str::to_owned);
        if self.state.focused == current {
            return false;
        }
        self.state.focused = current;
        // After the projection is written, so an application that reads
        // focus back during the call sees the node it is being told about.
        self.app.focus_changed(self.state.focused.as_deref());
        true
    }

    /// Copy the pointer snapshot into the state the engine reads, and report
    /// whether that moved anything. [`Host::publish_focus`]'s peer, with the
    /// same one-way rule: [`PointerState`] is the owner and `LayoutState` is
    /// the projection.
    ///
    /// All three members are published together and the answer is one
    /// `bool`, because they move together: a press sets `pressed` and
    /// `capture` in the same event, and asking for a repaint once per member
    /// would ask three times for one picture.
    /// Open a dialog the application asked for, and deliver one that has
    /// answered.
    ///
    /// Both halves in one place because they are one story told over several
    /// passes: a press asks, a thread browses, and some later pass hands the
    /// paths to [`App::files_dropped`] — the same door a drop comes through,
    /// so an application cannot tell a picked file from a dropped one.
    ///
    /// **The dialog runs on its own thread.** `rfd`'s blocking API on the
    /// frame thread would stop the window for as long as the operator
    /// browses, which on a portal dialog is unbounded. A `std` thread and an
    /// `mpsc` channel rather than an async runtime: this host has no
    /// executor, and pulling one in to await a single dialog would be the
    /// larger change.
    ///
    /// The repaint request on delivery is not optional. Nothing else wakes
    /// the window when a thread finishes minutes after the last input, so
    /// without it the picked files sit in the channel until the operator
    /// happens to move the mouse.
    #[cfg(not(target_arch = "wasm32"))]
    fn serve_file_dialog(&mut self, ctx: &Context) {
        if let Some(rx) = self.picking.as_ref() {
            match rx.try_recv() {
                Ok(paths) => {
                    self.picking = None;
                    if !paths.is_empty() {
                        self.app.files_dropped(&paths);
                        ctx.request_repaint();
                    }
                }
                // The thread ended without sending: the operator cancelled,
                // or the portal failed. Either way there is nothing to
                // deliver and the slot is free again.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.picking = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(pick) = self.app.file_request() else {
            return;
        };
        if self.picking.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("petra-file-dialog".to_owned())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new();
                if !pick.extensions.is_empty() {
                    let names: Vec<&str> = pick.extensions.iter().map(String::as_str).collect();
                    dialog = dialog.add_filter("files", &names);
                }
                let picked = if pick.multiple {
                    dialog.pick_files().unwrap_or_default()
                } else {
                    dialog.pick_file().into_iter().collect()
                };
                // Send before the repaint: the pass this wakes has to find
                // the paths already in the channel, or it wakes for nothing
                // and the next delivery waits for the pass after that.
                let _ = tx.send(picked);
                ctx.request_repaint();
            });
        // A host that cannot spawn a thread is a host under a resource limit,
        // and the honest answer is that no dialog opened. Dropping `rx` on
        // that path leaves `picking` at `None`, so the next request tries
        // again rather than being wedged behind a dialog that never was.
        if spawned.is_ok() {
            self.picking = Some(rx);
        }
    }

    /// Seat an already-answered dialog: the picking thread has sent its
    /// paths and ended, which is the state the operator leaves behind by
    /// choosing files.
    ///
    /// Test-only, and it exists because the thread that normally fills this
    /// slot opens a window on the operator's desktop. No automated check in
    /// this workspace may do that, so the half that *can* be driven — the
    /// drain in [`Host::serve_file_dialog`], which is what actually reaches
    /// [`App::files_dropped`] — is driven from here instead. The spawn
    /// itself stays unverified, and is documented as such.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn seat_picked_dialog(&mut self, paths: Vec<std::path::PathBuf>) {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(paths).expect("the receiver is alive on this line");
        self.picking = Some(rx);
    }

    /// wasm has no `rfd` and no threads to run one on. A page asking for a
    /// dialog gets none, and says so by nothing arriving at
    /// [`App::files_dropped`] — the same answer a cancelled dialog gives, so
    /// an application needs no second code path for the browser.
    #[cfg(target_arch = "wasm32")]
    fn serve_file_dialog(&mut self, _ctx: &Context) {
        let _ = self.app.file_request();
    }

    fn publish_pointer(&mut self) -> bool {
        let hovered = self.pointer.hovered().map(str::to_owned);
        let pressed = self.pointer.pressed().map(str::to_owned);
        let capture = self.pointer.capture().cloned();
        if self.state.hovered == hovered
            && self.state.pressed == pressed
            && self.state.capture == capture
        {
            return false;
        }
        self.state.hovered = hovered;
        self.state.pressed = pressed;
        self.state.capture = capture;
        true
    }

    /// Keyboard focus follows a primary press onto a focusable node so the
    /// flying caret retargets. Walks up the id path because hit-test may
    /// name a child (the checkbox box) of the interactive row.
    /// US-6's "focus returns to the shell": move focus to the first
    /// reachable node and report whether it moved.
    ///
    /// `FocusTree` has no blur and the host keeps no focus history, and
    /// FR-005 forbids re-deriving "is this node inside a raw claim" outside
    /// the router — so "back where the operator was before the raw claim
    /// took focus" is not expressible here and must not be faked with a
    /// second raw query. [`FocusTree::first`] is the whole of "the shell"
    /// this line can honestly mean: the top of the focus order, which is
    /// shell chrome in every application that has any. A focus-history seam
    /// is what improves this later.
    fn return_focus_to_shell(&mut self) -> bool {
        self.drop_pending_focus();
        self.focus.first();
        self.publish_focus()
    }

    fn seat_pointer_focus(&mut self, id: &str) {
        self.drop_pending_focus();
        let mut cur = id;
        loop {
            if self.focus.focus(cur).is_ok() {
                let _ = self.publish_focus();
                return;
            }
            match cur.rsplit_once('/') {
                Some((parent, _)) if !parent.is_empty() => cur = parent,
                _ => return,
            }
        }
    }

    /// Whether `event` changes the tree the *application* would build, as
    /// opposed to a projection this host applies to the frame it already
    /// holds.
    ///
    /// This is [`Host::deliver_input`]'s return value, which is
    /// [`Host::can_reuse_frame`]'s `had_input`. A pass whose every event
    /// answers `false` here, with a caret in flight, repaints the **last**
    /// frame and never asks the application for a tree — so an event that
    /// answers `false` while the application acted on it is an event whose
    /// consequence is not painted.
    fn picture_must_rebuild(&self, event: &InputEvent) -> bool {
        match event {
            // A move with **nothing captured** is a projection: hover is
            // re-derived from the frame this host already has, and a
            // compositor that repeats the pointer position every vsync must
            // not rebuild the gallery under a caret hop.
            //
            // A move **under capture** is not that, and calling it one cost
            // the operator row 30. The engine's rule is that a press on an
            // `Interaction::Drag` node grants the capture and every positional
            // event until the gesture ends routes to the holder
            // unconditionally — because the holder is running a gesture, and a
            // gesture is the application's own state moving. A slider press
            // also seats focus on the handle, which starts the 160 ms caret
            // hop; with this arm answering `false`, every move for the rest of
            // that hop repainted the stale picture while `Slider::volume` went
            // on changing underneath it. It is a loop, not a one-off: the
            // frame that finally rebuilds moves the handle, the caret chases
            // the handle it just moved, and the chase freezes the next nine
            // frames. Measured headlessly at four units of travel per 60 Hz
            // frame, the painted handle updated once every nine frames and
            // trailed the pointer by up to 56 units — the operator's "laggy
            // compared to the cursor". See
            // `shots::tests::the_slider_handle_is_painted_under_the_pointer_on_every_frame_of_a_drag`.
            InputEvent::PointerMoved { .. } => self.pointer.capture().is_some(),
            // Tab's release would otherwise petrify mid-flight.
            InputEvent::Key { pressed: false, .. } => false,
            _ => true,
        }
    }

    fn deliver_input(&mut self, ctx: &Context) -> bool {
        let events = ctx.input(|i| i.events.clone());
        let translated = self.translator.translate_all(&events);
        if translated.is_empty() {
            return false;
        }
        // A key, a click, text or a wheel turn is the operator choosing. It ends
        // the focus tree's provisional memory (`gorgon_petra::focus` module doc),
        // even when it moves focus nowhere, so a node that returns later does
        // not take focus back from them. Pointer motion and window focus are
        // not choices.
        if translated.iter().any(|event| {
            matches!(
                event,
                InputEvent::Key { pressed: true, .. }
                    | InputEvent::Text(_)
                    | InputEvent::Paste(_)
                    | InputEvent::PointerPressed { .. }
                    | InputEvent::Scroll { .. }
            )
        }) {
            self.focus.operator_input();
        }
        // The last key or press decides whether the indicator shows. Text
        // and paste come from keys too, so they count as keys.
        for event in &translated {
            match event {
                InputEvent::Key { pressed: true, .. }
                | InputEvent::Text(_)
                | InputEvent::Paste(_) => {
                    self.focus_visible = true;
                    self.keyed = true;
                }
                InputEvent::PointerPressed { .. } => {
                    self.focus_visible = false;
                    self.keyed = true;
                }
                _ => {}
            }
        }
        let mut invalidate = false;
        // Routing needs a frame to hit-test against. The first pass has none,
        // so its events are dropped rather than delivered to nothing — and the
        // application is told, through an `Unrouted` route and a `None`
        // frame, instead of the event just vanishing.
        for event in &translated {
            if self.traverse(event) {
                invalidate = true;
                continue;
            }
            // Everything goes through `PointerState`, including the events
            // that are not pointer events at all: a window blur and an
            // Escape both end a gesture in flight
            // (`contracts/interaction-state.md` §7), so a router that only
            // saw the pointer would leave a drag running with nothing left to
            // finish it.
            //
            // This is also where lane A's pointer-exit seam closes.
            // `InputEvent::PointerLeft` carries no position, so it is aimed
            // by memory rather than by hit test:
            // `gorgon_petra::input::route` has no memory and must pass
            // `None` to `route_pointer_exit`, which reports the exit dropped.
            // `PointerState::route` hands it the real hovered id instead, and
            // `pointer_exit_lands_on_the_hovered_node` below asserts the two
            // agree.
            let routing = match &self.last_frame {
                Some(frame) => self.pointer.route(
                    frame,
                    self.state.focused.as_deref(),
                    &self.last_scopes,
                    event,
                ),
                None => PointerRouting {
                    outcome: RouteOutcome {
                        route: Route::Unrouted {
                            reason: "no frame has been placed yet".into(),
                        },
                        dismiss: Vec::new(),
                    },
                    ended: None,
                },
            };
            if !routing.outcome.dismiss.is_empty() {
                self.app.dismissed(&routing.outcome.dismiss);
            }
            if let (
                InputEvent::PointerPressed {
                    button: PointerButton::Primary,
                    ..
                },
                Route::Pointer { node },
            ) = (event, &routing.outcome.route)
            {
                self.seat_pointer_focus(node);
            }
            // A wheel routes like any other pointer event
            // (`InputEvent::Scroll` is positional, `required_interaction`
            // maps it to `Interaction::Scroll`) — but unlike a click or a
            // hover, moving it is this crate's own job, not the
            // application's: nothing in `gorgon-petra` ever turns a routed
            // `Scroll` into a `scroll_offsets` write (see this file's
            // `apply_scroll` doc). Before the application hears it, so a
            // component that reads its own scroll position through
            // `LayoutState` on the same event is reading the number this
            // pass just wrote, not last pass's.
            if let (InputEvent::Scroll { delta, .. }, Route::Pointer { node }) =
                (event, &routing.outcome.route)
            {
                self.apply_scroll(node, *delta);
            }
            // And a press or a captured move over a selectable run is a text
            // selection, moved here for the same reason and at the same
            // point in the pass: nothing in `gorgon-petra` can turn a window
            // position into a byte offset, because that needs shaped glyphs
            // and shaping is this crate's side of the U-09 boundary. Before
            // the application hears the event, so a copy control reading the
            // selection off this frame reads what this press just wrote.
            self.apply_text_selection(event);
            // Re-borrowed: `seat_pointer_focus` and `apply_scroll` above took
            // `&mut self`. Nothing between the routing and here places a
            // frame, so this is the frame the routing was computed against,
            // or `None` on the first pass, matching the `Unrouted` route.
            // Spec 010's interpretation order
            // (`specs/010-input-routing/spec.md` §"The interpretation order",
            // T046) runs here and nowhere else: reserved chords, then
            // `route`'s `Raw`, then the binding table, then the `Route` from
            // that same call — one `route` call, inspected twice (FR-005).
            // [`dispatch::Dispatcher::claim`] answers steps 1–3; `None`
            // means step 4 decides at the bottom of this loop.
            let now = ctx.input(|input| input.time);
            let active = {
                let placements = self
                    .last_frame
                    .as_ref()
                    .map_or(&[][..], |f| f.placements.as_slice());
                dispatch::active_scopes(placements, self.state.focused.as_deref())
            };
            match self.dispatcher.claim(
                event,
                &routing.outcome.route,
                routing.ended.is_some(),
                &active,
                now,
            ) {
                // Steps 1 and 2, the verbatim classes. Neither consulted the
                // binding table (`claim` sees no table for either — FR-020),
                // so neither is ever `Bound` by one.
                Some(Claim::Verbatim(decision)) => {
                    // The gesture this event ended is delivered to its own
                    // route first: the Escape inside the reserved chord
                    // releases a pointer capture the same way a bare Escape
                    // does (`contracts/interaction-state.md` §7), and the
                    // captured node must hear its stream end whichever node
                    // the keystroke itself is destined for.
                    if let Some(ended) = routing.ended.clone() {
                        self.app
                            .handle(&ended.event(), &ended.route(), self.last_frame.as_ref());
                    }
                    if let Route::Reserved { chord, claimant } = &routing.outcome.route {
                        // US-6, the shell's to perform: dismiss what a press
                        // outside would have dismissed, hand focus back to
                        // the shell when the chord escaped a raw claim, and
                        // leave the chord itself undelivered — "the reserved
                        // chord never reaches the raw receiver" is this arm
                        // existing (SC-004, second half).
                        // Only an escape chord leaves the claim. A passing
                        // chord (a shell command the shell reserved so a raw
                        // field cannot swallow it) keeps focus where the
                        // operator pressed it, so the command it runs reads
                        // the true focus.
                        let escaped = claimant.is_some()
                            && self
                                .pointer
                                .reserved()
                                .is_some_and(|reserved| reserved.is_escape(*chord));
                        let dismiss: Vec<String> = self
                            .last_scopes
                            .iter()
                            .filter(|(_, policy)| {
                                matches!(
                                    policy,
                                    gorgon_petra::tree::props::InputPolicy::DismissOutside
                                )
                            })
                            .map(|(id, _)| id.clone())
                            .collect();
                        if !dismiss.is_empty() {
                            self.app.dismissed(&dismiss);
                        }
                        // Focus outside a raw claim is already the
                        // shell's, so it stays where the operator put it.
                        if escaped && self.return_focus_to_shell() {
                            invalidate = true;
                        }
                    } else {
                        // `Route::Raw`: the raw claimant receives the event
                        // verbatim — [`App::handle`] is that delivery — with
                        // nothing interpreted on the way past (FR-020).
                        // A paste stays a paste here and only here
                        // (`InputEvent::delivered`).
                        self.app.handle(
                            &event.delivered(&routing.outcome.route),
                            &routing.outcome.route,
                            self.last_frame.as_ref(),
                        );
                    }
                    self.app.decided(&decision);
                    if self.picture_must_rebuild(event) {
                        invalidate = true;
                    }
                    continue;
                }
                // Step 3: the binding table matched and the event is
                // consumed (FR-007). The dispatch record is its whole path
                // to the application — `App::handle` never sees a key a
                // binding answered.
                Some(Claim::Consumed(decision)) => {
                    self.app.decided(&decision);
                    if self.picture_must_rebuild(event) {
                        invalidate = true;
                    }
                    continue;
                }
                None => {}
            }
            // Re-borrowed after the match: `return_focus_to_shell` above
            // takes `&mut self`, so no read of `last_frame` may span it.
            let frame = self.last_frame.as_ref();
            // Not `Raw`, so a paste arrives as typed text
            // (`InputEvent::delivered`).
            self.app.handle(
                &event.delivered(&routing.outcome.route),
                &routing.outcome.route,
                frame,
            );
            // The cause, then the consequence: a component hears the release
            // (or the blur, or the Escape) and then hears what it did to the
            // gesture, so it never has to infer the second from the first.
            // Where the primary button last went down, as of *before* this
            // event, and taken rather than read when this event is the
            // release that answers it.
            //
            // A checkbox declares `Interaction::Click` and never `Drag`, so
            // it is never granted the capture, so its release produces no
            // `GestureEnd` and there is no `GestureOutcome::Completed` to
            // read. This is what stands in for one. Comparing the press's
            // routed node against the release's routed node is the whole of
            // "a release outside a pressed control does not activate it" for
            // an uncaptured node, and it asks the router both times rather
            // than deriving one of the two answers some other way.
            //
            // Not `PointerState::pressed`, which looks like the same thing
            // and is not: that reading is keyed on `hovered`, so it is
            // `None` for any node that declares `Click` without `Hover` —
            // `component::checkbox` and `component::controls`' radio and
            // toggle, all three. It is the right answer for the *pressed
            // highlight*, which is a fact about a node the operator can see
            // lighting up, and the wrong one for this.
            let pressed_before = match event {
                InputEvent::PointerReleased {
                    button: PointerButton::Primary,
                    ..
                } => self.pressed_on_node.take(),
                // Nothing to release onto once the pointer is outside the
                // window or the window is in the background: the button will
                // come up somewhere this host never hears about.
                InputEvent::PointerLeft | InputEvent::WindowBlurred => {
                    self.pressed_on_node = None;
                    None
                }
                _ => self.pressed_on_node.clone(),
            };
            if let (
                InputEvent::PointerPressed {
                    button: PointerButton::Primary,
                    ..
                },
                Route::Pointer { node },
            ) = (event, &routing.outcome.route)
            {
                self.pressed_on_node = Some(node.clone());
            }
            let ended = routing.ended.clone();
            if let Some(ended) = routing.ended {
                self.app.handle(&ended.event(), &ended.route(), frame);
            }
            // Last, because an intent is the *interpretation* of what the
            // application has now heard twice over: the event, then what it
            // did to the gesture. A component that answers the raw event and
            // an application that answers the intent must not disagree about
            // which came first.
            let fired = fired_behaviour(
                event,
                &routing.outcome.route,
                ended.as_ref(),
                pressed_before.as_deref(),
                frame,
            );
            if let Some(fired) = &fired {
                // A scroll's own overflow button moves that scroll; the
                // host owns scroll offsets, so the application never hears
                // the press (`ScrollIndicators::Buttons`).
                let nav = (fired.intent == Intent::Activate)
                    .then(|| {
                        self.last_frame.as_ref().and_then(|frame| {
                            gorgon_petra::layout::scroll::nav_step(frame, &fired.node)
                        })
                    })
                    .flatten();
                match nav {
                    Some((scroll, step)) => {
                        let axis = self
                            .last_frame
                            .as_ref()
                            .map_or(Axis::Horizontal, |frame| frame.scroll_axis(&scroll));
                        // `apply_scroll` takes a wheel's delta, whose sign is
                        // the opposite of an offset's.
                        let delta = match axis {
                            Axis::Horizontal => Size::new(-step, 0.0),
                            Axis::Vertical => Size::new(0.0, -step),
                        };
                        if self.apply_scroll(&scroll, delta) {
                            invalidate = true;
                        }
                    }
                    None => self.app.intent(fired),
                }
            }
            // The copy chord over a selection. Here and not in the
            // application, for the reason `copy_selection` gives; an
            // application that answers the chord itself still wins, because
            // `App::clipboard_request` is drained first. After the
            // application's own turn, and after `frame`'s borrow ends.
            self.copy_selection(event);
            // Step 4's audit record (FR-024): what the `Route` from the same
            // `route` call did, given the declared behaviour that fired on
            // the way past — that same fact recorded, not a second
            // interpretation of it.
            let decision = self.dispatcher.classify_rest(&routing.outcome.route, fired);
            self.app.decided(&decision);
            if self.picture_must_rebuild(event) {
                invalidate = true;
            }
        }
        // A sequence in flight asks to be woken when its timeout expires, so
        // the pending indicator (US-8) leaves on time rather than on the next
        // keystroke: `Self::pass` runs [`dispatch::Dispatcher::tick`] on the
        // same clock, and this schedules the pass that observes the expiry.
        if !self.dispatcher.pending().is_empty() {
            ctx.request_repaint_after(self.dispatcher.timeout());
        }
        invalidate
    }

    /// Move focus if `event` is a traversal keystroke, and report whether it
    /// was consumed.
    ///
    /// **Tab and Shift+Tab traverse** whatever the focused node declares,
    /// and never reach [`App::handle`], with one exception: focus inside a
    /// raw claim ([`gorgon_petra::tree::ViewNode::with_raw_claim`]). FR-025
    /// makes every interactive node reachable by keyboard; if any focused
    /// node could swallow Tab, reachability would depend on every application
    /// getting that right. The raw claim is the opt-in that makes swallowing
    /// safe: spec 010 pairs it with a reserved escape (Shift+Escape) that no
    /// claim can capture, so focus always has a way out, and an editor or a
    /// terminal gets the literal Tab it needs (spec 006 FR-013).
    ///
    /// **Home and End traverse only when the focused node cannot use them**,
    /// i.e. when it does not declare [`Interaction::Key`]. Unlike Tab they
    /// have an older meaning inside a node (start and end of a line), and a
    /// text field must keep it. Nothing in `specs/003-petra-layout-engine`
    /// binds these two keys; this is the host's choice, recorded here.
    ///
    /// Arrow keys are *not* traversal: they route to the focused node like any
    /// other key. Directional movement inside a collection needs a rule the
    /// spec does not define yet and a focus tree that knows about geometry.
    fn traverse(&mut self, event: &InputEvent) -> bool {
        let InputEvent::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return false;
        };
        if modifiers.ctrl || modifiers.alt || modifiers.meta {
            return false;
        }
        match key {
            // A raw claimant takes Tab as its own key (an editor indents,
            // a terminal completes); Shift+Escape, the reserved escape, is
            // how focus leaves it.
            // Asked through the routing every event takes, the one place that
            // decides an event is raw (spec 010 FR-005).
            KeyCode::Tab
                if self.last_frame.as_ref().is_some_and(|frame| {
                    matches!(
                        gorgon_petra::input::route_with_surfaces(
                            frame,
                            self.focus.current(),
                            event,
                            &self.last_scopes,
                            self.pointer.reserved(),
                        )
                        .route,
                        Route::Raw { .. }
                    )
                }) =>
            {
                return false;
            }
            KeyCode::Tab => {
                let step = if modifiers.shift { -1 } else { 1 };
                let from = self.focus.current().map(str::to_owned);
                self.step_focus(step);
                let to = self
                    .pending_focus
                    .clone()
                    .or_else(|| self.focus.current().map(str::to_owned));
                self.app.traversed(from.as_deref(), to.as_deref(), step);
            }
            KeyCode::Home | KeyCode::End if modifiers.shift => return false,
            KeyCode::Home if !self.focus_accepts(Interaction::Key) => {
                self.drop_pending_focus();
                self.focus.first();
            }
            KeyCode::End if !self.focus_accepts(Interaction::Key) => {
                self.drop_pending_focus();
                self.focus.last();
            }
            _ => return false,
        }
        // Later events in this same batch must aim at the node focus just
        // moved to, not at the one it left. This one runs before petrify, so
        // the frame about to be placed already shows it.
        let _ = self.publish_focus();
        true
    }

    /// Move focus by `dir` (`1` for Tab, `-1` for Shift+Tab), scrolling the
    /// nearest enclosing `Scroll` into view first when the target
    /// [`FocusTree::order`] does not have yet.
    ///
    /// [`FocusTree::next`]/[`FocusTree::previous`] alone cannot reach an
    /// off-screen node: `order` only ever holds what the last frame actually
    /// placed on screen. [`FocusTree::reachable`] answers the wider
    /// question — what is the very next focusable node in document order,
    /// on screen or not — and when that answer is already in `order`, this
    /// is exactly `next`/`previous` (same candidates, same wrap, cheaper).
    /// When it is not, [`Self::scroll_into_view`] writes a `scroll_offsets`
    /// entry meant to bring it on screen next pass, and the actual
    /// [`FocusTree::focus`] call is deferred to [`Self::pending_focus`],
    /// which [`Self::pass`] retries once that frame exists.
    ///
    /// A no-op before the first frame, or with nothing focusable at all —
    /// [`FocusTree::reachable`] answers `None` in both.
    fn step_focus(&mut self, dir: isize) {
        let Some(target) = self.last_frame.as_ref().and_then(|frame| {
            self.focus
                .reachable(&frame.placements, &self.last_scopes, dir)
        }) else {
            return;
        };
        if self.focus.order().contains(&target) {
            // Already on screen: the ordinary move is enough, and it is
            // exactly what `reachable` just computed.
            let _ = self.focus.focus(&target);
            return;
        }
        // `scroll_into_view` takes the frame by reference rather than
        // reading `self.last_frame` itself, so `Self::pass`'s own
        // stationary-focus reconciliation can call it against a frame it
        // just petrified, before that frame is `self.last_frame` at all.
        // `take`/put-back is what lets this call it against `self` too,
        // without holding an immutable borrow of the field across the
        // `&mut self` call.
        if let Some(frame) = self.last_frame.take() {
            let _ = self.scroll_into_view(&frame, &target);
            self.place_frame(frame);
        }
        self.pending_focus = Some(target);
        self.pending_focus_passes = 0;
    }

    /// Retry a deferred Tab target against the frame this pass placed.
    ///
    /// Lands it when it is on screen. Keeps it, and asks for one more pass,
    /// only while the scroll toward it is still moving (`moving`), the target
    /// still exists in `frame`, and fewer than [`PENDING_FOCUS_PASSES`] passes
    /// have gone by. Any other outcome drops it, so an idle host asks for no
    /// repaint (SC-002): `focus()` failing on a settled frame is final.
    fn land_pending_focus(
        &mut self,
        ctx: &Context,
        frame: &PetrifiedFrame,
        target: String,
        moving: bool,
    ) {
        if self.focus.focus(&target).is_ok() {
            self.pending_focus_passes = 0;
            return;
        }
        self.pending_focus_passes += 1;
        // The motion toward it is over and it is still hidden: a nested
        // scroll may need its own turn now that an outer one brought it on
        // screen (`Self::scroll_into_view` moves one scroll per call).
        let next_leg = !moving
            && self.pending_focus_passes < PENDING_FOCUS_PASSES
            && self.scroll_into_view(frame, &target);
        if (moving || next_leg)
            && self.pending_focus_passes < PENDING_FOCUS_PASSES
            && frame.placement(&target).is_some()
        {
            self.pending_focus = Some(target);
            ctx.request_repaint();
        } else {
            self.pending_focus_passes = 0;
        }
    }

    /// Whether focus is on its way to another node: a Tab target, or an
    /// application's focus request, that no frame has landed yet. While it
    /// is, the stationary-focus reconciliation in [`Host::pass`] leaves the
    /// old focus where it is. Scrolling the old focus back into view would
    /// undo the scroll that brings the new target on, and a target that is
    /// never on screen can never take focus: the two scrolls would hold each
    /// other in place for good.
    fn focus_in_flight(&self) -> bool {
        self.pending_focus.is_some() || self.pending_app_focus.is_some()
    }

    /// Forget a deferred Tab target: focus moved by some other means.
    fn drop_pending_focus(&mut self) {
        self.pending_focus = None;
        self.pending_focus_passes = 0;
    }

    /// Carry focus onto `frame`: [`gorgon_petra::focus::FocusTree::update`],
    /// then, when the focused node is gone from `frame`, the application's
    /// [`App::focus_vanished`] answer in place of the rule's pick. A focused
    /// node that is still placed is carried forward unchanged. Any move made
    /// here is one nobody chose by key ([`Self::unchosen_focus_move`]).
    fn reconcile_focus(&mut self, frame: &PetrifiedFrame, scopes: &BTreeMap<String, InputPolicy>) {
        let before = self.focus.current().map(str::to_owned);
        self.focus = self.focus.update(&frame.placements, scopes);
        if let Some(gone) = before
            .as_deref()
            .filter(|id| self.focus.current() != Some(*id) && frame.placement(id).is_none())
            && let Some(id) = self
                .app
                .focus_vanished(gone, frame)
                .and_then(|target| frame.focus_id(&target))
        {
            let _ = self.focus.focus(&id);
        }
        if before.is_some() && self.focus.current() != before.as_deref() {
            self.unchosen_focus_move();
        }
    }

    /// Land the pending [`App::focus_request`] on the frame on screen.
    fn land_app_focus(&mut self) -> bool {
        let id = match (&self.pending_app_focus, &self.last_frame) {
            (Some(target), Some(frame)) => frame.focus_id(target),
            _ => None,
        };
        self.focus_app_target(id)
    }

    /// Land the pending [`App::focus_request`] on `frame`, the one this pass
    /// placed.
    fn land_app_focus_on(&mut self, frame: &PetrifiedFrame) -> bool {
        let id = self
            .pending_app_focus
            .as_ref()
            .and_then(|target| frame.focus_id(target));
        self.focus_app_target(id)
    }

    /// Focus `id`, the pending request's target as a frame placed it, and
    /// report whether focus moved. The request is cleared once its target
    /// holds focus; kept while no frame places it (`id` is `None`) or it
    /// cannot take focus yet.
    fn focus_app_target(&mut self, id: Option<String>) -> bool {
        let Some(id) = id else {
            return false;
        };
        if self.focus.current() == Some(id.as_str()) {
            self.pending_app_focus = None;
            return false;
        }
        if self.focus.focus(&id).is_ok() {
            self.pending_app_focus = None;
            self.unchosen_focus_move();
            return true;
        }
        false
    }

    /// Focus moved without the operator choosing the target: the
    /// vanished-focus successor or an application's request. When the last
    /// input was a key, the move follows that key and the figure shows; when
    /// it was a press, or there was none, the figure waits for the next key
    /// ([`Self::keyed`]).
    fn unchosen_focus_move(&mut self) {
        if !self.focus_visible {
            self.keyed = false;
        }
    }

    /// Answer the pending [`App::scroll_request`] against the frame on
    /// screen, and report whether a scroll offset changed.
    ///
    /// Kept while the frame does not place the target. Cleared when the
    /// target is in view. A first answer that scrolls keeps the request for
    /// up to [`REVEAL_CORRECTIONS`] frames, each answered by
    /// [`gorgon_petra::frame::PetrifiedFrame::correct_reveal`] from the
    /// placements the scroll produced: a row of a list whose rows differ in
    /// height is found by an estimate first and lands on the frame that
    /// measures it.
    fn reveal_pending(&mut self) -> bool {
        use gorgon_petra::frame::Reveal;
        let (Some(request), Some(frame)) = (&self.pending_reveal, &self.last_frame) else {
            return false;
        };
        let correcting = self.reveal_corrections > 0;
        // A correction yields to any other writer: once the wheel, the
        // scrollbar or the application has moved the scroll the request
        // scrolled, the reader has taken the scroll back.
        if correcting
            && let Some((scroll, wrote)) = &self.reveal_wrote
            && (self.state.scroll_offset(scroll) - wrote).abs() > 0.5
        {
            self.pending_reveal = None;
            self.reveal_corrections = 0;
            self.reveal_wrote = None;
            return false;
        }
        // A correction waits for the frame placed at the offset it would
        // correct. The pass's first call reads the frame on screen, which
        // the last write has already moved past.
        if correcting
            && let Some(scroll) = frame.scroll_id(&request.target)
            && let Some(placed) = frame.scroll_offset(&scroll)
            && (placed
                - self
                    .state
                    .scroll_offsets
                    .get(&scroll)
                    .copied()
                    .unwrap_or(0.0))
            .abs()
                > 0.5
        {
            return false;
        }
        let answer = if correcting {
            frame.correct_reveal(request, &self.state.scroll_offsets, &self.extents)
        } else {
            frame.reveal(request, &self.state.scroll_offsets, &self.extents)
        };
        match answer {
            Reveal::Unplaced => {
                if correcting {
                    self.spend_reveal_correction();
                }
                false
            }
            Reveal::InView => {
                self.pending_reveal = None;
                self.reveal_corrections = 0;
                false
            }
            Reveal::Scroll {
                scroll,
                offset,
                max_offset,
            } => {
                if correcting {
                    self.spend_reveal_correction();
                } else {
                    self.reveal_corrections = REVEAL_CORRECTIONS;
                }
                let wrote = self.write_scroll_offset(&scroll, offset, max_offset);
                let now = self.state.scroll_offset(&scroll);
                self.reveal_wrote = Some((scroll, now));
                wrote
            }
        }
    }

    /// Count one correction pass off the pending reveal, and drop the
    /// request when none is left.
    fn spend_reveal_correction(&mut self) {
        self.reveal_corrections -= 1;
        if self.reveal_corrections == 0 {
            self.pending_reveal = None;
        }
    }

    /// Answer the application's [`App::scroll_by_request`] against the frame
    /// on screen, and report whether a scroll offset changed.
    fn scroll_by_pending(&mut self) -> bool {
        let Some(by) = self.app.scroll_by_request() else {
            return false;
        };
        let Some(scroll) = self
            .last_frame
            .as_ref()
            .and_then(|frame| frame.scroll_id(&by.target))
        else {
            return false;
        };
        // `apply_scroll` takes a wheel's delta, whose sign is the opposite of
        // an offset's.
        self.apply_scroll(&scroll, Size::new(-by.dx, -by.dy))
    }

    /// A rect's origin along `axis`: `x` for horizontal, `y` for vertical.
    /// `gorgon-petra`'s own `layout::scroll::origin_along`, restated here —
    /// that one is private to its module and this crate has no `ViewNode`
    /// tree to ask `scroll::place` to do the walk for it.
    fn leading(rect: Rect, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => rect.x,
            Axis::Vertical => rect.y,
        }
    }

    /// Add every pending collection anchor shift to its scroll's offset
    /// ([`RowExtents::take_shifts`]). Answers whether any offset moved.
    ///
    /// A shift keeps the rows on screen where they were, so the offset a
    /// pending reveal wrote moves with it: the reveal still owns the scroll.
    fn apply_extent_shifts(&mut self) -> bool {
        let mut moved = false;
        for (scroll, delta) in self.extents.take_shifts() {
            let at = self.state.scroll_offset(&scroll);
            let next = (at + delta).max(0.0);
            if next != at {
                if let Some((owned, wrote)) = &mut self.reveal_wrote
                    && *owned == scroll
                {
                    *wrote = next;
                }
                self.state.scroll_offsets.insert(scroll, next);
                moved = true;
            }
        }
        moved
    }

    /// Write `desired` into `scroll`'s `scroll_offsets` entry, clamped to
    /// `[0, max_offset]`, and report whether the stored value changed.
    ///
    /// `max_offset` is a parameter rather than read from `self.last_frame`
    /// here: `Self::scroll_into_view`'s stationary-focus caller
    /// (`Host::pass`) computes it against a frame it just petrified, not
    /// yet `self.last_frame` at that point in the pass, and this must
    /// clamp against the frame its own caller actually measured rather
    /// than silently read a stale or absent one. Both callers that still
    /// mean "the frame on screen" (`apply_scroll`, and
    /// `scroll_into_view`'s `step_focus` caller) pass
    /// `PetrifiedFrame::scroll_overflow` themselves, so this
    /// changes what is computed by nobody — only where.
    ///
    /// One frame stale by construction there, same as before: input is
    /// delivered ahead of this pass's own `petrify` (`Host::pass`'s
    /// ordering), so the content extent it clamps against is whatever the
    /// previous frame measured, not the one about to be placed.
    /// `gorgon_petra::layout::scroll::place` re-clamps against its own
    /// frame's real extent on every placement regardless — so a view that
    /// shrank between the write and the next placement is corrected there,
    /// one frame later, never left stuck past its own end.
    fn write_scroll_offset(&mut self, scroll: &str, desired: f32, max_offset: f32) -> bool {
        let next = desired.clamp(0.0, max_offset);
        let current = self
            .state
            .scroll_offsets
            .get(scroll)
            .copied()
            .unwrap_or(0.0);
        if next == current {
            return false;
        }
        self.state.scroll_offsets.insert(scroll.to_owned(), next);
        true
    }

    /// Turn a routed wheel event into a `scroll_offsets` write.
    ///
    /// `node` is the id [`gorgon_petra::input::hit_test`] routed the event
    /// to — a placement declaring `Interaction::Scroll`, which every node
    /// this crate's applications build is itself a `Scroll` container (see
    /// `catalog.rs`'s `index_pane`). A `node` that names no `Scroll`
    /// placement in the last frame is a no-op: nothing declares that
    /// interaction, so nothing routed here should exist, and this refuses
    /// to invent a scroll entry under an arbitrary id.
    ///
    /// This is the missing half of the wiring `gorgon-petra-egui/src/input.rs`
    /// and `gorgon-petra`'s own `input.rs` already build:
    /// `EventTranslator::translate` turns egui's wheel into
    /// `InputEvent::Scroll`, `route`/`hit_test` aim it at a `Scroll` node —
    /// and until this method, nothing consumed it. `grep scroll_offsets`
    /// across the crate used to turn up only test harnesses writing it
    /// directly (`testing.rs`, and `catalog.rs`'s own
    /// `writing_the_index_pane_scroll_offset_reveals_row_forty_two`).
    /// Move the text selection from a routed pointer event.
    ///
    /// The whole of the selection gesture, and it is deliberately small:
    /// a press anchors, a captured move extends, and a press anywhere else
    /// clears. A release does nothing, because a selection outlives the drag
    /// that made it — that is the point of it.
    ///
    /// # Why this is the host's and not the application's
    ///
    /// Every other interaction the application could express for itself. This
    /// one it could not: the map from a window position to a byte offset is
    /// per-glyph advances and line breaks, which live only in the shaped run,
    /// and `contracts/view-tree.md`'s U-09 boundary keeps shaping on this side
    /// of the wall. An application asked to do it would need a font.
    ///
    /// So the selection is host-derived interaction state, published through
    /// [`LayoutState`] exactly as `hovered`, `pressed` and the scroll offsets
    /// are, and the application learns what was selected by reading the range
    /// off the frame it is handed
    /// ([`gorgon_petra::frame::PaintContent::selection`]). One owner, one
    /// number, and no way for the highlight and the clipboard to disagree.
    ///
    /// # What makes a run selectable
    ///
    /// Nothing the component says. [`gorgon_petra::input::hit_text`] derives
    /// it from the frame: running text is selectable, and text inside a
    /// control belongs to the control. That function carries the rule and the
    /// reasoning; this one carries the gesture.
    ///
    /// It used to be two declarations, both the component's — a
    /// [`Interaction::Drag`] and a [`crate::paint::SELECTION_SLOT`] binding — and exactly
    /// one component in the library ever made them. The operator, looking at
    /// the catalog: *"a lot of these text elements are not highlightable,
    /// like the lists. A lot are like this."* A rule every author has to
    /// remember is a rule that is remembered once.
    ///
    /// # Why the drag is tracked here and not read off the capture
    ///
    /// A capture is granted to a node that declares [`Interaction::Drag`],
    /// and a paragraph declares nothing. So the extend step cannot ask
    /// [`gorgon_petra::input::PointerState`] whether this gesture is still
    /// running; it has to remember. `selection_drag` is that memory, set when
    /// a press anchors and cleared by the release, the blur, and the pointer
    /// leaving — the same three ends a capture has. It gives the same
    /// guarantee the capture test gave, in the words of the gesture it is
    /// actually about: a bare hover across a paragraph has no button down,
    /// so it does not rewrite a selection made in it.
    fn apply_text_selection(&mut self, event: &InputEvent) {
        match event {
            InputEvent::PointerPressed {
                pos,
                button: PointerButton::Primary,
                ..
            } => {
                // A press on anything that is not a selectable run drops the
                // selection, which is what every text surface does and what
                // stops a stale highlight outliving the block it was made in.
                let node = self
                    .last_frame
                    .as_ref()
                    .and_then(|frame| gorgon_petra::input::hit_text(frame, *pos, &self.last_scopes))
                    .map(|run| run.id.clone());
                let theme = self.presenter.current();
                self.state.text_selection = node.and_then(|node| {
                    Self::text_offset(
                        &mut self.shaper,
                        self.last_frame.as_ref(),
                        &node,
                        *pos,
                        theme.as_ref(),
                    )
                    .map(|at| TextSelection::new(node, at))
                });
                self.selection_drag = self.state.text_selection.is_some();
            }
            InputEvent::PointerReleased {
                button: PointerButton::Primary,
                ..
            }
            | InputEvent::WindowBlurred
            | InputEvent::PointerLeft => self.selection_drag = false,
            InputEvent::PointerMoved { pos } => {
                if !self.selection_drag {
                    return;
                }
                // `reach_text` and not the press's `hit_text`: the focus end
                // follows the pointer into whatever run it has got to, which
                // is how a drag leaves the run it started in. The anchor is
                // untouched, so a drag that turns around and goes back up the
                // page shrinks rather than re-anchoring.
                let Some(node) = self
                    .last_frame
                    .as_ref()
                    .and_then(|frame| {
                        gorgon_petra::input::reach_text(frame, *pos, &self.last_scopes)
                    })
                    .map(|run| run.id.clone())
                else {
                    return;
                };
                let theme = self.presenter.current();
                if let Some(at) = Self::text_offset(
                    &mut self.shaper,
                    self.last_frame.as_ref(),
                    &node,
                    *pos,
                    theme.as_ref(),
                ) && let Some(selection) = self.state.text_selection.as_mut()
                {
                    selection.extend_to(node, at);
                }
            }
            _ => {}
        }
    }

    /// The byte offset in `node`'s painted string under the window position
    /// `pos`, or `None` when `node` paints no text this frame.
    ///
    /// Which runs are selectable is [`gorgon_petra::input::hit_text`]'s
    /// answer and not this function's. This one only measures, and it
    /// measures whatever `Text` placement it is handed.
    ///
    /// An associated function taking the two fields it needs rather than a
    /// method: it reads `last_frame` and writes through `shaper`, and the
    /// caller is holding a third field at the same time.
    ///
    /// The request is rebuilt exactly as [`crate::paint`] builds it, inset and
    /// all, so the galley this asks comes back from the shaper's cache as the
    /// same `Arc` the painter drew. Measuring against a differently-shaped
    /// galley would put the offset a word away from the pointer.
    ///
    /// `Input` used to be refused here on exactly that ground — the painter
    /// insets a field's galley by `spacing-04`, and an offset measured at the
    /// full width would be twelve units out. The operator, on the form page:
    /// *"text is not highlightable in form, which is a text entry box"*. The
    /// inset was a reason to *apply* the inset, not a reason to refuse the
    /// kind, and it is applied below from the same token the painter reads.
    fn text_offset(
        shaper: &mut GalleyShaper,
        frame: Option<&PetrifiedFrame>,
        node: &str,
        pos: Point,
        colors: &dyn crate::paint::TokenSource,
    ) -> Option<usize> {
        let frame = frame?;
        let index = frame.placements.iter().position(|p| p.id == node)?;
        let placement = &frame.placements[index];
        if !matches!(placement.kind, NodeKind::Text | NodeKind::Input) {
            return None;
        }
        let content = frame.content.get(index)?;
        let text = content.text.as_ref()?;
        // From the placement's own kind, never from a constant. Handing this
        // a field's inset for every run put twelve units under every press in
        // the library and shrank each selection to about a third of the
        // letters it crossed; two capture tests caught it by looking at the
        // pixels, which is what they are for.
        let inset_x = crate::paint::text_inset_x(placement.kind, colors);
        let request = TextRequest {
            text: &text.text,
            style: text.style.as_deref(),
            wrap: text.wrap,
            max_lines: text.max_lines,
            available_width: Some((placement.rect.w - 2.0 * inset_x).max(0.0)),
            runs: gorgon_petra::layout::TextRuns::Frame(&text.runs),
            text_scale: text.scale,
        };
        let galley = shaper.galley(&request);
        // The painter centres a field's galley in the chrome; a run's galley
        // starts at the top of its rect. Undoing both shifts is what makes
        // the offset name the letter the pointer is actually over.
        let inset_y = if placement.kind == NodeKind::Input {
            ((placement.rect.h - galley.rect.height()) * 0.5).max(0.0)
        } else {
            0.0
        };
        Some(crate::text::byte_offset_at(
            &galley,
            egui::vec2(
                pos.x - placement.rect.x - inset_x,
                pos.y - placement.rect.y - inset_y,
            ),
        ))
    }

    /// Put the selected bytes on the clipboard when the operator asks for
    /// them, and report whether there were any.
    ///
    /// # Why the host and not the application
    ///
    /// The same argument [`App::apply_text_selection`] rests on, one step
    /// further along. A selection is host-derived state: no application makes
    /// one, none is told when one changes, and none can turn a window
    /// position into a byte offset. An application asked to answer the chord
    /// would be answering a question about a number it does not own.
    ///
    /// It was the application's until 2026-09-06, on the catalog's row 6,
    /// which is exactly one page of forty-two. The operator had just been
    /// given a highlight on every run in the library
    /// (`gorgon_petra::input::hit_text`), and a highlight nobody can copy is
    /// decoration.
    ///
    /// **The bytes come out of the frame.** `PaintContent` carries the string
    /// that was painted and the range the engine wrote onto it, so what is
    /// taken here is by construction what is under the highlight — across
    /// every run the selection crosses, in the order they are painted.
    /// [`gorgon_petra::frame::PetrifiedFrame::selected_text`] is the whole of
    /// it, and there is no second copy of either to drift.
    ///
    /// # Why one event and not a chord
    ///
    /// This matched `Ctrl`-or-`Cmd` **+ C** as a keystroke until 2026-09-07,
    /// and on a real window it never fired once. `egui-winit` recognises the
    /// copy command in its own key handler and pushes `egui::Event::Copy`
    /// *instead of* the keystroke, so the keystroke this waited for is one no
    /// platform sends. Five capture tests asserted the clipboard and all five
    /// passed, because the driver's injector was synthesizing the same
    /// keystroke by hand — a closed loop between two pieces of this crate with
    /// the window's own behaviour outside it. The operator found it: *"I can't
    /// copy and paste from lists, I suspect I cant control c in more places
    /// too."*
    ///
    /// Both halves moved. [`gorgon_petra::input::InputEvent::Copy`] carries
    /// the intent, and `crate::inject::push_key` now emits `Event::Copy` for
    /// the copy chord exactly as `egui-winit` does, so the driver and the
    /// window produce the same event.
    ///
    /// # Why it answers the bare keystroke as well
    ///
    /// Because the seam that broke cannot be tested from this workspace, and
    /// a feature must not rest on one reading of an untestable seam.
    ///
    /// `winit::event::KeyEvent` carries a `pub(crate) platform_specific`
    /// field, so no crate but `winit` can construct one. There is therefore no
    /// way, short of a physical keyboard on a mapped window, to prove that a
    /// Ctrl+C press becomes `egui::Event::Copy` — only to read `egui-winit`'s
    /// `is_copy_command` and believe it. Not reading it is what caused this
    /// defect, and the cost was a feature green in every test and dead in the
    /// operator's hands.
    ///
    /// So both shapes are answered. This is not a fallback hiding a broken
    /// primary path: they are two real events that both mean *copy this*, and
    /// answering one of them would bet the feature on an assumption nothing
    /// here can check. `Event::Copy` is what a winit window and a browser both
    /// send today; the chord is what any input layer that does not pre-digest
    /// it would send.
    ///
    /// The hole this could re-open — a regressed injector staying green
    /// through the keystroke — is closed somewhere else, by
    /// `inject::tests::a_copy_chord_injects_the_platforms_copy_event_and_never_a_keystroke`,
    /// which asserts the raw egui events and cannot be satisfied by a
    /// keystroke.
    fn copy_selection(&mut self, event: &InputEvent) -> bool {
        if !asks_for_a_copy(event) {
            return false;
        }
        let Some(selected) = self
            .last_frame
            .as_ref()
            .and_then(gorgon_petra::frame::PetrifiedFrame::selected_text)
        else {
            return false;
        };
        self.pending_copy = Some(selected);
        true
    }

    fn apply_scroll(&mut self, node: &str, delta: Size) -> bool {
        let Some(frame) = self.last_frame.as_ref() else {
            return false;
        };
        let Some(placement) = frame.placement(node) else {
            return false;
        };
        if placement.kind != NodeKind::Scroll {
            return false;
        }
        let axis = frame.scroll_axis(node);
        let max_offset = frame.scroll_overflow(node, axis);
        let current = self.state.scroll_offsets.get(node).copied().unwrap_or(0.0);
        // `egui::Event::MouseWheel`'s own doc: "a positive Y-value indicates
        // the content is being moved down" — the opposite sense from this
        // offset, which *grows* to reveal content further along the axis
        // (`layout::scroll::place`: `main_origin = origin_along(content,
        // axis) - offset`, so a larger offset moves the content the other
        // way).
        let desired = current - delta.along(axis);
        // A two-axis scroll takes the other component too: a trackpad's
        // sideways swipe, or a wheel under Shift (`crate::input` turns it).
        let cross = placement
            .semantics
            .cross_axis
            .map(|cross| (cross, frame.scroll_overflow(node, cross)));
        let moved = self.write_scroll_offset(node, desired, max_offset);
        let Some((cross, max_cross)) = cross else {
            return moved;
        };
        let current = self.state.cross_offset(node).min(max_cross);
        let next = (current - delta.along(cross)).clamp(0.0, max_cross);
        if next == current {
            return moved;
        }
        self.state.cross_offsets.insert(node.to_owned(), next);
        true
    }

    /// Scroll `target`'s nearest enclosing `Scroll` just far enough that
    /// `target`'s own rect is inside its clip, along whichever axis that
    /// `Scroll` actually scrolls. Reports whether it wrote a new offset.
    ///
    /// Takes `frame` explicitly rather than reading `self.last_frame`: this
    /// has two callers now. `step_focus` still means "the frame on screen"
    /// (Tab is delivered before this pass's own petrify, so `last_frame` is
    /// exactly that), and its target's rect and clip do not overlap at all
    /// along the scrolling axis on entry — `step_focus` only calls this for
    /// an id absent from `FocusTree::order`, and `Placement::is_visible` —
    /// `rect.overlaps(clip)` — is exactly what `order` is filtered by — so
    /// which side it fell off on is unambiguous there. `Host::pass`'s
    /// stationary-focus reconciliation calls it against a frame it just
    /// petrified, for a node that *was* on screen a moment ago and may now
    /// only partly overlap its clip; the "already within range" arm below
    /// is for that caller, not a case that "should not happen".
    fn scroll_into_view(&mut self, frame: &PetrifiedFrame, target: &str) -> bool {
        let Some(placement) = frame.placement(target) else {
            return false;
        };
        let rect = placement.rect;
        // Every scroll above the target, nearest first. A vertical scroll
        // that holds a horizontal one (a tab strip on a long page) must move
        // the vertical scroll for a target above or below its viewport; the
        // nearest scroll alone moves only along its own axis and cannot.
        let mut chain: Vec<String> = Vec::new();
        let mut from = Some(target.to_owned());
        while let Some(id) = from.take() {
            let Some(scroll) = frame.scroll_ancestor(&id) else {
                break;
            };
            let scroll_id = scroll.id.clone();
            from = scroll
                .parent
                .and_then(|i| frame.placements.get(i))
                .map(|p| p.id.clone());
            chain.push(scroll_id);
        }
        // Outermost first: an outer scroll brings an inner one on screen
        // before the inner one can measure its own viewport. One scroll moves
        // per call; the landing asks again once that motion is done.
        for scroll in chain.iter().rev() {
            let Some(own) = frame.placement(scroll) else {
                continue;
            };
            let axis = frame.scroll_axis(scroll);
            // The scroll's visible viewport: its rect cut by what clips it.
            // The target's own clip is the wrong ruler here, because it is
            // also cut by every scroll between the two.
            let view = own.rect.intersect(own.clip);
            if view.w <= 0.0 || view.h <= 0.0 {
                // Hidden by something outside it: an outer scroll would have
                // moved already, so no offset of this one can show the target.
                continue;
            }
            let target_lead = Self::leading(rect, axis);
            let target_trail = target_lead + rect.size().along(axis);
            let view_lead = Self::leading(view, axis);
            let view_trail = view_lead + view.size().along(axis);
            let max_offset = frame.scroll_overflow(scroll, axis);
            // The offset the frame was placed with, not the one in state:
            // `layout::scroll::place` re-clamps a stale entry against the
            // real content extent and never writes it back, so after content
            // shrank the state can hold 280 while the frame shows 40. Adding
            // a delta to the stale value and clamping again lands back on
            // 40, and the target never moves.
            let current = self
                .state
                .scroll_offsets
                .get(scroll)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, max_offset);
            let desired = if target_trail <= view_lead {
                // Entirely above/left of the viewport: bring its leading
                // edge to the viewport's leading edge, the least scroll that
                // shows all of it.
                current + (target_lead - view_lead)
            } else if target_lead >= view_trail {
                // Entirely below/right: align the trailing edges instead.
                current + (target_trail - view_trail)
            } else {
                // Within range on this scroll's axis: an inner scroll, or
                // the other axis, is what still hides it.
                continue;
            };
            if self.write_scroll_offset(scroll, desired, max_offset) {
                return true;
            }
        }
        // Nothing to scroll: a partial overlap along an axis no scroll
        // moves, or a clip that collapsed to zero height, is not something
        // an offset can fix. `Host::pass`'s caller falls back to moving
        // focus instead.
        false
    }

    /// Whether the focused node in the last placed frame declares
    /// `interaction`. `false` when nothing is focused, when the focused node
    /// is not in that frame, or before the first frame exists.
    fn focus_accepts(&self, interaction: Interaction) -> bool {
        let Some(frame) = &self.last_frame else {
            return false;
        };
        let Some(id) = self.focus.current() else {
            return false;
        };
        frame
            .placement(id)
            .is_some_and(|p| !p.semantics.disabled && p.semantics.actions.contains(&interaction))
    }

    /// Ask for another frame only when something is still moving.
    ///
    /// This is the whole of the zero-idle contract on this side
    /// (`contracts/animation.md` §"Frame scheduling"): egui already repaints on
    /// input, so the host's only job is to *not* ask when nothing is running.
    /// The decision itself lives in [`crate::schedule::request_if_moving`],
    /// which reads `gorgon_petra::anim::wants_frame` — one rule, one place, so
    /// the host and the engine cannot drift apart on what "moving" means.
    fn schedule(&self, ctx: &Context, frame: &PetrifiedFrame) {
        crate::schedule::request_if_moving(ctx, frame);
    }

    /// Expand the contributions mounted in `slot` at `size`: a component
    /// with a compact variant builds it under
    /// [`ControlSize::Compact`](gorgon_petra::tree::ControlSize::Compact).
    ///
    /// A status bar of one thin row asks for compact controls, so a plugin
    /// that writes a `button` or a `checkbox` gets one that fits the row
    /// without the plugin knowing the row's height. Contributions are
    /// prepared again on the next pass.
    pub fn set_slot_control_size(&mut self, slot: &str, size: gorgon_petra::tree::ControlSize) {
        let changed = match size {
            gorgon_petra::tree::ControlSize::Regular => self.slot_sizes.remove(slot).is_some(),
            _ => self.slot_sizes.insert(slot.to_owned(), size) != Some(size),
        };
        if changed {
            self.prepared_stale = true;
        }
    }

    /// Replace the reserved chord set from operator configuration.
    ///
    /// FR-021 makes the set operator-configurable and FR-021a fixes the
    /// default at `shift-esc`. The default is installed at construction, so a
    /// host that never calls this still cannot trap the operator inside a raw
    /// claim; this is the seam a settings file drives.
    ///
    /// The set cannot be empty: [`ReservedChords`] refuses that at
    /// construction, so there is no way to reach a host with no way out.
    pub fn set_reserved_chords(
        &mut self,
        reserved: gorgon_petra::keymap::ReservedChords,
    ) -> &mut Self {
        self.pointer.set_reserved(reserved);
        self
    }

    /// Replace the operator's binding configuration (FR-011).
    ///
    /// Operator bindings are inserted after the frame's, so one *displaces* a
    /// plugin binding on the same trigger and scope rather than being refused
    /// by it — and the displacement is reported through
    /// [`App::keymap_event`] on the next [`Host::pass`], never silently. The
    /// `Owner` label on each binding is the authority: a mislabelled operator
    /// entry loses to a plugin's exactly like a plugin's would.
    pub fn set_operator_bindings(&mut self, bindings: Vec<gorgon_petra::keymap::Binding>) {
        self.dispatcher.set_operator_bindings(bindings);
    }

    /// The chords typed so far of a pending multi-chord trigger (spec 010
    /// US-8, FR-013) — the shell's observable state, so the pending
    /// indicator is not guesswork. Empty when no sequence is in flight.
    #[must_use]
    pub fn pending_chords(&self) -> &[gorgon_petra::keymap::Chord] {
        self.dispatcher.pending()
    }

    /// Install the frame input routing is computed against, bringing the
    /// binding table in step with it in the same motion (FR-009: a fiber's
    /// bindings are gone in the same frame the fiber unloads in).
    ///
    /// Every site that replaces `last_frame` goes through here. A second
    /// direct assignment is a second place to forget the sync, and a binding
    /// table one frame stale is exactly the class of bug that reads as "the
    /// key stopped working after I closed that panel".
    fn place_frame(&mut self, frame: PetrifiedFrame) {
        let events = self.dispatcher.sync(&frame.placements);
        for event in &events {
            self.app.keymap_event(event);
        }
        self.last_frame = Some(frame);
    }

    /// Declare the transition definitions this application's trees name.
    ///
    /// Registers them with the engine **and** declares their names into the
    /// registry tree acceptance runs against, in one motion
    /// ([`gorgon_petra::anim::TransitionRegistry::declare_into`]): a name the
    /// engine can resolve is a name a tree may use, and one it cannot is a
    /// tree-acceptance error, which is what
    /// `gorgon_petra::tree::TransitionRef`'s own doc promises.
    ///
    /// Merges `definitions` onto the shipped registry and resets every
    /// trajectory in flight. An application name wins when it collides with
    /// a shipped one; a name the application does not mention stays shipped
    /// so a `toggle` still slides after a host registers the cat walk.
    pub fn set_transitions(&mut self, definitions: TransitionRegistry) -> &mut Self {
        let mut merged = gorgon_petra::anim::shipped_registry();
        for name in definitions.names() {
            if let Some(def) = definitions.get(name) {
                merged.register(name.to_owned(), def.clone());
            }
        }
        merged.declare_into(&mut self.registry);
        self.motion = FrameMotion::new(merged);
        self
    }

    /// Turn reduced motion on or off.
    ///
    /// The host is where this belongs: it is a platform accessibility
    /// preference, not a design-system fact and not part of the theme. Putting
    /// it on `Theme` or `ThemeSnapshot` would give it a revision, and a theme
    /// revision is both a measure-cache key and a frame-digest input — so
    /// toggling it would change the digest of every frame in the application,
    /// including frames with no motion in them, which is the opposite of
    /// FR-031's "identical end states". The argument in full, with the two
    /// rejected alternatives, is in
    /// `.agents/notes/implemented/architecture/2026-08-23-petra-motion.md`.
    ///
    /// Turning it on completes every running movement transition instantly at
    /// its target.
    pub fn set_reduced_motion(&mut self, on: bool) -> &mut Self {
        self.motion.set_reduced_motion(on);
        self.caret.set_reduced_motion(on);
        self
    }

    /// The motion state: frame counts and the zero-idle audit.
    #[must_use]
    pub fn motion(&self) -> &FrameMotion {
        &self.motion
    }

    /// The flying underline. Tests read this; painting reads [`FocusCaret::rect`].
    #[must_use]
    pub fn caret(&self) -> &FocusCaret {
        &self.caret
    }

    /// How many tessellated meshes the last full paint kept. Tests assert a
    /// hop has a scene to replay; zero means the bake never ran.
    #[must_use]
    pub fn scene_mesh_count(&self) -> usize {
        self.scene.len()
    }

    /// Whether a GPU scene texture is bound and ready to blit. Headless lib
    /// tests stay `false` so they do not need a GPU.
    #[must_use]
    pub fn scene_texture_bound(&self) -> bool {
        self.scene_texture_has_front()
    }

    /// How many times this host has called `paint_frame_with_caret`. A hop
    /// that reuses a cached scene must not increment this.
    #[must_use]
    pub fn full_paint_count(&self) -> u32 {
        self.full_paints
    }

    /// Passes in the hop still in flight, or 0 when idle.
    #[must_use]
    pub fn hop_passes(&self) -> u32 {
        self.hop_passes
    }

    /// Passes the last completed hop took. 0 before any hop has landed.
    #[must_use]
    pub fn last_hop_passes(&self) -> u32 {
        self.last_hop_passes
    }

    /// Replace the set of contributed surfaces this shell shows.
    ///
    /// The shell end of `contracts/surface-contribution.md`'s mount path.
    /// Every frame from here on splices each contribution into the node its
    /// `slot` names, under the key `ui:<id>`.
    ///
    /// # What this is not
    ///
    /// It is not a transport. `petra-egui` depends on nothing under
    /// `gorgon/` and must not: a ctl client inside the renderer would link
    /// the daemon, its kernel and its Lua host into the process that draws.
    /// Whoever holds the ctl connection calls this — spec 004's shell binary,
    /// which may depend on both crates. The argument is an owned snapshot,
    /// so nothing on the frame path can call back into a fiber
    /// (`contracts/surface-contribution.md` §8): there is no timeout to tune
    /// because there is no call.
    ///
    /// # Order
    ///
    /// Contributions are spliced into a slot in the order given here and are
    /// never re-sorted. §6 makes that order `TraceSeq` of the `contribute`
    /// call, which only the daemon knows.
    ///
    /// # Cost
    ///
    /// Expansion and stage-2 acceptance run **here**, once, not per frame.
    /// A frame pays for a walk of the application's tree and a shallow clone
    /// of the path down to each mount point; every other `Arc` in the tree is
    /// handed on untouched, so the incremental-frame proof (`Arc::ptr_eq`)
    /// still holds for the subtrees this did not enter.
    ///
    /// # Size
    ///
    /// Expansion is depth-capped
    /// ([`gorgon_petra::component::registry::MAX_DEPTH`]) and cannot loop —
    /// a constructor in `gorgon_petra::component` has no way to name another
    /// component — so an expanded tree is bounded by the size of what was
    /// handed in. Bounding *that* is the caller's job: on the shipped path
    /// the daemon's 16 MiB ctl frame cap is what does it.
    pub fn set_contributions(&mut self, contributions: Vec<Contribution>) -> &mut Self {
        // The frame this set first reaches. `peek`, not the last frame's
        // seq: a snapshot accepted now is on screen at the next petrify, so
        // its published age starts at zero there rather than at one.
        let seq = self.counter.peek();
        let mut kept: Vec<Contribution> = Vec::with_capacity(contributions.len());
        for incoming in contributions {
            match self.ledger.accept(incoming.id, incoming.revision, seq) {
                PushOutcome::Advanced => kept.push(incoming),
                // Not newer than what is already on screen, so taking it
                // would replace a newer picture with an older one. The held
                // snapshot stays, and the arrival is dropped rather than
                // silently promoted.
                PushOutcome::Superseded => {
                    if let Some(held) = self.contributions.iter().find(|c| c.id == incoming.id) {
                        kept.push(held.clone());
                    }
                }
            }
        }
        // Everything the publisher no longer lists is retracted, which is the
        // ordinary unload path (§7) rather than a bespoke `ui` teardown.
        for gone in &self.contributions {
            if !kept.iter().any(|c| c.id == gone.id) {
                self.ledger.retract(gone.id);
                // FR-037: whatever the surface's fiber registered goes with
                // the surface. Its owner is its mount key, the one string
                // that already attributes the surface to the fiber.
                self.images
                    .release_owner(&crate::image::contribution_owner(gone.id));
            }
        }
        self.contributions = kept;
        self.prepared_stale = true;
        // Measured sizes are keyed by canonical node id, and a contribution
        // republished under the same `ui:<id>` reuses every id beneath it
        // with different content. Without this the new text would be laid out
        // to the old text's extent.
        self.cache.apply(&ChangeSet::All);
        // Nothing else will ask for a frame. A window sitting idle is the
        // normal state of a shell (SC-002), and a plugin that mounted a
        // surface into one would otherwise wait for an unrelated event.
        self.ctx.request_repaint();
        self
    }

    /// Every retained tree that has folded: the contributions first, then the
    /// application's own.
    fn folded(&self) -> impl Iterator<Item = &ResolvedTree> {
        self.prepared
            .iter()
            .filter_map(|prepared| prepared.resolved.as_ref())
            .chain(std::iter::once(&self.retained_app))
    }

    /// Every `(node id, property)` the retained trees bind to `slot`.
    ///
    /// The reverse index a slot table hands to its dirty classes (task R-2);
    /// exposed here so a caller can ask what a change would touch before it
    /// sends one. It covers what is folded now: a tree still refusing its
    /// missing values has no index yet and joins the answer the moment its
    /// fold lands.
    #[must_use]
    pub fn slot_bindings(&self, slot: &str) -> Vec<(String, PropKey)> {
        let mut out: Vec<(String, PropKey)> = Vec::new();
        for tree in self.folded() {
            out.extend(
                tree.index()
                    .get(slot)
                    .iter()
                    .map(|site| (site.node.clone(), site.prop)),
            );
        }
        out.sort();
        out.dedup();
        out
    }

    /// Canonical ids (tree-relative, `/ui:<id>/…`) of every component a
    /// change to `slot` would re-expand: the component-parameter half of
    /// [`Host::slot_bindings`].
    #[must_use]
    pub fn slot_components(&self, slot: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .prepared
            .iter()
            .filter_map(|prepared| prepared.expanded.as_ref())
            .flat_map(|expanded| {
                expanded
                    .units()
                    .iter()
                    .filter(|unit| unit.slots().contains(slot))
                    .map(|unit| expanded.unit_id(unit))
            })
            .collect();
        out.sort();
        out
    }

    /// The components the last [`Host::apply_slot_changes`] that landed
    /// re-expanded, as canonical ids (tree-relative), sorted.
    #[must_use]
    pub fn regrown_components(&self) -> &[String] {
        &self.last_regrown
    }

    /// Fold the retained trees against one batch of slot values (design §7).
    ///
    /// Atomic: one commit group across every retained tree, and it is applied
    /// nowhere unless every tree accepts the batch. The rejection is by cause
    /// — a stale version is the caller's bug (a slot table pushing an
    /// out-of-order write), and swallowing it would draw a frame that lies
    /// about what it holds.
    ///
    /// Returns what was re-folded, one `(node id, property)` per binding
    /// site the batch touched, deduplicated and sorted: that is the caller's
    /// report of where the change landed. A tree that binds none of the
    /// changed slots is not refolded at all, so the cost is the touched
    /// subtrees and not every retained tree (design §12's constant-fold
    /// guarantee).
    ///
    /// A contribution card standing in for a tree whose values had not
    /// arrived gives way on this call: the fold re-runs against what the
    /// batch left behind (design §8), and the next pass splices the tree.
    ///
    /// Legacy `ChangeSet::All` path is untouched: `set_contributions` is
    /// parallel surface for republish, and only the slot-driven updates here
    /// invalidate by dirty class (design §5, task R-2).
    ///
    /// Invalidation is keyed: the layout-class sites the reverse index
    /// reports, as full frame ids, and nothing else. A paint-class change
    /// (selected, disabled, opacity, image) touches no measured size at all,
    /// so it invalidates nothing and only asks for damage.
    ///
    /// A component whose bound parameter (`ComponentRef::bound`) reads a
    /// changed slot re-expands — that component's subtree alone — inside the
    /// same commit group; the regrown subtree is grafted onto the old one so
    /// every unchanged node keeps its `Arc` and Merkle hash, and exactly the
    /// nodes whose content moved join the keyed invalidation.
    /// [`Host::regrown_components`] names what re-expanded.
    pub fn apply_slot_changes(
        &mut self,
        changes: &[SlotChange],
    ) -> Result<Vec<(String, PropKey)>, ApplyError> {
        // The one stale check that matters — see `slots`.
        self.slots.check(changes)?;
        let mut touched: Vec<(String, PropKey)> = Vec::new();
        let mut dirty: BTreeSet<String> = BTreeSet::new();
        let mut regrown: Vec<String> = Vec::new();
        // Clone-land-commit: `land_batch` answers uncommitted, and nothing is
        // committed unless every tree accepts the batch (design §1's commit
        // group). The clones share every `Arc` child they do not enter, and a
        // batch is a slot table push, not a frame. A component whose bound
        // parameter moved re-expands inside the same landing, so a regrowth
        // that refuses refuses the batch.
        let mut commit: Vec<(usize, ResolvedTree, Option<ViewNode>)> = Vec::new();
        for (ix, prepared) in self.prepared.iter().enumerate() {
            if let Some(tree) = &prepared.resolved {
                let landed = land_batch(tree, prepared.expanded.as_ref(), &self.registry, changes)?;
                let key = contribution_key(prepared.id);
                let prefix = self.mounted_parents.get(key.as_str()).map(String::as_str);
                record_sites(&mut touched, &mut dirty, prefix, landed.sites);
                let mut expansion = None;
                if let Some(grown) = landed.regrown {
                    // Every node whose content the regrowth moved is named,
                    // whatever its dirty class: a constructor re-run can move
                    // constraints and text as readily as a fill.
                    if let Some(prefix) = prefix {
                        dirty.extend(grown.named().map(|id| format!("{prefix}{id}")));
                    }
                    regrown.extend(grown.units.into_iter().map(|unit| unit.id));
                    expansion = Some(grown.expansion);
                }
                commit.push((ix, landed.resolved, expansion));
            }
        }
        let app_landed = land_batch(&self.retained_app, None, &self.registry, changes)?;
        // The application's tree is the frame's own root: its site ids are
        // full frame ids already, joined with nothing.
        record_sites(&mut touched, &mut dirty, Some(""), app_landed.sites);
        for (ix, tree, expansion) in commit {
            let prepared = &mut self.prepared[ix];
            prepared.resolved = Some(tree);
            if let Some(expansion) = expansion
                && let Some(expanded) = &mut prepared.expanded
            {
                prepared.node = expansion.clone();
                expanded.commit(expansion);
            }
        }
        self.retained_app = app_landed.resolved;
        self.slots.absorb(changes);
        regrown.sort();
        regrown.dedup();
        self.last_regrown = regrown;
        // A fold that refused for want of values re-runs now, and its card
        // gives way if they have all arrived. A re-fold that fails again
        // still moves what is on screen — the card says a different cause —
        // so it counts as a change below. The application's own tree
        // re-folds every pass (`mount_contributions`), so a refusal there is
        // the same signal without a fold here.
        let app_refused = self.app_fold_refused;
        let mut refolded = app_refused;
        // A tree still refusing hangs as a card whose cause text this batch
        // may have changed. No binding reports that, so whatever the last
        // frame carried under the card's root joins the dirty set below.
        //
        // The retry re-prepares from the contribution as published rather
        // than re-folding the last expansion: a card may be waiting on the
        // slot a bound component parameter reads, and then there is no
        // expansion yet to fold. A set replaced since the last pass
        // (`prepared_stale`) is re-prepared whole at the next pass, against
        // the values this batch just stored, so it needs no retry here.
        let mut stale_roots: Vec<String> = Vec::new();
        let retry: Vec<usize> = if self.prepared_stale {
            Vec::new()
        } else {
            self.prepared
                .iter()
                .enumerate()
                .filter(|(_, p)| p.binds && p.fold_refused.is_some())
                .map(|(ix, _)| ix)
                .collect()
        };
        refolded |= self.prepared_stale;
        for ix in retry {
            refolded = true;
            let id = self.prepared[ix].id;
            let key = contribution_key(id);
            let prefix = self.mounted_parents.get(key.as_str()).cloned();
            let Some(contribution) = self.contributions.iter().find(|c| c.id == id) else {
                panic!(
                    "prepared contribution {id} has no published contribution while the prepared \
                     set is current; the two are rebuilt together, so this is a host bug"
                );
            };
            let fresh = self.prepare_one(contribution);
            if let (None, Some(resolved)) = (fresh.refused(), &fresh.resolved) {
                let sites = resolved
                    .index()
                    .iter()
                    .flat_map(|(_, sites)| sites.iter().map(|site| (site.node.clone(), site.prop)))
                    .collect();
                record_sites(&mut touched, &mut dirty, prefix.as_deref(), sites);
            }
            // Whether the card gave way or now says a different cause, what
            // the last frame carried under it is no longer what is drawn.
            if let Some(prefix) = &prefix {
                stale_roots.push(format!("{prefix}/{key}"));
            }
            self.prepared[ix] = fresh;
        }
        touched.sort();
        touched.dedup();
        if !touched.is_empty() || refolded {
            // The content at risk under a card is exactly what the last
            // frame carried beneath it; an application refusal swapped the
            // whole root, which is every placement that frame has.
            let last = self.last_frame.as_ref();
            for root in stale_roots {
                let under = format!("{root}/");
                if let Some(frame) = last {
                    for placement in &frame.placements {
                        if placement.id == root || placement.id.starts_with(&under) {
                            dirty.insert(placement.id.clone());
                        }
                    }
                }
            }
            if app_refused && let Some(frame) = last {
                for placement in &frame.placements {
                    dirty.insert(placement.id.clone());
                }
            }
            // What the pictures on screen hold was folded against the old
            // values; `slots_stale` is what stops `can_reuse_frame` painting
            // the last one again. The measure cache is invalidated by the
            // dirty set alone: design §5's keyed `ChangeSet::Nodes`, never
            // `ChangeSet::All`.
            self.slots_stale = true;
            let invalidation = if dirty.is_empty() {
                ChangeSet::None
            } else {
                ChangeSet::Nodes(dirty)
            };
            self.cache.apply(&invalidation);
            self.ctx.request_repaint();
        }
        Ok(touched)
    }

    /// The contributions this shell was last given, in publication order.
    #[must_use]
    pub fn contributions(&self) -> &[Contribution] {
        &self.contributions
    }

    /// What the last built frame did with each contribution.
    ///
    /// Read it. A [`MountOutcome::NoSuchSlot`] against a root that cannot
    /// hold children is the one outcome with nothing on screen to show for
    /// it, and this is where it is recorded.
    ///
    /// Empty until the first frame that builds a tree; a pass that reuses
    /// the last frame does not rebuild this.
    #[must_use]
    pub fn mounts(&self) -> &[MountReport] {
        &self.mounts
    }

    /// Record that this contribution's fiber owes an answer the shell has not
    /// had, which is what makes the snapshot on screen stale (§8).
    ///
    /// Called by whoever sent the fiber something — a routed press on a
    /// contributed control, say — never by the frame path, which sends
    /// nothing. Returns whether the ledger holds that contribution at all.
    ///
    /// Staleness is *behind*, not *old*: a surface nobody has asked anything
    /// of is never stale however long it has been on screen, and there is no
    /// clock here to make it so.
    pub fn contribution_behind(&mut self, id: ContributionId) -> bool {
        let seq = self.counter.peek();
        let marked = self.ledger.mark_behind(id, seq);
        if marked {
            // The stale flag rides `ContributionStatus::mount`, so the frame
            // that carries it has to be rebuilt.
            self.prepared_stale = true;
            self.ctx.request_repaint();
        }
        marked
    }

    /// Every live contribution's retained-snapshot status as of the frame
    /// last built: its revision, the frame it was accepted at, its age in
    /// frames, and whether it is behind.
    ///
    /// The "age published beside it" §8 asks for.
    #[must_use]
    pub fn contribution_statuses(&self) -> Vec<ContributionStatus> {
        self.ledger.statuses(self.counter.peek())
    }

    /// Expand every contribution and put it through stage-2 acceptance.
    ///
    /// **Expand, then validate.** The two are not interchangeable:
    /// `validate` refuses [`NodeKind::Component`] by name and layout's own
    /// arms `unreachable!` on it, so a reference that reached either would be
    /// a refusal or a panic rather than a picture. Expansion is what turns
    /// the name a plugin wrote into the subtree the library ships.
    ///
    /// Acceptance is [`validate`] against `self.registry` — the same
    /// function and the same live registry an application's own tree goes
    /// through in [`Host::pass`], which is what
    /// `contracts/surface-contribution.md` §5's "no weaker, plugin-specific
    /// path" asks for. A plugin naming a `custom` kind this host registered
    /// is accepted for exactly the reason the application would be; one
    /// naming a token this theme does not define is refused for exactly the
    /// reason the application would be.
    ///
    /// Fold now, against every value delivered so far (design §8's
    /// snapshot-first order). A slot with no value is a refusal naming it,
    /// on its own card in the mount slot — the frame must not draw a picture
    /// that lies — and the card gives way the moment the values arrive,
    /// because `binds` stays set and `Host::apply_slot_changes` re-prepares.
    /// [`Host::prepare_one`] is the per-contribution body.
    fn prepare_contributions(&mut self) {
        let prepared = self
            .contributions
            .iter()
            .map(|contribution| self.prepare_one(contribution))
            .collect();
        self.prepared = prepared;
        self.prepared_stale = false;
    }

    /// `node` keyed `ui:<id>` and flagged with this contribution's staleness,
    /// through the one call that does both.
    ///
    /// **After expansion, never before.** Expanding a component-rooted tree
    /// returns what the constructor built, under the *constructor's* key, so
    /// a tree keyed first would lose the key it was mounted under and two
    /// contributions in one list slot could collide as
    /// `Violation::DuplicateSiblingKey` — which refuses the whole tree, so
    /// one plugin could refuse another's surface.
    /// `gorgon_petra::semantic`'s
    /// `a_contribution_is_mounted_after_its_components_are_expanded` pins it.
    fn keyed(&self, id: ContributionId, node: ViewNode) -> ViewNode {
        match self.ledger.status(id, self.counter.peek()) {
            Some(status) => status.mount(node),
            // Unreachable by construction: `self.contributions` only holds
            // ids the ledger accepted, and only ids it no longer holds are
            // retracted. Keyed anyway rather than left bare, because an
            // unkeyed contribution is a sibling-key collision waiting to
            // refuse somebody else's tree.
            None => {
                debug_assert!(false, "no ledger entry for a live contribution {id}");
                let mut node = node;
                node.key = contribution_key(id);
                node
            }
        }
    }

    /// Splice every prepared contribution into `root` and report what
    /// happened to each.
    ///
    /// Two walks, and they are the two halves of one question. The first
    /// counts how many nodes carry each wanted key and records the child
    /// index path to each, because a key is identity *within a parent* and
    /// says nothing about the tree: two nodes may carry `shell.status-bar`,
    /// and mounting under whichever the walk met first would put a plugin's
    /// surface somewhere nobody chose. The second follows the recorded paths
    /// and touches nothing else.
    fn mount_contributions(&mut self, mut root: ViewNode) -> ViewNode {
        if self.prepared_stale {
            self.prepare_contributions();
        }
        // The application's own tree folds here, before anything is spliced
        // into it: a `bound` property in it resolves against the same held
        // values as every contribution's, and a fold that refuses paints
        // `refusal_view` with its cause rather than a picture that lies.
        root = if carries_bindings(&root) {
            match self.retained_app.refold(&root) {
                Ok(()) => {
                    self.app_fold_refused = false;
                    self.retained_app.tree().clone()
                }
                Err(err) => {
                    self.app_fold_refused = true;
                    refusal_view(&format!(
                        "a bound property in the application's tree refused to resolve: {err}"
                    ))
                }
            }
        } else {
            self.app_fold_refused = false;
            root
        };
        if self.prepared.is_empty() {
            self.mounts.clear();
            self.slots_stale = false;
            return root;
        }

        let wanted: BTreeSet<&str> = self.prepared.iter().map(|p| p.slot.as_str()).collect();
        let mut found: BTreeMap<&str, Vec<Vec<usize>>> = BTreeMap::new();
        find_slots(&root, &wanted, &mut Vec::new(), &mut found);

        // Collected rather than spliced as they are found: `root` is
        // borrowed by the path walk above, and a card built inside the loop
        // would need `self.registry` while `self.prepared` is borrowed.
        let mut mounts = Vec::with_capacity(self.prepared.len());
        let mut recorded: Vec<(String, String)> = Vec::with_capacity(self.prepared.len());
        let mut placed: Vec<(Vec<usize>, ViewNode)> = Vec::new();
        let mut orphans: Vec<ViewNode> = Vec::new();
        for prepared in &self.prepared {
            let paths = found
                .get(prepared.slot.as_str())
                .map_or(&[][..], Vec::as_slice);
            let outcome = match paths {
                [path] => {
                    if let Some(reason) = prepared.refused() {
                        // A refused contribution still takes its own slot,
                        // as the card that says why (and that gives way when
                        // the values it was waiting on arrive).
                        placed.push((
                            path.clone(),
                            self.keyed(
                                prepared.id,
                                contribution_card(
                                    prepared.id,
                                    &prepared.slot,
                                    reason,
                                    self.registry.vocabulary(),
                                ),
                            ),
                        ));
                        MountOutcome::Refused(reason.to_owned())
                    } else {
                        let mut node = prepared.drawn().clone();
                        // Contributions are owned snapshots. Advance every
                        // ambient component (spinner, skeleton pulse,
                        // indeterminate bar) to this pass's clock so it moves
                        // without Lua republishing every frame. Under reduced
                        // motion the skeleton draws Carbon's own
                        // `animation: none` rest state
                        // (`specs/008-petra-carbon-variants/contracts/skeleton.md`).
                        advance_ambient(
                            &mut node,
                            self.pass_clock,
                            self.motion.scheduler().engine().policy().reduced_motion(),
                        );
                        placed.push((path.clone(), self.keyed(prepared.id, node)));
                        MountOutcome::Mounted
                    }
                }
                [] => {
                    orphans.push(self.keyed(
                        prepared.id,
                        contribution_card(
                            prepared.id,
                            &prepared.slot,
                            &format!(
                                "no node in this shell's tree carries the key `{}`",
                                prepared.slot
                            ),
                            self.registry.vocabulary(),
                        ),
                    ));
                    MountOutcome::NoSuchSlot
                }
                many => {
                    orphans.push(self.keyed(
                        prepared.id,
                        contribution_card(
                            prepared.id,
                            &prepared.slot,
                            &format!(
                                "{} nodes carry the key `{}`, so which one is \"the\" slot has \
                                 no answer; the shell refuses rather than guessing",
                                many.len(),
                                prepared.slot
                            ),
                            self.registry.vocabulary(),
                        ),
                    ));
                    MountOutcome::AmbiguousSlot(many.len())
                }
            };
            // Where this artifact (tree or card) hangs in the frame — the
            // join a reverse-index site needs before it may invalidate a
            // measured size (task R-2). An orphan hangs under the root.
            let parent = match paths {
                [path] => id_at_path(&root, path),
                _ => id_at_path(&root, &[]),
            };
            if let Some(parent) = parent {
                recorded.push((contribution_key(prepared.id).to_string(), parent));
            }
            mounts.push(MountReport {
                id: prepared.id,
                slot: prepared.slot.clone(),
                outcome,
            });
        }
        self.mounted_parents = recorded.into_iter().collect();
        self.mounts = mounts;

        for (path, node) in placed {
            attach(node_at_path(&mut root, &path), node);
        }
        // A card with nowhere to go still has to be visible, so it goes to
        // the root. A root that cannot hold children leaves `Host::mounts`
        // as the only record, which is why that accessor exists and why its
        // doc says to read it.
        if !orphans.is_empty() && root.kind.is_container() {
            for card in orphans {
                attach(&mut root, card);
            }
        }
        // This pass folded every retained tree against the held slot data, so
        // the change generation they carry is current.
        self.slots_stale = false;
        root
    }
}

impl<A: App> eframe::App for Host<A> {
    /// eframe hands us a `Ui`; we take its context and never touch it again.
    ///
    /// Painting has to happen here rather than in `App::logic`, which eframe
    /// documents as "you may NOT show any ui or do any painting" — so this is
    /// the one place a frame can be drawn. Receiving a `Ui` is not the same as
    /// laying out with one: `ui.ctx()` is the whole of what this uses, and the
    /// `Ui`'s cursor, spacing, and layout stack stay untouched.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.pass_in_window(ui.ctx(), frame);
    }
}

/// Physical pixel size of the Petra page, matching the viewport this host
/// already measures in points. Zero when the window has no area.
#[cfg(not(target_arch = "wasm32"))]
fn physical_window_px(ctx: &Context) -> [u32; 2] {
    let ppp = ctx.pixels_per_point();
    let rect = ctx.content_rect();
    [
        (rect.width() * ppp).round() as u32,
        (rect.height() * ppp).round() as u32,
    ]
}

/// The view a refused tree is replaced with, so the violations are on screen.
/// Whether `event` is the operator asking for the selection to be copied.
///
/// Two shapes, both real. See [`App::copy_selection`], which carries the
/// argument for why this is not one shape with a fallback.
#[must_use]
fn asks_for_a_copy(event: &InputEvent) -> bool {
    match event {
        InputEvent::Copy => true,
        InputEvent::Key {
            key: KeyCode::Char('c'),
            pressed: true,
            modifiers,
            ..
        } => modifiers.ctrl || modifiers.meta,
        _ => false,
    }
}

/// Fold sites to the host frame ids [`MeasureCache`] is keyed by, and record
/// them as the properties this batch dirtied (design §5's keyed
/// invalidation).
///
/// `prefix` is the frame id of the node the tree's re-keyed root
/// (`ui:<id>`) mounts under — `Some("")` for the application's own tree,
/// whose site ids are already full frame ids. `touched` keeps the
/// tree-relative form the reverse index reports (the caller sees the same
/// ids [`ResolvedTree::apply_slot_changes`] returns); only `dirty` — the
/// measure cache's own vocabulary — joins the prefix. A site outside a
/// layout dirty class joins `touched` alone: it changes what is painted,
/// never what is measured (§5: paint vs layout).
fn record_sites(
    touched: &mut Vec<(String, PropKey)>,
    dirty: &mut BTreeSet<String>,
    prefix: Option<&str>,
    sites: Vec<(String, PropKey)>,
) {
    for (node, key) in sites {
        if let DirtyClass::Layout = key.dirty_class()
            && let Some(prefix) = prefix
        {
            dirty.insert(format!("{prefix}{node}"));
        }
        touched.push((node, key));
    }
}

/// The canonical frame id of the node `path` names under `root`.
///
/// The same walk [`find_slots`] indexes by, producing the same ids
/// `layout::measure` keys [`MeasureCache`] with: root key, then one key per
/// step of the child-index path.
fn id_at_path(root: &ViewNode, path: &[usize]) -> Option<String> {
    let mut at = KeyPath::root();
    at.push(root.key.clone());
    let mut node = root;
    for &ix in path {
        node = node.children.get(ix)?;
        at.push(node.key.clone());
    }
    Some(at.id())
}

/// Record the child-index path of every node whose key is in `wanted`.
///
/// Read-only, so no `Arc` in the tree is cloned by looking. The paths are
/// what let the splice reach a mount point while touching only its ancestors.
fn find_slots<'a>(
    node: &ViewNode,
    wanted: &BTreeSet<&'a str>,
    path: &mut Vec<usize>,
    found: &mut BTreeMap<&'a str, Vec<Vec<usize>>>,
) {
    if let Some(slot) = wanted.get(node.key.as_str()) {
        found.entry(slot).or_default().push(path.clone());
    }
    for (index, child) in node.children.iter().enumerate() {
        path.push(index);
        find_slots(child, wanted, path, found);
        path.pop();
    }
}

/// The node `path` names, cloning only the nodes on the way to it.
///
/// `Arc::make_mut` clones a node when it is shared and hands back the
/// existing one when it is not, and either way its children stay the same
/// allocations. So the ancestors of a mount point are rebuilt — they changed
/// — and every subtree hanging off them is passed on by pointer, which is
/// what keeps `Arc::ptr_eq` a usable proof of "unchanged" for the rest of the
/// frame.
///
/// # Panics
/// Never on a path from [`find_slots`] against the same tree: the indices
/// came from that tree's own `children` vectors and nothing has resized them.
fn node_at_path<'a>(root: &'a mut ViewNode, path: &[usize]) -> &'a mut ViewNode {
    let mut node = root;
    for &index in path {
        node = Arc::make_mut(&mut node.children[index]);
    }
    node
}

/// Add `child` to `parent`, replacing a child that already carries its key.
///
/// Replacing rather than appending is what makes the splice unable to refuse
/// the whole frame: two children with one key is `Violation::DuplicateSiblingKey`,
/// which refuses the tree it is in — so a shell squatting on `ui:7` inside a
/// mount slot would blank the window instead of losing an argument with the
/// mount path. Contribution ids are unique, so no two contributions can reach
/// this with the same key.
fn attach(parent: &mut ViewNode, child: ViewNode) {
    if let Some(taken) = parent.children.iter_mut().find(|old| old.key == child.key) {
        *taken = Arc::new(child);
    } else {
        parent.children.push(Arc::new(child));
    }
}

/// The card the shell paints in place of a contribution it could not mount.
///
/// Keyed `ui:<id>` like the subtree it stands in for, so a refused
/// contribution is attributable by exactly the path a mounted one is
/// (`contracts/surface-contribution.md` §9) and `who-owns ui:7` still
/// answers.
///
/// # Why it checks the vocabulary before binding a token
///
/// This card is spliced into the application's tree and is then accepted
/// against the application's registry along with it. `refusal_view` can bind
/// `surface.base` and `status.down` unconditionally because it *replaces* the
/// tree and is checked against the shipped vocabulary; this one cannot, and a
/// card that refused acceptance would turn one plugin's bad tree into a
/// blank window — the precise failure it exists to prevent. So it binds each
/// token only where the live theme defines it at the right kind, and is a
/// legible unstyled card under a theme that defines neither.
fn contribution_card(
    id: ContributionId,
    slot: &str,
    reason: &str,
    vocabulary: &Vocabulary,
) -> ViewNode {
    let mut props = Props::default();
    for (paint_slot, token) in [
        // A card, so it sits on the shell's ground rather than repainting it.
        ("background", "surface.raised"),
        // Carbon's inline notification carries its severity on the leading
        // edge, and this is the same shape for the same reason: the ground
        // stays legible under any theme and the colour still says "error".
        ("border-left", "support-error"),
        ("foreground", "text.primary"),
    ] {
        if let Some(name) = declared(vocabulary, token, TokenKind::Color) {
            props.tokens.insert(paint_slot.into(), name);
        }
    }
    // Text flush against the edge of its own card reads as a rendering bug
    // rather than as a message. Both of these are token references and are
    // dropped when the live theme does not define the name, exactly as the
    // colours above are.
    props.padding = declared(vocabulary, "spacing-05", TokenKind::Spacing).map(InsetRefs::all);
    props.spacing = declared(vocabulary, "spacing-03", TokenKind::Spacing);
    // Keyed with the contribution's own key here too, even though
    // `Host::keyed` sets it again: a card that left `Host::keyed`'s path
    // would still be a well-formed, attributable node rather than one keyed
    // whatever this function felt like.
    let mut card = ViewNode::new(NodeKind::Stack, contribution_key(id))
        .with_props(props)
        .child(text_line(
            "headline",
            &format!("{id} was refused; it asked for the slot `{slot}`"),
            declared(vocabulary, "typography.heading-sm", TokenKind::Typography),
        ))
        .child(text_line(
            "reason",
            reason,
            declared(vocabulary, "typography.body", TokenKind::Typography),
        ));
    // The card is not interactive, so a label is not required — it is here
    // because a screen reader that reached the two runs separately would
    // announce a reason with nothing to attach it to.
    card.semantics.label = Some(format!("refused contribution {id}"));
    card
}

/// `token` as a [`TokenName`], but only when the live theme defines it at
/// `kind`.
///
/// The gate on every token [`contribution_card`] binds. A card that named a
/// token the application's registry has never heard of would be refused by
/// the acceptance the whole application tree goes through, which would turn
/// one plugin's bad tree into a blank window — the precise failure the card
/// exists to prevent.
fn declared(vocabulary: &Vocabulary, token: &str, kind: TokenKind) -> Option<TokenName> {
    let name = TokenName::new(token).expect("a shipped token name is well-formed");
    (vocabulary.kind_of(&name) == Some(kind)).then_some(name)
}

/// One run of text inside [`contribution_card`].
fn text_line(key: &str, text: &str, style: Option<TokenName>) -> ViewNode {
    ViewNode::new(NodeKind::Text, key).with_props(Props {
        text: Some(text.to_owned()),
        style,
        wrap: Some(TextWrap::Wrap),
        ..Props::default()
    })
}

fn refusal_view(message: &str) -> ViewNode {
    let mut tokens = Props::default();
    tokens
        .tokens
        .insert("background".into(), TokenName::new("surface.base").unwrap());
    tokens
        .tokens
        .insert("foreground".into(), TokenName::new("status.down").unwrap());
    ViewNode::new(NodeKind::Stack, "petra-tree-refused")
        .with_props(tokens)
        .child(
            ViewNode::new(NodeKind::Text, "violations").with_props(Props {
                text: Some(message.to_owned()),
                ..Props::default()
            }),
        )
}

/// The vocabulary a registry is given: every name `theme` defines, plus the
/// application's own declarations on top.
///
/// Built fresh from the theme rather than merged into the previous one, so a
/// name the *old* theme defined and the new one does not leaves the
/// vocabulary with it. Merging would keep accepting trees that name it, and
/// the frame that resolved one would panic — which is the whole failure this
/// composition exists to prevent.
fn composed_vocabulary(theme: &Theme, extra: &Vocabulary) -> Vocabulary {
    let mut vocabulary = Vocabulary::from_theme(theme);
    for name in extra.names() {
        if let Some(kind) = extra.kind_of(name) {
            vocabulary.declare(DesignToken::new(name.clone(), kind));
        }
    }
    for status in extra.statuses() {
        vocabulary.declare_status(status.clone());
    }
    vocabulary
}

/// A presenter over the shipped dark theme, for callers that have no theme of
/// their own yet.
#[must_use]
pub fn default_presenter() -> Presenter {
    Presenter::new(gorgon_petra::token::dark())
}

/// Where two frames of the same tree differ, in words, or `None` when they
/// are the same frame (the sequence number aside).
///
/// Placements first, in order, because a stale carried-over subtree shows up
/// there by name; then paint payloads, subtree hashes and the digest, which
/// can only differ without a placement differing if a payload went stale.
fn first_difference(a: &PetrifiedFrame, b: &PetrifiedFrame) -> Option<String> {
    for (index, (x, y)) in a.placements.iter().zip(&b.placements).enumerate() {
        if x != y {
            return Some(format!(
                "placement {index} ({}): carried {x:?}, full {y:?}",
                x.id
            ));
        }
    }
    if a.placements.len() != b.placements.len() {
        let longer = if a.placements.len() > b.placements.len() {
            &a.placements
        } else {
            &b.placements
        };
        let extra = &longer[a.placements.len().min(b.placements.len())];
        return Some(format!(
            "{} placements carried, {} placed in full; first unmatched {}",
            a.placements.len(),
            b.placements.len(),
            extra.id
        ));
    }
    for (index, (x, y)) in a.content.iter().zip(&b.content).enumerate() {
        if x != y {
            return Some(format!(
                "paint content {index} ({}): carried {x:?}, full {y:?}",
                a.placements[index].id
            ));
        }
    }
    if a.subtree_hashes != b.subtree_hashes || a.subtree_len != b.subtree_len || a.slots != b.slots
    {
        return Some("subtree hashes, lengths or slots differ".to_owned());
    }
    (a.digest != b.digest).then(|| format!("digest {:?} against {:?}", a.digest, b.digest))
}

#[cfg(test)]
mod tests {
    use super::{
        App, ChangeSet, FiredIntent, Host, default_presenter, fired_behaviour, petra_layer,
        refusal_view,
    };
    use crate::testing::{boot, boot_in, boot_with, construct, construct_with, headless, step};
    use crate::text::CustomMeasureCtx;
    use crate::text_rendering::coverage_plan;
    use egui::{Context, Event, Key, Modifiers, RawInput};
    use gorgon_petra::frame::PetrifiedFrame;
    use gorgon_petra::geom::{Point, Rect, Scale, Size};
    use gorgon_petra::input::{InputEvent, Route, route_pointer_exit};
    use gorgon_petra::layout::{MeasureCache, MeasureKey, RowSource, SizeProposal};
    use gorgon_petra::token::TokenName;
    use gorgon_petra::tree::{
        Anchor, ClampRule, InputPolicy, Intent, Interaction, Layer, NodeKind, Phase, PropKey,
        PropVal, Props, Role, SlotChange, SlotKey, SlotValue, ViewNode,
    };
    use std::ops::Range;

    /// A 1000-line scroll whose lines arrive late, asking to show line 700.
    /// The headless window is 10000 tall, so line 700 (at 14000) is past the
    /// bottom edge and needs a scroll, and short of the clamp at the end.
    struct Lines {
        total: usize,
        request: Option<gorgon_petra::frame::ScrollRequest>,
        focus: Option<gorgon_petra::frame::FocusTarget>,
    }

    impl RowSource for Lines {
        fn rows(&mut self, _source: &str, range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            range
                .map(|i| {
                    std::sync::Arc::new(
                        ViewNode::new(NodeKind::Text, format!("line-{i}"))
                            .with_props(Props {
                                text: Some(format!("line {i}")),
                                ..Props::default()
                            })
                            .interactive(
                                Role::ListItem,
                                format!("line {i}"),
                                &[Interaction::Focus],
                            ),
                    )
                })
                .collect()
        }
    }

    impl App for Lines {
        fn view(&mut self) -> ViewNode {
            let rows = ViewNode::new(NodeKind::Collection, "rows").with_props(Props {
                total_count: Some(self.total),
                source: Some("lines".into()),
                estimated_extent: Some(20.0),
                ..Props::default()
            });
            ViewNode::new(NodeKind::Scroll, "code").child(rows)
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }

        fn scroll_request(&mut self) -> Option<gorgon_petra::frame::ScrollRequest> {
            self.request.take()
        }

        fn focus_request(&mut self) -> Option<gorgon_petra::frame::FocusTarget> {
            self.focus.take()
        }
    }

    /// A screen of distinct text rows, re-measured every frame.
    struct Labels(usize);

    impl RowSource for Labels {
        fn rows(&mut self, _source: &str, _range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            Vec::new()
        }
    }

    impl App for Labels {
        fn view(&mut self) -> ViewNode {
            (0..self.0).fold(ViewNode::new(NodeKind::Stack, "labels"), |stack, i| {
                stack.child(
                    ViewNode::new(NodeKind::Text, format!("label-{i}")).with_props(Props {
                        text: Some(format!("label number {i}")),
                        ..Props::default()
                    }),
                )
            })
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }
    }

    /// A screen that asks the shaper for more galleys than its bound must
    /// still shape each galley once, not once per frame.
    ///
    /// The GOrgOn shell hit this on 2026-11-22: 2 072 galley keys per frame
    /// against the 2 048 bound, and the frame that crossed it re-shaped 1 578
    /// galleys and took 3.5 times as long as the frame before. A plain LRU cap
    /// evicts each key just before the next frame asks for it again.
    #[test]
    fn a_screen_over_the_galley_bound_is_shaped_once_not_every_frame() {
        let (ctx, mut host) = boot(Labels(64));
        host.set_cache_capacities(MeasureCache::DEFAULT_CAPACITY, 16);
        step(&ctx, &mut host, RawInput::default());
        step(&ctx, &mut host, RawInput::default());
        let (shaped, reused) = host.shaper().stats();
        let evicted = host.shaper().evictions();
        step(&ctx, &mut host, RawInput::default());
        let (shaped_after, reused_after) = host.shaper().stats();
        assert!(
            reused_after - reused >= 64,
            "the frame must have asked for every label: {} lookups",
            reused_after - reused
        );
        assert_eq!(
            shaped_after - shaped,
            0,
            "a steady screen re-shaped {} galleys under a bound of 16",
            shaped_after - shaped
        );
        assert_eq!(
            host.shaper().evictions(),
            evicted,
            "a live galley was evicted"
        );
        assert!(host.shaper().len() >= 64, "the live set is held whole");
    }

    /// A 1000-row scroll whose rows alternate 8 and 56 tall under a 20-unit
    /// estimate, and a request the app asks for.
    struct MixedRows {
        request: Option<gorgon_petra::frame::ScrollRequest>,
    }

    impl RowSource for MixedRows {
        fn rows(&mut self, _source: &str, range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            range
                .map(|i| {
                    std::sync::Arc::new(gorgon_petra::testing::GeneratedRows::row_of_height(
                        i,
                        if i.is_multiple_of(2) { 8.0 } else { 56.0 },
                    ))
                })
                .collect()
        }
    }

    impl App for MixedRows {
        fn view(&mut self) -> ViewNode {
            let rows = ViewNode::new(NodeKind::Collection, "rows").with_props(Props {
                total_count: Some(1000),
                source: Some("mixed".into()),
                estimated_extent: Some(20.0),
                ..Props::default()
            });
            ViewNode::new(NodeKind::Scroll, "code").child(rows)
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }

        fn scroll_request(&mut self) -> Option<gorgon_petra::frame::ScrollRequest> {
            self.request.take()
        }
    }

    /// A row of a list whose rows differ in height is brought to the middle
    /// of the view: the first answer scrolls by the uniform estimate, and the
    /// host corrects it on the frames that measure the row.
    ///
    /// Row 401 of a 10 000-tall window: placed by the first frame but below
    /// the fold, and within reach. The collection's content extent is still
    /// the estimate times the row count, 20 000 here, so a row far enough
    /// down to need more range than that cannot be centred by any offset.
    ///
    /// Falsify by answering a scrolled request once (drop the correction in
    /// `reveal_pending`): moving the window by the first answer leaves row
    /// 401 thousands of units off the middle.
    #[test]
    fn a_scroll_request_lands_a_row_of_mixed_heights_on_its_measured_place() {
        use gorgon_petra::frame::{RevealAlign, ScrollRequest};
        let (ctx, mut host) = boot(MixedRows { request: None });
        step(&ctx, &mut host, RawInput::default());
        host.app_mut().request = Some(ScrollRequest::row("mixed", 401, RevealAlign::Center));
        for _ in 0..6 {
            step(&ctx, &mut host, RawInput::default());
        }
        assert!(host.pending_reveal.is_none(), "the corrections never ended");
        let frame = host.frame().expect("a frame");
        let row = frame
            .placement("/code/rows/row-401")
            .expect("the landed frame places row 401")
            .rect;
        let view = frame.scroll_content("/code").expect("placed").clip;
        let off_middle = (row.y + row.h / 2.0) - (view.y + view.h / 2.0);
        // Within one row's jump: crossing a grid line moves every row by
        // that row's measure less the estimate, at most 56 - 20 = 36 here,
        // and this middle sits in such a jump for this window. The frame
        // tests pin the exact landings; this pins that the host runs the
        // corrections against the frames they belong to.
        assert!(
            off_middle.abs() <= 36.0,
            "row 401 is {off_middle} off the middle"
        );
        assert!(
            row.y >= view.y && row.y + row.h <= view.y + view.h,
            "{row:?} out of view"
        );
    }

    /// A long scroll whose rows take no focus, so nothing pulls the offset
    /// back to a focused row, and a step the app asks for.
    struct Steps {
        by: Option<gorgon_petra::frame::ScrollBy>,
    }

    impl RowSource for Steps {
        fn rows(&mut self, _source: &str, range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            range
                .map(|i| {
                    std::sync::Arc::new(
                        ViewNode::new(NodeKind::Text, format!("line-{i}")).with_props(Props {
                            text: Some(format!("line {i}")),
                            ..Props::default()
                        }),
                    )
                })
                .collect()
        }
    }

    impl App for Steps {
        fn view(&mut self) -> ViewNode {
            let rows = ViewNode::new(NodeKind::Collection, "rows").with_props(Props {
                total_count: Some(1000),
                source: Some("lines".into()),
                estimated_extent: Some(20.0),
                ..Props::default()
            });
            ViewNode::new(NodeKind::Scroll, "code").child(rows)
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }

        fn scroll_by_request(&mut self) -> Option<gorgon_petra::frame::ScrollBy> {
            self.by.take()
        }
    }

    /// A tab-like strip wider than the window under `Buttons` overflow nav,
    /// recording every intent it hears.
    struct Strip {
        intents: Vec<FiredIntent>,
    }

    impl RowSource for Strip {
        fn rows(&mut self, _source: &str, _range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            Vec::new()
        }
    }

    impl App for Strip {
        fn view(&mut self) -> ViewNode {
            let row = ViewNode::new(NodeKind::Spacer, "tabs").with_constraints(
                gorgon_petra::tree::Constraints {
                    horizontal: gorgon_petra::tree::AxisConstraint {
                        // Wider than the headless window (10000).
                        min: Some(30000.0),
                        max: Some(30000.0),
                        priority: 0,
                    },
                    vertical: gorgon_petra::tree::AxisConstraint {
                        min: Some(40.0),
                        max: Some(40.0),
                        priority: 0,
                    },
                },
            );
            ViewNode::new(NodeKind::Scroll, "strip")
                .with_props(Props {
                    axis: Some(gorgon_petra::geom::Axis::Horizontal),
                    indicators: Some(gorgon_petra::tree::ScrollIndicators::Buttons),
                    ..Props::default()
                })
                .child(row)
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn intent(&mut self, fired: &FiredIntent) {
            self.intents.push(fired.clone());
        }

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }
    }

    /// A press and release on an overflow button moves its scroll by a page
    /// and the application never hears it; the back button then shows.
    ///
    /// Falsify by dropping the `nav_step` branch in `Host::pass`: the offset
    /// stays at 0 and the application hears an `Activate`.
    #[test]
    fn an_overflow_button_press_scrolls_its_strip_and_is_not_an_app_intent() {
        let (ctx, mut host) = boot(Strip {
            intents: Vec::new(),
        });
        step(&ctx, &mut host, RawInput::default());
        let forward = host
            .frame()
            .expect("frame")
            .placements
            .iter()
            .find(|p| p.id == "/strip/scroll-forward")
            .expect("the strip overflows, so it shows its forward button")
            .rect;
        let at = egui::Pos2::new(forward.x + forward.w / 2.0, forward.y + forward.h / 2.0);
        let mut moved = RawInput::default();
        moved.events.push(Event::PointerMoved(at));
        step(&ctx, &mut host, moved);
        step(&ctx, &mut host, press_at(at));
        let mut release = RawInput::default();
        release.events.push(Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::default(),
        });
        step(&ctx, &mut host, release);
        step(&ctx, &mut host, RawInput::default());
        let offset = host
            .state()
            .scroll_offsets
            .get("/strip")
            .copied()
            .unwrap_or(0.0);
        let port = host
            .frame()
            .expect("frame")
            .placement("/strip")
            .expect("strip")
            .rect
            .w;
        assert_eq!(
            offset,
            port - forward.w,
            "one page: the port less the button"
        );
        assert!(host.app().intents.is_empty(), "{:?}", host.app().intents);
        assert!(
            host.frame()
                .expect("frame")
                .placements
                .iter()
                .any(|p| p.id == "/strip/scroll-back")
        );
    }

    /// An application that asks for a zoom factor.
    struct Zoom {
        want: Option<f32>,
        pointer: Option<gorgon_petra::input::PointerIcon>,
    }

    impl RowSource for Zoom {
        fn rows(&mut self, _source: &str, _range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            Vec::new()
        }
    }

    impl App for Zoom {
        fn view(&mut self) -> ViewNode {
            ViewNode::new(NodeKind::Text, "label").with_props(Props {
                text: Some("zoom".into()),
                ..Props::default()
            })
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }

        fn zoom_request(&mut self) -> Option<f32> {
            self.want
        }

        fn pointer_icon(&self) -> Option<gorgon_petra::input::PointerIcon> {
            self.pointer
        }
    }

    /// The application's pointer picture reaches the window on every pass it
    /// names one, and the arrow comes back on the pass it names none.
    ///
    /// Falsify by dropping the `set_cursor_icon` call in `Host::pass`: the
    /// window's output stays on the arrow.
    #[test]
    fn a_pointer_icon_reaches_the_window_each_pass_it_is_named() {
        use gorgon_petra::input::PointerIcon;
        let (ctx, mut host) = boot(Zoom {
            want: None,
            pointer: None,
        });
        let shown = |host: &mut Host<Zoom>| {
            let out = ctx.run_ui(RawInput::default(), |_| host.pass(&ctx));
            out.platform_output.cursor_icon
        };
        assert_eq!(shown(&mut host), egui::CursorIcon::Default);
        assert_eq!(host.pointer_icon(), PointerIcon::Default);
        host.app_mut().pointer = Some(PointerIcon::PointingHand);
        assert_eq!(shown(&mut host), egui::CursorIcon::PointingHand);
        assert_eq!(
            shown(&mut host),
            egui::CursorIcon::PointingHand,
            "named again on the next pass, so it stays"
        );
        assert_eq!(host.pointer_icon(), PointerIcon::PointingHand);
        host.app_mut().pointer = None;
        assert_eq!(shown(&mut host), egui::CursorIcon::Default);
        assert_eq!(host.pointer_icon(), PointerIcon::Default);
    }

    /// A zoom request reaches the context, and the next pass petrifies at the
    /// scale it makes. An answer that is not finite and positive is ignored.
    ///
    /// Falsify by dropping the `set_zoom_factor` call in `Host::pass`: the
    /// frame stays at scale 1.
    #[test]
    fn a_zoom_request_sets_the_zoom_factor_and_the_next_frame_is_at_that_scale() {
        let (ctx, mut host) = boot(Zoom {
            want: None,
            pointer: None,
        });
        step(&ctx, &mut host, RawInput::default());
        let base = host.frame().expect("frame").viewport.scale.factor();
        host.app_mut().want = Some(1.5);
        step(&ctx, &mut host, RawInput::default());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(ctx.zoom_factor(), 1.5);
        assert_eq!(
            host.frame().expect("frame").viewport.scale.factor(),
            base * 1.5,
            "the frame is petrified at the zoomed scale"
        );
        for bad in [f32::NAN, 0.0, -2.0, f32::INFINITY] {
            host.app_mut().want = Some(bad);
            step(&ctx, &mut host, RawInput::default());
            assert_eq!(ctx.zoom_factor(), 1.5, "{bad} is ignored");
        }
        host.app_mut().want = None;
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(ctx.zoom_factor(), 1.5, "no answer leaves the zoom");
    }

    /// An application over a long scroll that records every event it hears
    /// and the route each took.
    #[derive(Default)]
    struct Hears {
        heard: Vec<(InputEvent, Route)>,
    }

    impl RowSource for Hears {
        fn rows(&mut self, source: &str, range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            Steps { by: None }.rows(source, range)
        }
    }

    impl App for Hears {
        fn view(&mut self) -> ViewNode {
            Steps { by: None }
                .view()
                .interactive(Role::Scroll, "code", &[Interaction::Scroll])
        }

        fn handle(&mut self, event: &InputEvent, route: &Route, _: Option<&PetrifiedFrame>) {
            self.heard.push((event.clone(), route.clone()));
        }

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }
    }

    /// Ctrl+wheel over a scroll reaches the application as one window-level
    /// zoom, and the scroll under the pointer does not move. The same wheel
    /// with no modifier still scrolls. The side buttons reach the
    /// application unrouted, and neither presses nor captures anything.
    /// egui's own Ctrl+Plus no longer zooms the window behind the
    /// application's back.
    ///
    /// Falsify by deleting the `modifiers.command` arm in
    /// `EventTranslator::translate_one`: the Ctrl+wheel becomes a scroll and
    /// the offset moves.
    #[test]
    fn ctrl_wheel_is_a_zoom_the_side_buttons_are_window_level_and_ctrl_plus_zooms_nothing() {
        use gorgon_petra::input::PointerButton;
        let (ctx, mut host) = boot(Hears::default());
        step(&ctx, &mut host, RawInput::default());
        let at = egui::Pos2::new(40.0, 40.0);
        let wheel = |modifiers: Modifiers| {
            let mut raw = RawInput::default();
            raw.events.push(Event::PointerMoved(at));
            raw.events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -3.0),
                phase: egui::TouchPhase::Move,
                modifiers,
            });
            raw
        };
        let offset = |host: &Host<Hears>| {
            host.state()
                .scroll_offsets
                .get("/code")
                .copied()
                .unwrap_or(0.0)
        };
        step(&ctx, &mut host, wheel(Modifiers::COMMAND));
        assert_eq!(offset(&host), 0.0, "Ctrl+wheel scrolled the view");
        let zooms: Vec<_> = host
            .app()
            .heard
            .iter()
            .filter_map(|(event, route)| match event {
                InputEvent::Zoom { pos, factor } => Some((*pos, *factor, route.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(zooms.len(), 1, "{:?}", host.app().heard);
        let (pos, factor, route) = &zooms[0];
        assert_eq!(*pos, Point::new(at.x, at.y));
        assert!(*factor < 1.0, "the wheel towards the operator zooms out");
        assert!(matches!(route, Route::Unrouted { .. }), "{route:?}");
        step(&ctx, &mut host, wheel(Modifiers::NONE));
        assert!(offset(&host) > 0.0, "a plain wheel still scrolls");

        host.app_mut().heard.clear();
        for button in [egui::PointerButton::Extra1, egui::PointerButton::Extra2] {
            for pressed in [true, false] {
                let mut raw = RawInput::default();
                raw.events.push(Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
                step(&ctx, &mut host, raw);
                assert!(host.pointer().capture().is_none(), "{button:?} captured");
                assert!(host.pointer().pressed().is_none(), "{button:?} pressed");
            }
        }
        let presses: Vec<_> = host
            .app()
            .heard
            .iter()
            .filter_map(|(event, route)| match event {
                InputEvent::PointerPressed { button, .. } => Some((*button, route.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            presses.iter().map(|(b, _)| *b).collect::<Vec<_>>(),
            [PointerButton::Back, PointerButton::Forward]
        );
        assert!(
            presses
                .iter()
                .all(|(_, route)| matches!(route, Route::Unrouted { .. })),
            "{presses:?}"
        );

        let before = ctx.zoom_factor();
        let mut raw = RawInput::default();
        raw.events.push(Event::ModifiersChanged(Modifiers::COMMAND));
        raw.events.push(Event::Key {
            key: egui::Key::Equals,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        });
        step(&ctx, &mut host, raw);
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(ctx.zoom_factor(), before, "egui zoomed the window itself");
    }

    /// A step moves the scroll through the wheel's clamp: down moves the
    /// offset by the step, up past the top stays at 0, and a step aimed at a
    /// node the frame does not place moves nothing.
    ///
    /// Falsify by dropping the `scroll_by_pending` call in `Host::pass`: the
    /// offset never moves.
    #[test]
    fn a_scroll_by_request_steps_the_scroll_and_clamps_like_the_wheel() {
        use gorgon_petra::frame::ScrollBy;
        let (ctx, mut host) = boot(Steps { by: None });
        let offset = |host: &Host<Steps>| {
            host.state()
                .scroll_offsets
                .get("/code")
                .copied()
                .unwrap_or(0.0)
        };
        host.app_mut().by = Some(ScrollBy::node("/code", 0.0, 60.0));
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(offset(&host), 60.0);
        host.app_mut().by = Some(ScrollBy::node("/code/rows", 0.0, -100.0));
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(offset(&host), 0.0, "clamped at the top");
        host.app_mut().by = Some(ScrollBy::node("/code", 0.0, 40.0));
        step(&ctx, &mut host, RawInput::default());
        host.app_mut().by = Some(ScrollBy::node("/nowhere", 0.0, 60.0));
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(offset(&host), 40.0, "no scroll there, nothing moves");
    }

    /// A focus request for a row off screen waits; paired with a scroll
    /// request that brings the row on, it lands on the frame that places it.
    ///
    /// Falsify by dropping the `land_app_focus_on` call after the frame is
    /// placed: the row is placed only by this pass's own frame, so the focus
    /// never lands.
    #[test]
    fn a_focus_request_lands_once_its_row_is_placed() {
        use gorgon_petra::frame::{FocusTarget, RevealAlign, ScrollRequest};
        let (ctx, mut host) = boot(Lines {
            total: 1000,
            request: None,
            focus: None,
        });
        step(&ctx, &mut host, RawInput::default());
        host.app_mut().focus = Some(FocusTarget::Row {
            source: "lines".into(),
            key: "line-700".into(),
        });
        host.app_mut().request = Some(ScrollRequest::row("lines", 700, RevealAlign::Center));
        for _ in 0..3 {
            step(&ctx, &mut host, RawInput::default());
        }
        assert_eq!(host.focus().current(), Some("/code/rows/line-700"));
    }

    /// A focus request for a row just under the fold, with the scroll that
    /// shows it, lands although the old focus is a row the scroll moves off
    /// screen. The target is placed (overscan) but not visible, so it cannot
    /// take focus until the scroll lands; the old focus, off screen after
    /// the scroll, must not scroll itself back first.
    ///
    /// Falsify by dropping `pending_app_focus` from `focus_in_flight`: the
    /// stationary-focus reconciliation scrolls line 0 back into view every
    /// pass, the target never shows, and focus stays on line 0.
    #[test]
    fn a_focus_request_below_the_fold_wins_over_the_old_focus() {
        use gorgon_petra::frame::{FocusTarget, RevealAlign, ScrollRequest};
        let (ctx, mut host) = boot(Lines {
            total: 1000,
            request: None,
            focus: None,
        });
        step(&ctx, &mut host, RawInput::default());
        host.app_mut().focus = Some(FocusTarget::Row {
            source: "lines".into(),
            key: "line-0".into(),
        });
        for _ in 0..2 {
            step(&ctx, &mut host, RawInput::default());
        }
        assert_eq!(host.focus().current(), Some("/code/rows/line-0"));
        let view = host
            .frame()
            .and_then(|f| f.scroll_content("/code"))
            .map(|c| c.clip.h)
            .expect("the scroll is placed");
        // The first row wholly under the fold.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let below = (view / 20.0).ceil() as usize + 1;
        let key = format!("line-{below}");
        host.app_mut().focus = Some(FocusTarget::Row {
            source: "lines".into(),
            key: key.clone(),
        });
        host.app_mut().request = Some(ScrollRequest::row("lines", below, RevealAlign::Nearest));
        for _ in 0..4 {
            step(&ctx, &mut host, RawInput::default());
        }
        assert_eq!(
            host.focus().current(),
            Some(format!("/code/rows/{key}").as_str())
        );
    }

    /// An application asks once, before its lines exist. The request waits
    /// through frames that place no rows, and the first frame that places
    /// them writes the offset that centres line 700.
    ///
    /// Falsify by dropping the `reveal_pending` call after `place_frame`: the
    /// request asked before the rows existed is never answered.
    #[test]
    fn a_scroll_request_waits_for_its_rows_and_then_centres_them() {
        use gorgon_petra::frame::{RevealAlign, ScrollRequest};
        let (ctx, mut host) = boot(Lines {
            total: 0,
            request: None,
            focus: None,
        });
        host.app_mut().request = Some(ScrollRequest::row("lines", 700, RevealAlign::Center));
        step(&ctx, &mut host, RawInput::default());
        assert!(
            !host.state().scroll_offsets.contains_key("/code"),
            "no rows yet, so nothing to scroll to"
        );
        host.app_mut().total = 1000;
        step(&ctx, &mut host, RawInput::default());
        let offset = *host
            .state()
            .scroll_offsets
            .get("/code")
            .expect("the frame that placed the rows answers the request");
        let view = host
            .frame()
            .and_then(|f| f.scroll_content("/code"))
            .map(|c| c.clip.h)
            .expect("the scroll is placed");
        assert_eq!(offset, 700.0 * 20.0 + 10.0 - view / 2.0);
        // Answered once: another pass leaves a wheel-written offset alone.
        host.state_mut().scroll_offsets.insert("/code".into(), 0.0);
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(host.state().scroll_offsets.get("/code"), Some(&0.0));
    }

    #[derive(Default)]
    struct Demo {
        seen: Vec<(String, String)>,
        dismissed: Vec<String>,
        bad_tree: bool,
        /// Bind the application's own spacing token on the root, the way an
        /// application with a design system of its own does.
        gutter: bool,
        modal: bool,
        menu: bool,
        /// Whether the fixture's menu declares `Props::takes_focus`, the way
        /// `gorgon_petra::component::menu` does.
        menu_takes_focus: bool,
        hide_run: bool,
        /// How many times [`App::view`] ran. A caret in flight must not
        /// increment this on every vsync.
        view_calls: usize,
        /// Text this app wants copied on its next pass.
        copy: Option<String>,
        /// A deadline this app names, relative to the clock it was ticked
        /// with: `Some(2.0)` means "wake me two seconds from now".
        wake_in: Option<f64>,
        /// The clock the last pass handed this app.
        now: f64,
        /// Paths this app has been handed, dropped or picked, in order.
        dropped: Vec<std::path::PathBuf>,
        /// Replace the whole tree with a single `custom` node named
        /// `"gauge"`, for the measurement-registry tests. Kept as a
        /// short-circuit at the top of `view` rather than woven into the
        /// panel tree below, so every existing test's tree is untouched.
        custom: bool,
        /// Mount a real `component::checkbox` in the tree, so the intent
        /// tests drive the shipped control rather than a fixture that
        /// declares whatever the test wishes it declared.
        checkbox: bool,
        /// Mount a real `component::slider`, for the Adjust-value fill.
        slider: bool,
        /// The filter declares `focus_quiet_on_press`, as a list row does.
        quiet_filter: bool,
        /// The filter holds a raw claim, as an editor's code view does.
        raw_filter: bool,
        /// Bind `label`'s text to `title` and its `disabled` to `flag` — one
        /// layout property and one paint property on one node, so the two
        /// dirty classes are separable (task R-2). Nothing else in the tree
        /// binds, so the sibling subtree is the untouched baseline.
        bound_pair: bool,
        /// Every behaviour the host has reported firing, in order.
        intents: Vec<FiredIntent>,
        /// What [`App::view_is_stale`] answers until the next view clears it.
        stale: bool,
        /// The tree the last [`App::view`] built, so `take_changes` can say
        /// whether anything moved since.
        last_tree: Option<ViewNode>,
        /// Answer [`ChangeSet::All`] on every pass, the way an application
        /// that cannot name the nodes it moved does.
        always_all: bool,
        /// What [`App::focus_vanished`] answers: the node that replaced the
        /// one that went.
        successor: Option<String>,
        /// Every node [`App::focus_vanished`] was told about, in order.
        vanished: Vec<String>,
        /// Every focus [`App::focus_changed`] reported, in order.
        focus_seen: Vec<Option<String>>,
    }

    /// A focusable, clickable, hoverable text button — a `Role::Button` node
    /// declaring exactly what a real one does: `Click`, `Focus` and `Hover`,
    /// never `Key`. `Hover` matters as much as the other two: a node that
    /// does not declare it is not a hit-test candidate for hover, so the
    /// engine never lights it.
    fn button(key: &str, label: &str) -> ViewNode {
        ViewNode::new(NodeKind::Text, key)
            .with_props(Props {
                text: Some(label.to_owned()),
                ..Props::default()
            })
            .interactive(
                Role::Button,
                label.to_owned(),
                &[Interaction::Focus, Interaction::Click, Interaction::Hover],
            )
    }

    impl RowSource for Demo {
        fn rows(&mut self, _source: &str, _range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            Vec::new()
        }
    }

    impl App for Demo {
        fn tick(&mut self, now: f64) {
            self.now = now;
        }

        fn focus_vanished(
            &mut self,
            vanished: &str,
            _frame: &PetrifiedFrame,
        ) -> Option<gorgon_petra::frame::FocusTarget> {
            self.vanished.push(vanished.to_owned());
            self.successor
                .clone()
                .map(gorgon_petra::frame::FocusTarget::Node)
        }

        fn focus_changed(&mut self, focused: Option<&str>) {
            self.focus_seen.push(focused.map(str::to_owned));
        }

        fn intent(&mut self, fired: &FiredIntent) {
            self.intents.push(fired.clone());
        }

        fn wake_at(&mut self) -> Option<f64> {
            self.wake_in.map(|delay| self.now + delay)
        }

        fn clipboard_request(&mut self) -> Option<String> {
            self.copy.take()
        }

        fn files_dropped(&mut self, paths: &[std::path::PathBuf]) {
            self.dropped.extend_from_slice(paths);
        }

        fn view_is_stale(&self) -> bool {
            self.stale
        }

        fn handle(&mut self, event: &InputEvent, route: &Route, _frame: Option<&PetrifiedFrame>) {
            let kind = match event {
                InputEvent::Key { key, .. } => format!("key:{key:?}"),
                InputEvent::Text(_) => "text".to_owned(),
                _ => "other".to_owned(),
            };
            let where_ = match route {
                Route::Pointer { node } | Route::Keyboard { node } | Route::Raw { node } => {
                    node.clone()
                }
                // This fixture drives `deliver_input`, which routes through
                // `PointerState::route` → `route_with_surfaces`, never
                // `route_with_reserved` — so `Reserved` cannot arrive here.
                // Recorded rather than silently folded into `Unrouted` so a
                // future caller that does start producing it is forced to
                // decide what this fixture should say.
                Route::Reserved { chord, .. } => format!("reserved: {chord}"),
                Route::Unrouted { reason } => format!("unrouted: {reason}"),
            };
            self.seen.push((kind, where_));
        }

        fn dismissed(&mut self, ids: &[String]) {
            self.dismissed.extend(ids.iter().cloned());
        }

        fn view(&mut self) -> ViewNode {
            self.view_calls += 1;
            self.stale = false;
            let tree = self.tree();
            self.last_tree = Some(tree.clone());
            tree
        }
        // `take_changes` follows `view` in this impl, but `tree` is an
        // inherent method below so the change set can compare against it
        // without counting a view.
        fn take_changes(&mut self) -> ChangeSet {
            // The fixture does not track which nodes moved. It answers `All`
            // when the tree it would build differs from the last one, which
            // is what every test that mutates a field relies on, and `None`
            // when nothing moved, which is what a reused caret flight needs.
            if !self.always_all && self.last_tree.as_ref() == Some(&self.tree()) {
                ChangeSet::None
            } else {
                ChangeSet::All
            }
        }
    }

    impl Demo {
        fn tree(&self) -> ViewNode {
            if self.bad_tree {
                // Two children with one key: a tree-acceptance violation.
                return ViewNode::new(NodeKind::Stack, "root")
                    .child(ViewNode::new(NodeKind::Text, "dup"))
                    .child(ViewNode::new(NodeKind::Text, "dup"));
            }
            if self.custom {
                return ViewNode::new(NodeKind::Stack, "root").child(
                    ViewNode::new(NodeKind::Custom, "gauge").with_props(Props {
                        custom_kind: Some("gauge".to_owned()),
                        custom_key: Some("gauge:7".to_owned()),
                        ..Props::default()
                    }),
                );
            }
            if self.checkbox {
                return ViewNode::new(NodeKind::Stack, "root").child(
                    gorgon_petra::component::checkbox("auto", "Auto-reload", false),
                );
            }
            if self.slider {
                return ViewNode::new(NodeKind::Stack, "root")
                    .child(gorgon_petra::component::slider("vol", "Volume", 0.4));
            }
            if self.bound_pair {
                let mut label = ViewNode::new(NodeKind::Text, "label");
                label
                    .bound
                    .set(PropKey::Text, PropVal::Bind(SlotKey::new("title")));
                label
                    .bound
                    .set(PropKey::Disabled, PropVal::Bind(SlotKey::new("flag")));
                return ViewNode::new(NodeKind::Stack, "root")
                    .child(label)
                    .child(ViewNode::new(NodeKind::Text, "other"));
            }
            let mut panel = Props::default();
            panel
                .tokens
                .insert("background".into(), TokenName::new("surface.base").unwrap());
            if self.gutter {
                panel.spacing = Some(TokenName::new("spacing.app-gutter").unwrap());
            }
            let mut root = ViewNode::new(NodeKind::Stack, "root")
                .with_props(panel)
                .child(ViewNode::new(NodeKind::Text, "title").with_props(Props {
                    text: Some("Fibers".into()),
                    ..Props::default()
                }))
                .child({
                    let filter = ViewNode::new(NodeKind::Input, "filter")
                        .with_props(Props {
                            placeholder: Some("Filter".into()),
                            ..Props::default()
                        })
                        .interactive(
                            Role::TextInput,
                            "Filter fibers",
                            &[Interaction::Focus, Interaction::Key, Interaction::TextEdit],
                        );
                    let filter = if self.raw_filter {
                        filter.with_raw_claim()
                    } else {
                        filter
                    };
                    if self.quiet_filter {
                        filter.with_focus_quiet_on_press()
                    } else {
                        filter
                    }
                })
                .child(if self.hide_run {
                    ViewNode::new(NodeKind::Spacer, "gap")
                } else {
                    button("run", "Run")
                })
                .child(if self.modal {
                    ViewNode::new(NodeKind::Surface, "modal")
                        .with_props(Props {
                            layer: Some(Layer::Modal),
                            anchor: Some(Anchor::Viewport),
                            clamp: Some(ClampRule::Shrink),
                            input_policy: Some(InputPolicy::Block),
                            ..Props::default()
                        })
                        .child(button("yes", "Yes"))
                        .child(button("no", "No"))
                } else {
                    ViewNode::new(NodeKind::Spacer, "no-modal")
                });
            // Appended only when open, unlike `modal`'s placeholder spacer:
            // the menu is the last child, so its absence shifts nothing, and
            // every test written before it must keep seeing the same tree.
            if self.menu {
                root = root.child(
                    ViewNode::new(NodeKind::Surface, "menu")
                        .with_props(Props {
                            layer: Some(Layer::Popup),
                            anchor: Some(Anchor::Viewport),
                            clamp: Some(ClampRule::Shrink),
                            input_policy: Some(InputPolicy::DismissOutside),
                            takes_focus: self.menu_takes_focus.then_some(true),
                            ..Props::default()
                        })
                        .child(button("open", "Open")),
                );
            }
            root
        }
    }

    /// One primary press at `pos`, the way egui reports a click.
    fn press_at(pos: egui::Pos2) -> RawInput {
        let mut input = RawInput::default();
        input.events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::default(),
        });
        input
    }

    /// The placed rectangle of the one placement whose canonical id ends with
    /// `suffix`, and a point outside it.
    ///
    /// Derived from the frame rather than written as a constant, so the test
    /// keeps meaning "outside" when the layout moves the surface.
    fn placed_and_outside(host: &Host<Demo>, suffix: &str) -> (Rect, egui::Pos2) {
        let rect = host
            .frame()
            .expect("a frame")
            .placements
            .iter()
            .find(|p| p.id.ends_with(suffix))
            .unwrap_or_else(|| panic!("no placement id ends with {suffix}"))
            .rect;
        let outside = egui::Pos2::new(rect.x + rect.w + 20.0, rect.y + rect.h + 20.0);
        assert!(
            !rect.contains(Point::new(outside.x, outside.y)),
            "the fixture's 'outside' point is inside {rect:?}"
        );
        (rect, outside)
    }

    /// `InputPolicy::Block` reaching the host: a press outside an open modal
    /// never gets to the page behind it.
    ///
    /// A file dropped on the window reaches the application on the same pass.
    ///
    /// `Host::pass` reads `RawInput::dropped_files` itself rather than
    /// letting the `eframe` layer do it, and this is why: raw input is
    /// drivable with no window, so the seam has a test. The `eframe` hook is
    /// not.
    #[test]
    fn a_dropped_file_reaches_the_application_on_the_pass_that_took_it() {
        let (ctx, mut host) = boot(Demo::default());
        assert!(host.app().dropped.is_empty(), "nothing was dropped yet");

        let input = RawInput {
            dropped_files: vec![
                std::sync::Arc::new(Dropped("/tmp/first.ndjson".into())),
                std::sync::Arc::new(Dropped("/tmp/second.yaml".into())),
            ],
            ..RawInput::default()
        };
        step(&ctx, &mut host, input);

        assert_eq!(
            host.app().dropped,
            vec![
                std::path::PathBuf::from("/tmp/first.ndjson"),
                std::path::PathBuf::from("/tmp/second.yaml"),
            ],
            "the window's drop did not reach the application, or lost its order"
        );
    }

    /// Files chosen in a dialog arrive by the same door a drop arrives by,
    /// and the dialog slot frees for the next request.
    ///
    /// What is driven here is the drain, which is the half that reaches the
    /// application. The spawn above it opens a real portal window and no
    /// check in this workspace may do that, so it stays unverified — see
    /// [`Host::seat_picked_dialog`].
    #[test]
    fn a_finished_dialog_delivers_its_files_and_frees_the_slot() {
        let (ctx, mut host) = boot(Demo::default());

        host.seat_picked_dialog(vec![std::path::PathBuf::from("/tmp/picked.ndjson")]);
        step(&ctx, &mut host, RawInput::default());

        assert_eq!(
            host.app().dropped,
            vec![std::path::PathBuf::from("/tmp/picked.ndjson")],
            "the dialog's answer never reached the application"
        );
        assert!(
            host.picking.is_none(),
            "the answered dialog still holds the slot, so no second dialog \
             could ever open"
        );
    }

    /// A path a dropped file carries, with no bytes behind it.
    ///
    /// `egui`'s trait wants a reader too; nothing on this seam reads one,
    /// because Petra hands the application paths and lets it open what it
    /// likes. Saying so out loud beats returning an empty buffer that a
    /// caller would read as an empty file.
    #[derive(Debug)]
    struct Dropped(std::path::PathBuf);

    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("a dropped path carries no bytes across this seam".to_owned())
        }
    }

    /// The z-order walk alone would have delivered this press to whatever it
    /// hit, because a modal is not obliged to cover the screen. Swallowing it
    /// is the whole difference between a modal and a floating panel.
    #[test]
    fn a_press_outside_an_open_modal_is_swallowed() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().modal = true;
        step(&ctx, &mut host, RawInput::default());
        let (_, outside) = placed_and_outside(&host, "/modal");

        host.app_mut().seen.clear();
        step(&ctx, &mut host, press_at(outside));

        assert_eq!(
            host.app().seen,
            vec![(
                "other".to_owned(),
                "unrouted: outside every currently-open Block surface's bounds".to_owned()
            )],
            "the press must reach the application as an explicit drop, not vanish"
        );
        assert!(
            host.app().dismissed.is_empty(),
            "a Block surface asks for no dismissal"
        );
    }

    /// `InputPolicy::DismissOutside` reaching the host: the application is
    /// told which surface to close, and the press still routes.
    #[test]
    fn a_press_outside_a_dismiss_surface_is_reported_and_still_routes() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().menu = true;
        step(&ctx, &mut host, RawInput::default());
        let (_, outside) = placed_and_outside(&host, "/menu");

        host.app_mut().seen.clear();
        step(&ctx, &mut host, press_at(outside));

        let dismissed = &host.app().dismissed;
        assert_eq!(dismissed.len(), 1, "{dismissed:?}");
        assert!(dismissed[0].ends_with("/menu"), "{dismissed:?}");
        assert!(
            !host
                .app()
                .seen
                .iter()
                .any(|(_, w)| w == "unrouted: outside every currently-open Block surface's bounds"),
            "DismissOutside places no swallow boundary: {:?}",
            host.app().seen
        );
    }

    /// `Props::takes_focus` reaching the host: focus moves onto the first
    /// focusable node inside the overlay when it appears, and back to
    /// whatever held focus at that moment when it goes away.
    ///
    /// Carbon's `Menu` is what asks for this
    /// (`@carbon/react/lib/components/Menu/Menu.js`: `handleOpen` stores
    /// `document.activeElement`, an effect seats item 0, `handleClose` calls
    /// `returnFocus`), and `gorgon_petra::component::menu` is the one
    /// constructor that declares it. Driven here on the fixture rather than
    /// on the gallery so the rule is pinned where it lives.
    ///
    /// Note the extra pass after each toggle: the seat happens after the
    /// frame is petrified, the same "seat it after petrify" shape
    /// `enter_open_modal` has, so the ring lands one frame later.
    #[test]
    fn a_focus_taking_overlay_seats_focus_inside_itself_and_hands_it_back() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().menu_takes_focus = true;
        step(&ctx, &mut host, RawInput::default());
        host.focus_mut()
            .focus("/root/run")
            .expect("run is focusable");
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(host.focus().current(), Some("/root/run"));

        host.app_mut().menu = true;
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.focus().current(),
            Some("/root/menu/open"),
            "the overlay opened and focus stayed outside it"
        );

        host.app_mut().menu = false;
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.focus().current(),
            Some("/root/run"),
            "the overlay closed and focus did not go back to its opener"
        );
    }

    /// The same overlay, without the declaration: focus is left where it is.
    ///
    /// This is what keeps the rule off Carbon's Dropdown, Combo box and Date
    /// picker, which all open an anchored list and all keep focus on the
    /// control that opened it. A host rule keyed on `Role::Overlay` or on
    /// `InputPolicy::DismissOutside` would move focus in every one of them,
    /// and this fixture's menu is exactly that shape.
    #[test]
    fn an_overlay_that_does_not_declare_takes_focus_leaves_focus_alone() {
        let (ctx, mut host) = boot(Demo::default());
        host.focus_mut()
            .focus("/root/run")
            .expect("run is focusable");
        step(&ctx, &mut host, RawInput::default());

        host.app_mut().menu = true;
        step(&ctx, &mut host, RawInput::default());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.focus().current(),
            Some("/root/run"),
            "an overlay that never claimed focus took it anyway"
        );
    }

    /// The seat happens **once**, on the frame the overlay appears.
    ///
    /// `enter_open_modal` gets idempotence free — "focus is already inside
    /// some blocking scope" is a test it can repeat every frame — but a menu
    /// declares no scope, so the rule is a frame-to-frame diff instead. If
    /// that diff were dropped, Tab out of an open menu would be undone by the
    /// very next pass and the menu would be a focus trap nothing could leave.
    #[test]
    fn a_focus_taking_overlay_does_not_drag_focus_back_every_frame() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().menu_takes_focus = true;
        host.app_mut().menu = true;
        step(&ctx, &mut host, RawInput::default());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(host.focus().current(), Some("/root/menu/open"));

        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        let after_tab = host.focus().current().map(str::to_owned);
        assert_ne!(
            after_tab.as_deref(),
            Some("/root/menu/open"),
            "Tab did not leave the open overlay at all"
        );
        step(&ctx, &mut host, RawInput::default());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.focus().current(),
            after_tab.as_deref(),
            "an idle pass dragged focus back into the overlay"
        );
    }

    /// Focus goes back to the opener only when it was still **inside** the
    /// overlay that closed.
    ///
    /// A press on some other control closes the menu and seats focus on that
    /// control in the same pass (`seat_pointer_focus` runs before petrify).
    /// Handing focus back to the trigger there would yank it off the thing
    /// the operator just pressed.
    #[test]
    fn closing_a_focus_taking_overlay_leaves_focus_where_a_press_put_it() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().menu_takes_focus = true;
        host.app_mut().menu = true;
        step(&ctx, &mut host, RawInput::default());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(host.focus().current(), Some("/root/menu/open"));

        let filter = host
            .frame()
            .expect("a frame")
            .placements
            .iter()
            .find(|p| p.id == "/root/filter")
            .expect("the fixture's text field is placed")
            .rect;
        host.app_mut().menu = false;
        step(
            &ctx,
            &mut host,
            press_at(egui::Pos2::new(
                filter.x + filter.w / 2.0,
                filter.y + filter.h / 2.0,
            )),
        );
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.focus().current(),
            Some("/root/filter"),
            "the close handed focus back over the press that caused it"
        );
    }

    /// The other half of the contract, so the test above cannot pass by
    /// reporting every press: inside the surface, nothing is dismissed.
    #[test]
    fn a_press_inside_a_dismiss_surface_dismisses_nothing() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().menu = true;
        step(&ctx, &mut host, RawInput::default());
        let (rect, _) = placed_and_outside(&host, "/menu");
        let inside = egui::Pos2::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);

        step(&ctx, &mut host, press_at(inside));

        assert!(
            host.app().dismissed.is_empty(),
            "{:?}",
            host.app().dismissed
        );
    }

    /// The glyph atlas's coverage curve is a projection of the published
    /// theme's `text.coverage-curve` token — **not** of `ThemeMode`, and it
    /// has to move when the token does, whether or not the mode moves with
    /// it.
    ///
    /// Two defects this guards, one after the other:
    ///
    /// * Nothing in this workspace used to write `Visuals::text_options` at
    ///   all, so the atlas was always built from `Visuals::default()` —
    ///   `Visuals::dark()` — including under `light()`.
    /// * The fix that followed (`86de1a6`) wrote the curve keyed on
    ///   `ThemeMode` instead — `Off` for light, `TwoCoverageMinusCoverageSq`
    ///   for dark — which was itself harmful: it pinned light mode at
    ///   `n = 1`, the identity, the setting *most* exposed to the
    ///   per-character weight variance this text pipeline port exists to
    ///   close, not the least. Both shipped themes now assign
    ///   `text.coverage-curve` the identical value (`passes: 1.25` since the
    ///   operator's 2026-11-23 choice), so a curve that still moved with the
    ///   mode alone would be the same hardcode with an extra layer of
    ///   indirection.
    ///
    /// Both of egui's own per-theme styles are read, not just the active one,
    /// because [`crate::text_rendering::bind_text_options`] writes both on purpose: an application
    /// that calls `Context::set_theme` must not thereby get a stale curve.
    #[test]
    fn the_glyph_coverage_curve_follows_the_theme_mode() {
        use egui::epaint::FontColorTransferFunction;
        use gorgon_petra::token::value::CoverageValue;
        use gorgon_petra::token::{Presenter, Theme, TokenValue, dark, light, standard_vocabulary};

        fn bound(ctx: &Context) -> [FontColorTransferFunction; 2] {
            [egui::Theme::Dark, egui::Theme::Light].map(|theme| {
                ctx.style_of(theme)
                    .visuals
                    .text_options
                    .color_transfer_function
            })
        }

        /// `base` with its `text.coverage-curve` overridden — the only way
        /// this test can observe the binder reading the *token* rather than
        /// `ThemeMode`, now that both shipped themes assign the token the
        /// same value.
        fn with_coverage(base: Theme, passes: f32, snap: bool) -> Theme {
            let mode = base.mode();
            let mut values = base.values().clone();
            values.insert(
                TokenName::new("text.coverage-curve")
                    .expect("\"text.coverage-curve\" is a well-formed token name"),
                TokenValue::Coverage(CoverageValue { passes, snap }),
            );
            Theme::build(mode, &standard_vocabulary(), values).expect(
                "overriding an already-declared token's value at its declared \
                 kind keeps the theme complete",
            )
        }

        let (ctx, mut host) = construct_with(Demo::default(), Presenter::new(light()));
        // light's own text.coverage-curve is passes: 1.25 -- raw coverage in
        // the atlas, the half pass added at paint time (`coverage_plan`).
        // Not Off "because it is light mode": see below.
        assert_eq!(
            bound(&ctx),
            [FontColorTransferFunction::Off; 2],
            "light's shipped text.coverage-curve (passes: 1.25) must bind, in \
             both of egui's styles, before the first pass rather than after it"
        );

        host.presenter().publish(dark());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            bound(&ctx),
            [FontColorTransferFunction::Off; 2],
            "dark ships the identical text.coverage-curve as light, so the \
             curve must stay identical across the swap — this is the proof \
             the binder reads the token and not ThemeMode: a mode-keyed \
             binding (the superseded `86de1a6` hardcode) would have flipped \
             light alone to Off"
        );

        // Now move the token itself, on the theme this host is already
        // publishing dark() as: the curve must follow the *value*, not stay
        // pinned at whatever a shipped theme happens to assign today.
        host.presenter().publish(with_coverage(dark(), 2.0, false));
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            bound(&ctx),
            [FontColorTransferFunction::TwoCoverageMinusCoverageSq; 2],
            "publishing a theme whose text.coverage-curve moved to \
             passes: 2.0 must move the curve with it; a stale curve is the \
             defect both predecessor tests exist for"
        );

        host.presenter().publish(with_coverage(dark(), 0.5, false));
        step(&ctx, &mut host, RawInput::default());
        assert!(
            bound(&ctx)
                .iter()
                .all(|curve| matches!(curve, FontColorTransferFunction::Gamma(g) if *g > 1.0)),
            "passes: 0.5 thins edges through a gamma curve: {:?}",
            bound(&ctx)
        );

        host.presenter().publish(light());
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            bound(&ctx),
            [FontColorTransferFunction::Off; 2],
            "and back to light's own passes: 1.25, so this asserts a binding \
             rather than a one-way latch"
        );
    }

    /// `coverage_plan` at every row the contract table names (`SPEC.md`
    /// §6.3): `bind_text_options` and `crate::paint`'s repeat loop derive
    /// both halves from this one function, so a wrong row here is a wrong
    /// picture on screen from both directions at once.
    #[test]
    fn the_coverage_curve_mapping_matches_every_contract_row() {
        use egui::epaint::FontColorTransferFunction;
        use gorgon_petra::token::value::CoverageValue;

        let cases = [
            (1.0_f32, FontColorTransferFunction::Off, 1_u8),
            (
                2.0,
                FontColorTransferFunction::TwoCoverageMinusCoverageSq,
                1,
            ),
            (3.0, FontColorTransferFunction::Off, 3),
            (
                4.0,
                FontColorTransferFunction::TwoCoverageMinusCoverageSq,
                2,
            ),
        ];
        for (passes, curve, repeats) in cases {
            let plan = coverage_plan(CoverageValue {
                passes,
                snap: false,
            });
            assert_eq!(plan.curve, curve, "passes={passes}: {plan:?}");
            assert_eq!(plan.repeats, repeats, "passes={passes}: {plan:?}");
            assert_eq!(plan.fraction, 0.0, "passes={passes}: {plan:?}");
        }
    }

    /// The trap `SPEC.md` §6.4 names by name: `2c - c² ≡ 1 - (1-c)²`, so
    /// `TwoCoverageMinusCoverageSq` *is* two-pass compositing, and the atlas
    /// curve and the paint count MULTIPLY (`effective_n = n_atlas · repeats`).
    /// `TwoCov` at three paints would be `n = 6`; no legal `passes` in
    /// `[1.0, 4.0]` maps to it, and this pins that for every value the
    /// mapping actually has to answer for, not only the four table rows.
    #[test]
    fn two_cov_at_three_paints_would_be_n_six_and_no_row_produces_it() {
        use egui::epaint::FontColorTransferFunction;
        use gorgon_petra::token::value::CoverageValue;

        for tenths in 10..=40 {
            let passes = tenths as f32 / 10.0;
            let plan = coverage_plan(CoverageValue {
                passes,
                snap: false,
            });
            assert!(
                !(plan.curve == FontColorTransferFunction::TwoCoverageMinusCoverageSq
                    && plan.repeats == 3),
                "passes={passes}: TwoCov at 3 paints is n=6, not a legal row: {plan:?}"
            );
        }

        // The specific pair the gate names: passes=4.0 must be TwoCov at
        // *two* paints (n=4), never TwoCov at three (n=6, wrong) and never
        // Off at four (n=4, correct but one paint more than it needs).
        let four = coverage_plan(CoverageValue {
            passes: 4.0,
            snap: false,
        });
        assert_eq!(
            four.curve,
            FontColorTransferFunction::TwoCoverageMinusCoverageSq,
            "{four:?}"
        );
        assert_eq!(four.repeats, 2, "{four:?}");
    }

    /// `CoverageValue::snap` is deliberately inverted at this binder:
    /// `snap: true` means `subpixel_binning: false`. Both sides are `bool`,
    /// so the compiler cannot catch a polarity flip here — only a test that
    /// asserts the actual direction can.
    #[test]
    fn snap_reaches_subpixel_binning_inverted() {
        use gorgon_petra::token::value::CoverageValue;
        use gorgon_petra::token::{Presenter, Theme, TokenValue, dark, light, standard_vocabulary};

        fn bound_binning(ctx: &Context) -> [bool; 2] {
            [egui::Theme::Dark, egui::Theme::Light]
                .map(|theme| ctx.style_of(theme).visuals.text_options.subpixel_binning)
        }

        fn with_snap(base: Theme, snap: bool) -> Theme {
            let mode = base.mode();
            let mut values = base.values().clone();
            values.insert(
                TokenName::new("text.coverage-curve")
                    .expect("\"text.coverage-curve\" is a well-formed token name"),
                TokenValue::Coverage(CoverageValue { passes: 3.0, snap }),
            );
            Theme::build(mode, &standard_vocabulary(), values)
                .expect("overriding snap alone keeps the theme complete")
        }

        let (ctx, mut host) =
            construct_with(Demo::default(), Presenter::new(with_snap(light(), false)));
        assert_eq!(
            bound_binning(&ctx),
            [true; 2],
            "snap: false must leave subpixel_binning ON (keep sub-pixel \
             precision) -- epaint's own default"
        );

        host.presenter().publish(with_snap(dark(), true));
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            bound_binning(&ctx),
            [false; 2],
            "snap: true must turn subpixel_binning OFF -- the inversion \
             CoverageValue::snap documents. A binder that wired this straight \
             through (snap -> subpixel_binning with no inversion) would leave \
             this true, and the compiler would not have caught it: both sides \
             are bool"
        );
    }

    /// A theme swap must leave the registry and the theme naming the same
    /// tokens, and must carry the type ramp with it.
    ///
    /// The registry's vocabulary and the shaper's typography map are both
    /// projections of the published theme, and both used to be taken once,
    /// in `Host::new`. `Presenter::publish` takes `&self` and tells nobody,
    /// so after a swap the registry went on accepting a tree that named a
    /// token the new theme does not define — and `tree::props::resolve_*`,
    /// which is *total* by contract C6 and therefore panics rather than
    /// carrying a fallback branch, brought the window down mid-frame.
    ///
    /// Both halves are checked through one swap: the application's own
    /// `spacing.app-gutter` leaves the registry with the theme that defined
    /// it, and `typography.heading` takes the new theme's size.
    #[test]
    fn a_theme_swap_rebinds_the_registry_and_the_type_ramp() {
        use gorgon_petra::token::{
            DesignToken, Presenter, Theme, ThemeMode, TokenKind, TokenValue, TypographyFamily,
            TypographyValue, TypographyWeight, dark, light, standard_vocabulary,
        };

        let gutter = TokenName::new("spacing.app-gutter").unwrap();
        let heading = TokenName::new("typography.heading").unwrap();

        // The application's design system: the shipped ramp plus one name of
        // its own. A complete, legal theme.
        let mut vocabulary = standard_vocabulary();
        vocabulary.declare(DesignToken::new(gutter.clone(), TokenKind::Spacing));
        let mut values = light().values().clone();
        values.insert(gutter.clone(), TokenValue::Spacing(20.0));
        let app_theme =
            Theme::build(ThemeMode::Light, &vocabulary, values).expect("a complete app theme");

        // What the operator switches to: the shipped vocabulary, which does
        // not declare the gutter, and a heading a third larger.
        let mut values = dark().values().clone();
        values.insert(
            heading.clone(),
            // The two trailing fields arrived with the Carbon type ramp on
            // 2026-08-25 and are at their defaults here: this fixture is about
            // the *size* a theme swap installs, and tracking and face class
            // would be two more variables in a test that is not measuring
            // either.
            TokenValue::Typography(TypographyValue {
                size: 33.0,
                line_height: 44.0,
                weight: TypographyWeight::Bold,
                letter_spacing: 0.0,
                family: TypographyFamily::Sans,
            }),
        );
        let other_theme = Theme::build(ThemeMode::Dark, &standard_vocabulary(), values)
            .expect("a complete shipped theme");

        let demo = Demo {
            gutter: true,
            ..Demo::default()
        };
        let (ctx, mut host) = boot_with(demo, Presenter::new(app_theme));
        assert!(
            host.registry_mut().vocabulary().contains(&gutter),
            "the host must seed its registry from the theme it was built with"
        );
        assert!(
            host.frame()
                .expect("a frame")
                .placements
                .iter()
                .any(|p| p.id.ends_with("/root")),
            "the application's own tree must be accepted before the swap"
        );
        assert!(host.report().expect("a report").is_complete());
        assert_eq!(
            host.shaper()
                .typography()
                .style(heading.as_str())
                .expect("the app theme's ramp is bound")
                .font
                .size,
            20.0
        );

        host.presenter().publish(other_theme);

        // The pass that must not panic.
        step(&ctx, &mut host, RawInput::default());

        assert!(
            !host.registry_mut().vocabulary().contains(&gutter),
            "a name the new theme does not define must leave the registry \
             with the old theme; keeping it means a tree naming it is still \
             accepted and the frame that resolves it panics"
        );
        let ids: Vec<&str> = host
            .frame()
            .expect("a frame")
            .placements
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert!(
            ids.iter().any(|id| id.contains("petra-tree-refused")),
            "the tree must be refused against the new vocabulary and the \
             violation painted, not resolved against a stale one: {ids:?}"
        );
        assert!(
            host.report().expect("a report").is_complete(),
            "{:?}",
            host.report()
        );
        assert_eq!(
            host.shaper()
                .typography()
                .style(heading.as_str())
                .expect("the new theme's ramp is bound")
                .font
                .size,
            33.0,
            "the shaper's typography is the same projection of the same \
             theme as the registry's vocabulary, and follows the same swap"
        );
    }

    /// A name declared through [`Host::declare_token`] survives a theme
    /// swap; the registry's own vocabulary is rebuilt from the theme, so a
    /// name declared straight into it does not.
    #[test]
    fn an_application_declaration_survives_a_theme_swap() {
        use gorgon_petra::token::{DesignToken, Presenter, TokenKind, dark, light};

        let ours = TokenName::new("spacing.app-gutter").unwrap();
        let theirs = TokenName::new("spacing.written-into-the-registry").unwrap();

        let (ctx, mut host) = construct_with(Demo::default(), Presenter::new(light()));
        host.declare_token(DesignToken::new(ours.clone(), TokenKind::Spacing));
        host.registry_mut()
            .vocabulary_mut()
            .declare(DesignToken::new(theirs.clone(), TokenKind::Spacing));
        assert!(host.registry_mut().vocabulary().contains(&ours));
        assert!(host.registry_mut().vocabulary().contains(&theirs));

        host.presenter().publish(dark());
        step(&ctx, &mut host, RawInput::default());

        assert!(
            host.registry_mut().vocabulary().contains(&ours),
            "declare_token is the declaration the host keeps and re-applies"
        );
        assert!(
            !host.registry_mut().vocabulary().contains(&theirs),
            "and registry_mut().vocabulary_mut() is documented as the one \
             that does not survive, so the doc must stay true"
        );
    }

    /// An application deadline reaches the window as a timed repaint.
    ///
    /// A picture that is a function of the clock but is **not moving** had no
    /// way to ask for a frame. Catalog row 6's copy feedback is the first:
    /// it says `"Copied!"` for two seconds and then stops, and Petra paints
    /// nothing at idle (SC-002), so without this the word would sit on the
    /// screen until the operator's next input — which on a window nobody is
    /// touching is forever.
    ///
    /// Read where the request actually leaves, `ViewportOutput::repaint_delay`.
    /// An assertion that `App::wake_at` was *called* would pass with the host
    /// wiring missing, which is the state every seam in this file shipped in
    /// at least once.
    #[test]
    fn an_application_deadline_reaches_the_window_as_a_timed_repaint() {
        use std::time::Duration;
        let (ctx, mut host) = construct(Demo::default());
        // The first pass seats focus and asks for one more to paint the ring
        // it just moved, so idle is measured after that has settled.
        let mut idle = Duration::ZERO;
        for _ in 0..4 {
            idle = step(&ctx, &mut host, RawInput::default());
        }
        assert!(
            idle > Duration::from_secs(60),
            "a window with nothing to do asked for a frame in {idle:?}"
        );

        host.app_mut().wake_in = Some(2.0);
        let armed = step(&ctx, &mut host, RawInput::default());
        assert!(
            armed > Duration::from_secs_f64(1.9) && armed <= Duration::from_secs_f64(2.0),
            "a two-second deadline armed a repaint in {armed:?}"
        );

        // Not a time at all: ignored, not passed on. `from_secs_f64` panics
        // on a NaN and a panic in the frame pump takes the window down.
        host.app_mut().wake_in = Some(f64::NAN);
        assert!(
            step(&ctx, &mut host, RawInput::default()) > Duration::from_secs(60),
            "a NaN deadline must be dropped, not armed"
        );

        // An application that stops asking lets the window sleep again, which
        // is the half of SC-002 this seam could have broken.
        host.app_mut().wake_in = None;
        let back = step(&ctx, &mut host, RawInput::default());
        assert!(
            back > Duration::from_secs(60),
            "the window never went back to idle: {back:?}"
        );

        // Already gone: the next frame the pump can give, rather than a panic
        // inside `Duration::from_secs_f64` on a negative. Last, because an
        // immediate request is the one egui carries into the following pass.
        host.app_mut().wake_in = Some(-5.0);
        assert_eq!(
            step(&ctx, &mut host, RawInput::default()),
            Duration::ZERO,
            "an overdue deadline asks for the next frame"
        );
    }

    #[test]
    fn one_pass_produces_a_frame_that_paints_completely() {
        let (_, host) = boot(Demo::default());

        let frame = host.frame().expect("a frame");
        assert_eq!(frame.seq, 1);
        assert_eq!(frame.placements.len(), 5);
        let report = host.report().expect("a report");
        assert!(report.is_complete(), "{report:?}");
        assert_eq!(
            report.texts, 3,
            "the title, the field's placeholder, and the button"
        );
        assert!(report.unresolved_tokens.is_empty(), "{report:?}");
    }

    /// A measurer registered on [`Host::measurers_mut`] is consulted by real
    /// layout, end to end: the placed rect for the `custom` node is exactly
    /// the size the measurer answered, not [`Size::ZERO`] and not the
    /// viewport it was offered.
    #[test]
    fn a_registered_measurer_sizes_the_placement_it_measured() {
        let (ctx, mut host) = construct(Demo::default());
        host.app_mut().custom = true;
        host.registry_mut().register_custom_kind("gauge");
        // The answer depends on the node's `custom_key`, so the placed rect
        // below proves the key reached the measurer.
        host.measurers_mut()
            .register("gauge", |asked: &CustomMeasureCtx<'_>| {
                if asked.key == Some("gauge:7") {
                    Size::new(42.0, 24.0)
                } else {
                    Size::new(1.0, 1.0)
                }
            });
        let painted = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
        let seen = std::rc::Rc::clone(&painted);
        // A painter too, only so `paint_and_bake_scene`'s completeness check
        // (`PaintReport::is_complete`) does not fail this pass over an
        // unrelated gap: an unpainted `custom` node is `silent` regardless
        // of how it measured. The assertion this test cares about is the
        // placed rect below, not paint completeness.
        host.painters_mut().register("gauge", move |_painter, ctx| {
            *seen.borrow_mut() = ctx.key.map(str::to_owned);
            true
        });
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            painted.borrow().as_deref(),
            Some("gauge:7"),
            "the painter reads which instance it draws"
        );

        let frame = host.frame().expect("a frame");
        let placement = frame
            .placements
            .iter()
            .find(|p| p.id == "/root/gauge")
            .expect("the gauge placement");
        assert_eq!(
            placement.rect,
            Rect::new(0.0, 0.0, 42.0, 24.0),
            "the measurer's answer, not the viewport it was offered"
        );
    }

    /// The host is what reaches the clipboard, because the application has
    /// no `Context`.
    ///
    /// Catalog row 6's Copy button dropped every press and looked exactly
    /// like a working one. `egui::Context::copy_text` was always there; the
    /// missing part was a channel to it. This asserts the whole channel, not
    /// the half the application owns: the string has to come out the far side
    /// as an `OutputCommand::CopyText`.
    #[test]
    fn a_string_the_application_asks_to_copy_reaches_egui_as_a_copy_command() {
        let ctx = Context::default();
        let mut host = Host::new(&ctx, Demo::default(), default_presenter());
        host.app_mut().copy = Some("pcargo test -p gorgon-petra --lib".to_owned());

        let out = ctx.run_ui(RawInput::default(), |_| host.pass(&ctx));
        let copied: Vec<&String> = out
            .platform_output
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            copied.as_slice(),
            [&"pcargo test -p gorgon-petra --lib".to_owned()],
            "the host must hand the application's string to egui, {:?}",
            out.platform_output.commands
        );
        out.drop_without_applying_deltas();

        // Taken, not read: a second pass with nothing newly asked for must
        // not copy the same string again.
        let again = ctx.run_ui(RawInput::default(), |_| host.pass(&ctx));
        assert!(
            !again
                .platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(_))),
            "a pass that asked for nothing must copy nothing"
        );
        again.drop_without_applying_deltas();
    }

    #[test]
    fn frame_sequence_numbers_advance_and_never_repeat() {
        let (ctx, mut host) = construct(Demo::default());
        let seqs: Vec<u64> = (0..3)
            .map(|_| {
                step(&ctx, &mut host, RawInput::default());
                host.frame().unwrap().seq
            })
            .collect();
        assert_eq!(seqs, [1, 2, 3]);
    }

    /// Step until the host stops asking for another frame, and answer how
    /// many passes that took. Panics rather than looping forever, because an
    /// unbounded stream of repaints is exactly what the zero-idle contract
    /// forbids and what this helper exists to catch.
    /// Mark the host as past the operator's first input, so a test about
    /// the figure's flight or the press rule starts where those rules
    /// apply. [`focus_seated_before_any_input_draws_no_figure`] holds the
    /// start-up rule itself.
    fn wake(host: &mut Host<Demo>) {
        host.keyed = true;
    }

    /// Focus the engine seats at start-up draws no figure until the
    /// operator's first input; the node still holds focus, and the first key
    /// shows the figure on it.
    #[test]
    fn focus_seated_before_any_input_draws_no_figure() {
        let (ctx, mut host) = construct(Demo::default());
        settle(&ctx, &mut host, 4);
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
        assert_eq!(
            host.report().expect("a report").focus_rings,
            0,
            "nobody chose the start-up focus"
        );
        step(&ctx, &mut host, key_press(Key::F20, Modifiers::NONE));
        settle(&ctx, &mut host, 4);
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
        assert_eq!(host.report().expect("a report").focus_rings, 1);
    }

    /// Two buttons; the first can leave the tree, and the app can ask for
    /// focus by key.
    struct Pair {
        first: bool,
        request: Option<gorgon_petra::frame::FocusTarget>,
    }

    impl RowSource for Pair {
        fn rows(&mut self, _source: &str, _range: Range<usize>) -> Vec<std::sync::Arc<ViewNode>> {
            Vec::new()
        }
    }

    impl App for Pair {
        fn view(&mut self) -> ViewNode {
            let mut root = ViewNode::new(NodeKind::Stack, "root");
            if self.first {
                root = root.child(button("a", "A"));
            }
            root.child(button("b", "B")).child(button("c", "C"))
        }

        fn handle(&mut self, _: &InputEvent, _: &Route, _: Option<&PetrifiedFrame>) {}

        fn take_changes(&mut self) -> ChangeSet {
            ChangeSet::All
        }

        fn focus_request(&mut self) -> Option<gorgon_petra::frame::FocusTarget> {
            self.request.take()
        }
    }

    /// Focus nobody chose by key draws no figure: after a press, the
    /// vanished-focus successor and an application's request both land
    /// quietly, and the next key shows the figure where focus is. After a
    /// key, the successor shows it at once, because the move follows that
    /// key.
    #[test]
    fn an_unchosen_focus_move_after_a_press_stays_quiet_until_a_key() {
        let rings = |host: &Host<Pair>| host.report().expect("a report").focus_rings;
        let settle_pair = |ctx: &Context, host: &mut Host<Pair>| {
            for _ in 0..6 {
                if !step(ctx, host, RawInput::default()).is_zero() {
                    return;
                }
            }
        };
        let (ctx, mut host) = construct(Pair {
            first: true,
            request: None,
        });
        settle_pair(&ctx, &mut host);
        step(&ctx, &mut host, key_press(Key::F20, Modifiers::NONE));
        settle_pair(&ctx, &mut host);
        assert_eq!(host.state().focused.as_deref(), Some("/root/a"));
        assert_eq!(rings(&host), 1, "a key shows the figure");

        // A press on empty ground: the last input is a press.
        step(&ctx, &mut host, press_at(egui::pos2(900.0, 900.0)));
        settle_pair(&ctx, &mut host);
        host.app_mut().first = false;
        settle_pair(&ctx, &mut host);
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/b"),
            "the successor holds focus"
        );
        assert_eq!(rings(&host), 0, "nobody chose the successor");
        step(&ctx, &mut host, key_press(Key::F20, Modifiers::NONE));
        settle_pair(&ctx, &mut host);
        assert_eq!(rings(&host), 1, "the next key shows it");

        // An application's request after a press is quiet too.
        step(&ctx, &mut host, press_at(egui::pos2(900.0, 900.0)));
        settle_pair(&ctx, &mut host);
        host.app_mut().request = Some(gorgon_petra::frame::FocusTarget::Key("c".into()));
        settle_pair(&ctx, &mut host);
        assert_eq!(host.state().focused.as_deref(), Some("/root/c"));
        assert_eq!(rings(&host), 0, "nobody chose the requested focus");

        // After a key, the successor follows that key and shows the figure.
        step(&ctx, &mut host, key_press(Key::F20, Modifiers::NONE));
        settle_pair(&ctx, &mut host);
        host.app_mut().first = true;
        settle_pair(&ctx, &mut host);
        host.app_mut().request = Some(gorgon_petra::frame::FocusTarget::Key("a".into()));
        settle_pair(&ctx, &mut host);
        assert_eq!(host.state().focused.as_deref(), Some("/root/a"));
        assert_eq!(
            rings(&host),
            1,
            "a request that follows a key shows the figure"
        );
        host.app_mut().first = false;
        settle_pair(&ctx, &mut host);
        assert_eq!(host.state().focused.as_deref(), Some("/root/b"));
        assert_eq!(
            rings(&host),
            1,
            "a successor that follows a key shows the figure"
        );
    }

    fn settle(ctx: &Context, host: &mut Host<Demo>, bound: usize) -> usize {
        for pass in 1..=bound {
            if !step(ctx, host, RawInput::default()).is_zero() {
                return pass;
            }
        }
        panic!("the host asked for {bound} frames in a row without settling");
    }

    /// The zero-idle contract on this side: with nothing moving, the host stops
    /// asking for frames.
    ///
    /// It takes three passes rather than one, and both extra passes are
    /// bounded and explained: the first pass seats focus *after* petrify (the
    /// focus tree needs that frame's placements), so it asks for the frame
    /// that will actually show the ring, and egui reports one further pass at
    /// zero delay after an immediate request before it settles. What the
    /// contract forbids is a host that never stops, which is what `settle`'s
    /// bound catches.
    #[test]
    fn an_idle_pass_requests_no_repaint() {
        let (ctx, mut host) = construct(Demo::default());
        let passes = settle(&ctx, &mut host, 4);
        assert!(passes <= 3, "the host took {passes} passes to go idle");
        let delay = step(&ctx, &mut host, RawInput::default());
        assert!(
            !delay.is_zero(),
            "an idle host asked egui to come back immediately (delay {delay:?})"
        );
        assert!(host.frame().unwrap().transitions.is_settled());
    }

    /// Events on the very first pass have no frame to hit-test against. They
    /// must be reported as unrouted, not silently dropped.
    #[test]
    fn the_first_passs_events_are_reported_unrouted_not_swallowed() {
        let (ctx, mut host) = construct(Demo::default());
        let mut input = RawInput::default();
        input.events.push(Event::Text("a".into()));
        step(&ctx, &mut host, input);
        let seen = &host.app().seen;
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(seen[0].0, "text");
        assert!(seen[0].1.starts_with("unrouted:"), "{seen:?}");
    }

    /// One key press, as the platform reports it.
    fn key_press(key: Key, modifiers: Modifiers) -> RawInput {
        let mut input = RawInput::default();
        input.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        input
    }

    /// Once a frame exists, a keystroke routes to the focused node through the
    /// real router — the same path a driver's synthetic key will take.
    #[test]
    fn a_keystroke_routes_to_the_focused_node() {
        let (ctx, mut host) = boot(Demo::default());
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));

        step(&ctx, &mut host, key_press(Key::A, Modifiers::NONE));

        let seen = &host.app().seen;
        assert!(
            seen.iter()
                .any(|(k, w)| k.starts_with("key:") && w == "/root/filter"),
            "{seen:?}"
        );
    }

    /// FR-025, the half that decides whether a window is operable at all:
    /// pressing Tab moves focus, and Shift+Tab moves it back. This is the test
    /// that fails when the host holds no focus tree — `state().focused` then
    /// stays `None` for every frame and every key press lands nowhere.
    #[test]
    fn tab_walks_focus_forward_and_shift_tab_walks_it_back() {
        let (ctx, mut host) = boot(Demo::default());
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/filter"),
            "the first focusable in visual order is seated by the first frame"
        );

        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/run"),
            "Tab moves to the next focusable in visual order"
        );

        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::SHIFT));
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/filter"),
            "Shift+Tab moves back"
        );
    }

    /// Spec 006 FR-013: focus inside a raw claim keeps Tab and Shift+Tab as
    /// keys. They reach the application on the claimant instead of moving
    /// focus, so an editor can indent.
    #[test]
    fn a_raw_claim_keeps_tab_as_a_key() {
        let (ctx, mut host) = boot(Demo {
            raw_filter: true,
            ..Demo::default()
        });
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::SHIFT));
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/filter"),
            "Tab did not traverse out of the claim"
        );
        let tabs = host
            .app()
            .seen
            .iter()
            .filter(|(k, w)| k == "key:Tab" && w == "/root/filter")
            .count();
        assert_eq!(
            tabs,
            2,
            "both presses reached the claimant: {:?}",
            host.app().seen
        );
    }

    /// A deferred Tab target that exists but never becomes visible is retried
    /// while a transition runs, and dropped at [`super::PENDING_FOCUS_PASSES`]
    /// so a target that never arrives cannot hold the host in a repaint loop.
    #[test]
    fn a_deferred_target_that_never_lands_is_dropped_at_the_bound() {
        let (ctx, mut host) = boot(Demo::default());
        let frame = host.frame().expect("a frame").clone();
        let target = frame
            .placements
            .iter()
            .find(|p| p.kind == NodeKind::Stack && !host.focus().order().contains(&p.id))
            .expect("a placed node that is not focusable")
            .id
            .clone();
        host.pending_focus = Some(target.clone());
        for pass in 1..super::PENDING_FOCUS_PASSES {
            let target = host.pending_focus.take().expect("still pending");
            host.land_pending_focus(&ctx, &frame, target, true);
            assert!(
                host.pending_focus.is_some(),
                "dropped early, on retry {pass}"
            );
        }
        let last = host.pending_focus.take().expect("still pending");
        host.land_pending_focus(&ctx, &frame, last, true);
        assert!(
            host.pending_focus.is_none(),
            "kept past {} passes",
            super::PENDING_FOCUS_PASSES
        );
        assert_eq!(host.pending_focus_passes, 0);

        // A settled frame drops it at once: nothing is moving.
        host.land_pending_focus(&ctx, &frame, target, false);
        assert!(host.pending_focus.is_none());
    }

    /// FR-025's other half. Tab *reaches* the button; Enter has to *work* it.
    /// A button declares `Click` and `Focus` and never `Key`, so this is the
    /// case that used to route nowhere.
    #[test]
    fn enter_works_the_focused_button_the_way_a_click_would() {
        let (ctx, mut host) = boot(Demo::default());
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));

        step(&ctx, &mut host, key_press(Key::Enter, Modifiers::NONE));
        let seen = &host.app().seen;
        assert!(
            seen.iter()
                .any(|(k, w)| k == "key:Enter" && w == "/root/run"),
            "Enter did not land on the focused button: {seen:?}"
        );
    }

    /// Home traverses only when the focused node has no use for it. A text
    /// field declares `Key`, so it keeps its own Home; a button does not, so
    /// Home jumps to the first focusable.
    #[test]
    fn home_traverses_only_when_the_focused_node_cannot_use_it() {
        let (ctx, mut host) = boot(Demo::default());
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));

        step(&ctx, &mut host, key_press(Key::Home, Modifiers::NONE));
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/filter"),
            "Home was stolen from a node that declares Key"
        );
        assert!(
            host.app()
                .seen
                .iter()
                .any(|(k, w)| k == "key:Home" && w == "/root/filter"),
            "{:?}",
            host.app().seen
        );

        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        step(&ctx, &mut host, key_press(Key::Home, Modifiers::NONE));
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/filter"),
            "Home on a button must move focus to the first focusable"
        );
        assert!(
            !host
                .app()
                .seen
                .iter()
                .any(|(k, w)| k == "key:Home" && w == "/root/run"),
            "a consumed traversal key was also delivered: {:?}",
            host.app().seen
        );
    }

    /// The vanished-focus rule, through the host rather than in isolation:
    /// the application stops emitting the focused node, and focus lands on a
    /// node that is really in the new frame.
    #[test]
    fn focus_survives_the_focused_node_leaving_the_tree() {
        let (ctx, mut host) = boot(Demo::default());
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        let _ = passes_to_settle(&ctx, &mut host);

        host.app_mut().hide_run = true;
        step(&ctx, &mut host, RawInput::default());

        let focused = host.state().focused.clone().expect("focus went nowhere");
        assert_eq!(focused, "/root/filter");
        assert!(
            host.frame().unwrap().placement(&focused).is_some(),
            "focus points at a node that is not in the frame"
        );
    }

    /// The application names the node that replaced the vanished one, and
    /// focus lands there on the same pass. The rule's pick (`/root/filter`)
    /// never reaches `focus_changed`. Falsify by dropping the
    /// `focus_vanished` answer from `reconcile_focus`: focus lands on the
    /// filter.
    #[test]
    fn the_app_names_the_successor_of_a_vanished_focus() {
        let (ctx, mut host) = boot(Demo::default());
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        let _ = passes_to_settle(&ctx, &mut host);

        // The run button goes and the menu's Open comes in its place, in a
        // popup that takes no focus of its own.
        host.app_mut().hide_run = true;
        host.app_mut().menu = true;
        host.app_mut().successor = Some("/root/menu/open".to_owned());
        host.app_mut().focus_seen.clear();
        step(&ctx, &mut host, RawInput::default());

        assert_eq!(host.app().vanished, ["/root/run"]);
        assert_eq!(host.state().focused.as_deref(), Some("/root/menu/open"));
        assert_eq!(
            host.app().focus_seen,
            [Some("/root/menu/open".to_owned())],
            "the vanished-focus rule's pick reached the application"
        );
    }

    /// An answer the frame does not place keeps the rule's pick.
    #[test]
    fn a_successor_the_frame_does_not_place_keeps_the_rule() {
        let (ctx, mut host) = boot(Demo::default());
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        let _ = passes_to_settle(&ctx, &mut host);

        host.app_mut().hide_run = true;
        host.app_mut().successor = Some("/root/nowhere".to_owned());
        step(&ctx, &mut host, RawInput::default());

        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
    }

    /// A blocking surface takes focus when it opens, keeps Tab inside itself
    /// while it is open, and gives focus back to the page when it closes.
    /// This is the whole overlay-scope path: `surface_scopes` of the same tree
    /// that produced the placements, folded into the focus tree.
    #[test]
    fn a_blocking_surface_takes_focus_traps_tab_and_gives_it_back() {
        let (ctx, mut host) = boot(Demo::default());
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));

        host.app_mut().modal = true;
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/modal/yes"),
            "an open modal left focus on the page behind it"
        );
        assert_eq!(host.focus().active_scope(), Some("/root/modal"));

        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/modal/no"));
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/modal/yes"),
            "Tab escaped the modal instead of wrapping inside it"
        );
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::SHIFT));
        assert_eq!(host.state().focused.as_deref(), Some("/root/modal/no"));
        let _ = passes_to_settle(&ctx, &mut host);

        host.app_mut().modal = false;
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.state().focused.as_deref(),
            Some("/root/run"),
            "focus did not come back out of a closed modal"
        );
        assert_eq!(host.focus().active_scope(), None);
    }

    /// A screen reader must hear the frame the host just painted, through the
    /// host's own pass — not through a projection some other caller remembers
    /// to run.
    ///
    /// This is the assertion the crate doc's claim rests on, and it is written
    /// against the configuration where the wiring can fail: `enable_accesskit`
    /// on, so `egui::Context::end_pass` writes its own one-node
    /// `Role::Window` tree. Asserting `is_some()` would pass on that tree.
    /// The assertion is therefore on a Petra node, by id and by label.
    #[test]
    fn a_host_pass_publishes_the_painted_frame_to_accesskit() {
        let ctx = headless();
        ctx.enable_accesskit();
        let mut host = Host::new(&ctx, Demo::default(), default_presenter());

        let mut out = ctx.run_ui(RawInput::default(), |_| host.pass(&ctx));
        // `epaint` asserts on drop that a texture delta was handled; this test
        // reads `platform_output` only, so the delta is cleared rather than
        // silently dropped.
        out.textures_delta.clear();

        let update = out
            .platform_output
            .accesskit_update
            .expect("accesskit is enabled, so end_pass always writes something");
        let wanted = egui::Id::new("/root/run").accesskit_id();
        let (_, node) = update
            .nodes
            .iter()
            .find(|(id, _)| *id == wanted)
            .unwrap_or_else(|| {
                panic!(
                    "the host published no node for /root/run — {} node(s) on \
                     the output, which is egui's own tree and not Petra's",
                    update.nodes.len()
                )
            });
        assert_eq!(node.label(), Some("Run"));
    }

    /// A press on a node that declares `focus_quiet_on_press` draws no
    /// focus indicator, and the next key draws it again. A press on any
    /// other node keeps its figure, which is the Carbon picture a pressed
    /// field shows. Focus itself moves the same way in both.
    #[test]
    fn a_press_quiets_the_focus_indicator_only_where_the_node_asks() {
        for quiet in [false, true] {
            let (ctx, mut host) = construct(Demo {
                quiet_filter: quiet,
                ..Demo::default()
            });
            wake(&mut host);
            settle(&ctx, &mut host, 4);
            assert_eq!(host.report().expect("a report").focus_rings, 1);

            let filter = host
                .frame()
                .expect("a frame")
                .placements
                .iter()
                .find(|p| p.id == "/root/filter")
                .expect("the filter is placed")
                .rect;
            let centre = egui::pos2(filter.x + filter.w / 2.0, filter.y + filter.h / 2.0);
            step(&ctx, &mut host, press_at(centre));
            settle(&ctx, &mut host, 24);
            assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
            assert_eq!(
                host.report().unwrap().focus_rings,
                usize::from(!quiet),
                "quiet={quiet}: after a press"
            );

            step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
            settle(&ctx, &mut host, 24);
            assert!(host.state().focused.is_some());
            assert_eq!(
                host.report().unwrap().focus_rings,
                1,
                "quiet={quiet}: a key moved focus and the indicator stayed hidden"
            );
        }
    }

    /// The frame the host paints must show where focus is. The ring is drawn
    /// from `PlacementSemantics::focused`, which is projected at petrify from
    /// `LayoutState::focused` — so this is the end-to-end check that the host's
    /// focus tree, the engine's projection, and the painter's ring are one
    /// chain and not three unconnected pieces.
    #[test]
    fn the_frame_the_host_paints_shows_where_focus_is() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);
        // The first pass seats focus after petrify, so its own frame is
        // ringless; the repaint it asks for is what produces the one below.
        settle(&ctx, &mut host, 4);

        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
        let frame = host.frame().expect("a frame");
        let ringed: Vec<&str> = frame
            .placements
            .iter()
            .filter(|p| p.semantics.focused)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ringed, ["/root/filter"], "the frame marks no focused node");
        assert_eq!(
            host.report().expect("a report").focus_rings,
            1,
            "the focused node reached the painter without a ring"
        );

        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        let moved: Vec<&str> = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .filter(|p| p.semantics.focused)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(
            moved,
            ["/root/run"],
            "Tab moved focus but the ring stayed behind — a traversal move is \
             published before petrify precisely so this pass shows it"
        );
    }

    /// The underline interpolates, then the host goes idle. A caret that kept
    /// requesting frames after landing would break SC-002.
    #[test]
    fn tab_does_not_leave_the_caret_running() {
        let (ctx, mut host) = construct(Demo::default());
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        let n = passes_to_settle(&ctx, &mut host);
        assert!(n <= 32, "the caret was still flying after {n} quiet passes");
        assert!(!host.caret().is_moving());
        let dest = settled_caret_bar(&host);
        let landed = host.caret().rect().expect("visible once settled");
        assert!(
            (landed.min.x - dest.min.x).abs() < 0.5
                && (landed.min.y - dest.min.y).abs() < 0.5
                && (landed.width() - dest.width()).abs() < 0.5,
            "settled caret {landed:?} must match the focused bar {dest:?}"
        );
    }

    /// Reduced motion is a snap, not a short flight.
    #[test]
    fn reduced_motion_snaps_the_caret_on_tab() {
        let (ctx, mut host) = construct(Demo::default());
        settle(&ctx, &mut host, 4);
        host.set_reduced_motion(true);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        assert!(!host.caret().is_moving());
        let dest = settled_caret_bar(&host);
        assert_eq!(host.caret().rect(), Some(dest));
    }

    /// An application that says its view is stale gets one view in the middle
    /// of a hop, and the hop goes back to reusing the picture after it.
    #[test]
    fn a_stale_view_is_rebuilt_during_a_flight_once() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert!(host.caret().is_moving(), "Tab must start a hop");
        let before = host.app().view_calls;
        host.app_mut().stale = true;
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.app().view_calls - before,
            1,
            "a stale view must be asked for on the next pass"
        );
        assert!(host.caret().is_moving(), "the hop must still be flying");
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(
            host.app().view_calls - before,
            1,
            "a view that cleared its staleness must not be asked for again"
        );
    }

    /// An application change set that lands while the caret flies is built
    /// into the next frame, not held until the flight ends. The shell applied
    /// an undo from its daemon mid-flight and the frame, and the semantic
    /// tree projected from it, kept the divider's pre-undo value until the
    /// caret settled (`divider_journey`). Falsify by making `flight_view`
    /// answer `None` whatever the set says: the pass paints the last frame.
    #[test]
    fn a_change_set_during_a_flight_is_built_into_the_next_frame() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert!(host.caret().is_moving(), "Tab must start a hop");
        let seq = host.frame().expect("a frame").seq;
        host.app_mut().gutter = true;
        step(&ctx, &mut host, RawInput::default());
        assert!(
            host.frame().expect("a frame").seq > seq,
            "a change set must be built into the next frame, mid-flight or not"
        );
    }

    /// An application that answers [`ChangeSet::All`] on every pass keeps
    /// the cheap flight while its tree does not change: the view is asked
    /// for and compared, and nothing is petrified. Falsify by making
    /// `flight_view` return the tree whenever the set is not `None`: every
    /// flight pass petrifies a new frame.
    #[test]
    fn an_unchanged_view_under_a_blanket_change_set_keeps_the_flight_cheap() {
        let (ctx, mut host) = construct(Demo {
            always_all: true,
            ..Demo::default()
        });
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert!(host.caret().is_moving(), "Tab must start a hop");
        let seq = host.frame().expect("a frame").seq;
        step(&ctx, &mut host, RawInput::default());
        assert!(host.caret().is_moving(), "the hop must still be flying");
        assert_eq!(
            host.frame().expect("a frame").seq,
            seq,
            "an unchanged view must not be petrified again mid-flight"
        );
        host.app_mut().gutter = true;
        step(&ctx, &mut host, RawInput::default());
        assert!(
            host.frame().expect("a frame").seq > seq,
            "a changed view under the same blanket set is petrified"
        );
    }

    /// A change set read on a flight pass that paints the last picture still
    /// invalidates the measurements it names. Reading the set consumed it, so
    /// a pass that dropped it left those measurements standing for every
    /// later frame: the lua gallery's accordion body, mounted by a
    /// contribution's regrowth while the caret flew to its header, laid out
    /// inside the collapsed item's cached height at zero height for good
    /// (`the_ported_accordion_mounts_bodies_by_key_from_the_table`, 60 of
    /// 60). Falsify by applying the set after the reuse check again: the
    /// sentinel survives the flight pass.
    #[test]
    fn a_change_set_read_on_a_flight_pass_still_invalidates_measurements() {
        let (ctx, mut host) = construct(Demo {
            always_all: true,
            ..Demo::default()
        });
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert!(host.caret().is_moving(), "Tab must start a hop");
        let seq = host.frame().expect("a frame").seq;
        host.cache.insert(measure_key("/root"), Size::ZERO);
        step(&ctx, &mut host, RawInput::default());
        assert!(host.caret().is_moving(), "the hop must still be flying");
        assert_eq!(
            host.frame().expect("a frame").seq,
            seq,
            "the pass flew the caret over the last picture"
        );
        assert!(
            host.cache.peek(&measure_key("/root")).is_none(),
            "the change set the flight pass read must reach the measure cache"
        );
    }

    /// A 160 ms hop on a full page showed three frames because every vsync
    /// rebuilt the tree. Flight paints the last petrified picture.
    #[test]
    fn a_flying_caret_does_not_rebuild_the_tree() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert!(host.caret().is_moving(), "Tab must start a hop");
        assert!(
            host.scene_mesh_count() > 0,
            "a hop must tessellate the picture once so later vsyncs replay meshes"
        );
        let after_tab = host.app().view_calls;
        let n = passes_to_settle(&ctx, &mut host);
        assert!(
            n >= 5,
            "the hop must last several quiet passes so reuse is observable, got {n}"
        );
        let rebuilt = host.app().view_calls - after_tab;
        assert!(
            rebuilt <= 1,
            "flight frames must reuse the last picture; view() ran {rebuilt} extra times over {n} passes"
        );
        assert!(!host.caret().is_moving());
        assert!(
            host.last_hop_passes() >= 5,
            "a hop must present several times, not three; last hop was {} passes",
            host.last_hop_passes()
        );
    }

    /// Reuse must not walk placements once a scene exists. Headless lib tests
    /// have no GPU texture; the mesh cache is the scene.
    #[test]
    fn a_hop_does_not_repaint_placements_once_the_scene_is_cached() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert!(host.caret().is_moving(), "Tab must start a hop");
        assert!(
            host.scene_mesh_count() > 0,
            "a hop must tessellate the picture once so later vsyncs replay meshes"
        );
        assert!(
            !host.scene_texture_bound(),
            "headless lib tests must not require a GPU texture"
        );
        let paints = host.full_paint_count();
        let mut n = 0;
        while host.caret().is_moving() {
            n += 1;
            assert!(n <= 32, "the caret was still flying after {n} quiet passes");
            step(&ctx, &mut host, RawInput::default());
            assert_eq!(
                host.full_paint_count(),
                paints,
                "reuse must not call paint_frame_with_caret while the scene is cached (hop pass {n})"
            );
        }
        assert!(
            n >= 5,
            "the hop must last several quiet passes so reuse is observable, got {n}"
        );
    }

    /// Focus that moves *after* the frame is placed — the vanished-focus rule
    /// and a modal taking focus both do — leaves that frame's ring on the
    /// wrong node. The host must ask for one more frame, or on an idle window
    /// the indicator never appears at all.
    #[test]
    fn focus_moving_after_petrify_asks_for_another_frame() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);

        // Pass 1: nothing was focused when the frame was placed, and `update`
        // seats focus on the first focusable afterwards.
        //
        // Deliberately *not* asserted here: that this pass asked for a
        // repaint. egui's own first pass requests one for its own reasons
        // (font atlas, initial sizing), so the assertion would pass with this
        // host's request deleted — a test that cannot fail is worse than no
        // test. The modal below is the steady-state case, and it does fail.
        step(&ctx, &mut host, RawInput::default());
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
        assert!(
            host.frame()
                .unwrap()
                .placements
                .iter()
                .all(|p| !p.semantics.focused),
            "this frame was placed before focus existed"
        );

        // The frame that request produced shows the ring, and then the host
        // goes idle again rather than repainting forever.
        settle(&ctx, &mut host, 4);
        assert_eq!(
            host.report().unwrap().focus_rings,
            1,
            "the repaint arrived and still nothing is ringed"
        );

        // A modal opening takes focus after petrify too.
        host.app_mut().modal = true;
        let opened = step(&ctx, &mut host, RawInput::default());
        assert_eq!(host.state().focused.as_deref(), Some("/root/modal/yes"));
        assert!(
            opened.is_zero(),
            "a modal took focus and the ring was left on the page behind it \
             until the next unrelated event (delay {opened:?})"
        );
        assert!(
            host.frame()
                .unwrap()
                .placements
                .iter()
                .all(|p| p.semantics.focused == (p.id == "/root/filter")),
            "this frame still rings the field behind the modal"
        );
        settle(&ctx, &mut host, 24);
        assert_eq!(
            host.report().unwrap().focus_rings,
            1,
            "the modal's focused button is unringed"
        );
        let ringed: Vec<&str> = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .filter(|p| p.semantics.focused)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ringed, ["/root/modal/yes"]);
    }

    /// A refused tree is shown, not swallowed and not fatal.
    #[test]
    fn a_refused_tree_is_painted_rather_than_hidden() {
        let demo = Demo {
            bad_tree: true,
            ..Demo::default()
        };
        let (_, host) = boot(demo);
        let frame = host.frame().unwrap();
        let text = frame
            .content
            .iter()
            .filter_map(|c| c.text.as_ref())
            .map(|t| t.text.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("/root/dup"), "{text}");
        assert!(text.contains("unique"), "{text}");
        assert!(host.report().unwrap().is_complete());
    }

    #[test]
    fn the_refusal_view_is_a_well_formed_tree() {
        let view = refusal_view("boom");
        // The same registry `pass` validates it against (above): the
        // shipped vocabulary, not an empty one — `refusal_view` names this
        // crate's own shipped tokens, never an application's.
        assert!(
            gorgon_petra::tree::validate(
                &view,
                &gorgon_petra::tree::Registry::with_vocabulary(
                    gorgon_petra::token::standard_vocabulary()
                )
            )
            .is_ok()
        );
        assert_eq!(petra_layer(), petra_layer());
    }

    // -----------------------------------------------------------------------
    // Pointer state (`contracts/interaction-state.md` §7, §8, §9)
    // -----------------------------------------------------------------------

    /// One pointer move to `pos`, the way egui reports it.
    fn move_to(pos: egui::Pos2) -> RawInput {
        let mut input = RawInput::default();
        input.events.push(Event::PointerMoved(pos));
        input
    }

    /// The centre of the placement whose id is exactly `id`.
    fn centre_of(host: &Host<Demo>, id: &str) -> egui::Pos2 {
        let rect = host
            .frame()
            .expect("a frame")
            .placement(id)
            .unwrap_or_else(|| panic!("no placement `{id}`"))
            .rect;
        egui::Pos2::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
    }

    fn hovered_ids(host: &Host<Demo>) -> Vec<&str> {
        host.frame()
            .expect("a frame")
            .placements
            .iter()
            .filter(|p| p.semantics.hovered)
            .map(|p| p.id.as_str())
            .collect()
    }

    /// Hover reaches the picture through the shipped host, and exactly one
    /// node carries it.
    ///
    /// The pointer never touches `PointerState` directly here: this is an
    /// `egui::Event::PointerMoved` going in the same door a mouse uses, and
    /// the assertion is on the *placement flag* the painter reads, at the far
    /// end of translate → route → publish → petrify.
    #[test]
    fn a_pointer_move_lights_exactly_the_node_under_it() {
        let (ctx, mut host) = boot(Demo::default());
        assert!(hovered_ids(&host).is_empty(), "nothing is hovered at rest");

        let run = centre_of(&host, "/root/run");
        step(&ctx, &mut host, move_to(run));
        assert_eq!(host.pointer().hovered(), Some("/root/run"));
        assert_eq!(hovered_ids(&host), vec!["/root/run"]);

        // Off every interactive node: hover clears rather than sticking to the
        // last thing it touched.
        let (_, outside) = placed_and_outside(&host, "/root/run");
        step(&ctx, &mut host, move_to(outside));
        assert_eq!(host.pointer().hovered(), None);
        assert!(hovered_ids(&host).is_empty());
    }

    /// Pointer-exit lands on the node the pointer was last over.
    ///
    /// This is the seam `gorgon_petra::input::route` cannot close and this
    /// host does (`contracts/interaction-state.md` §8): the router has no
    /// memory between frames and must hand `route_pointer_exit` a `None`,
    /// which reports the exit dropped. The call below is that same function
    /// with the host's real hovered id — the thing lane A left a `None` in
    /// place of — and the assertion is that the two answers differ.
    /// The host supplies the escape hatch, so raw pass-through is reachable
    /// in a real window.
    ///
    /// This is the last link of a chain that was broken in three places at
    /// once. `route` cannot produce `Route::Raw` without a reserved set;
    /// `route_with_surfaces` could not produce it at all until it took one;
    /// and `PointerState` passed `None` even after that. Each fix left the
    /// next link still open, so raw pass-through stayed unreachable from a
    /// running window while every unit test below it passed. A `None` here
    /// means a terminal receives no keystrokes.
    #[test]
    fn the_host_supplies_the_reserved_chord_set() {
        let (_, host) = construct(Demo::default());
        let reserved = host
            .pointer()
            .reserved()
            .expect("the host must supply a reserved set, or Route::Raw is unreachable");
        assert!(
            reserved.contains(gorgon_petra::keymap::Chord::reserved_escape()),
            "the default reserved chord is shift-esc (spec 010 FR-021a)"
        );
    }

    /// And operator configuration can replace it, which is FR-021.
    #[test]
    fn the_host_reserved_set_is_replaceable_from_configuration() {
        use gorgon_petra::input::{KeyCode, Modifiers};
        use gorgon_petra::keymap::{Chord, ReservedChords};

        let (_, mut host) = construct(Demo::default());
        let custom = Chord {
            key: KeyCode::Escape,
            modifiers: Modifiers {
                ctrl: true,
                alt: true,
                ..Modifiers::NONE
            },
        };
        host.set_reserved_chords(
            ReservedChords::new(vec![custom]).expect("a one-chord set is not empty"),
        );
        let reserved = host.pointer().reserved().expect("still set");
        assert!(
            reserved.contains(custom),
            "the operator's chord took effect"
        );
        assert!(
            !reserved.contains(Chord::reserved_escape()),
            "and replaced the default rather than adding to it"
        );
    }

    #[test]
    fn pointer_exit_lands_on_the_hovered_node() {
        let (ctx, mut host) = boot(Demo::default());
        let run = centre_of(&host, "/root/run");
        step(&ctx, &mut host, move_to(run));
        // Focus is deliberately somewhere else, which is what the pre-fix
        // behaviour would have delivered the exit to.
        host.focus_mut().focus("/root/filter").expect("focusable");
        assert_eq!(host.pointer().hovered(), Some("/root/run"));

        let frame = host.frame().expect("a frame");
        assert_eq!(
            route_pointer_exit(frame, host.pointer().hovered()),
            Route::Pointer {
                node: "/root/run".to_owned()
            },
            "the host's hovered id is what aims a pointer-exit"
        );
        assert!(
            matches!(route_pointer_exit(frame, None), Route::Unrouted { .. }),
            "and a caller with no memory of it can only report the drop"
        );

        // Through the real door: the exit is delivered, and hover clears.
        let mut input = RawInput::default();
        input.events.push(Event::PointerGone);
        step(&ctx, &mut host, input);
        assert_eq!(host.pointer().hovered(), None);
        assert!(
            host.app()
                .seen
                .iter()
                .any(|(_, where_)| where_ == "/root/run"),
            "the application never heard the exit: {:?}",
            host.app().seen
        );
    }

    /// A hover change costs the frame it arrives on and settles immediately
    /// after it.
    ///
    /// SC-002 is a claim about an *idle* window, and hover is the state most
    /// able to break it: it changes on every mouse twitch, and a host that
    /// asked for a follow-up frame each time would leave a window with a
    /// pointer resting in it repainting forever.
    ///
    /// **egui repaints on input by itself**, so the pass carrying the move
    /// reports a zero delay whatever Petra does — asserting on that pass
    /// would be asserting about egui. The pass *after* it is the one Petra
    /// decides, and it settles: the snapshot is published before petrify, so
    /// the frame the move produced already showed the hover; the
    /// post-petrify reconciliation re-derived the same answer against the
    /// frame it had just placed, `publish_pointer` reported no move, and
    /// nothing was scheduled.
    ///
    /// The baseline in the middle is what stops this from passing for the
    /// wrong reason: a move that changes no hover settles the same way, so
    /// the assertion is about the hover rather than about the window being
    /// quiet in general.
    #[test]
    fn a_hover_change_settles_on_the_next_frame() {
        let (ctx, mut host) = boot(Demo::default());
        let run = centre_of(&host, "/root/run");
        let (_, outside) = placed_and_outside(&host, "/root/run");

        // Baseline: a move that lights nothing. egui itself keeps asking for
        // a frame or two after any input, so this is what "settled" costs
        // when Petra contributes nothing at all.
        step(&ctx, &mut host, move_to(outside));
        assert!(hovered_ids(&host).is_empty());
        let quiet = passes_to_settle(&ctx, &mut host);

        step(&ctx, &mut host, move_to(run));
        assert_eq!(hovered_ids(&host), vec!["/root/run"]);
        let lit = passes_to_settle(&ctx, &mut host);
        assert_eq!(hovered_ids(&host), vec!["/root/run"], "and it stays lit");
        assert_eq!(
            lit, quiet,
            "a hover change cost {lit} passes to settle where a move that lit \
             nothing cost {quiet}; an idle window with a pointer resting in it \
             would never be byte-identical twice"
        );
        assert_eq!(
            step(&ctx, &mut host, RawInput::default()),
            std::time::Duration::MAX,
            "and it is still settled a frame later"
        );
    }

    /// One sentinel measure entry per node id: what
    /// [`MeasureCache::peek`] reports afterwards is exactly what the next
    /// measure pass would recompute, with no timing anywhere.
    fn measure_key(id: &str) -> MeasureKey {
        MeasureKey {
            node: id.to_owned(),
            proposal: SizeProposal::unbounded(),
            theme_rev: 0,
            scale: Scale::ONE,
            text_scale: Scale::ONE,
        }
    }

    /// Drop one sentinel into the cache for every node the `bound_pair`
    /// fixture places.
    fn warm_sentinels(host: &mut Host<Demo>) {
        for id in ["/root", "/root/label", "/root/other"] {
            host.cache.insert(measure_key(id), Size::ZERO);
        }
        assert!(held(host, "/root/label"), "the warm-up must land");
    }

    /// Whether a sentinel for `id` survived.
    fn held(host: &mut Host<Demo>, id: &str) -> bool {
        host.cache.peek(&measure_key(id)).is_some()
    }

    /// A one-slot change of a layout-class property dirties exactly the
    /// properties bound to that slot, and re-measures only the path their
    /// sizes feed: the site and its ancestors, never the sibling subtree
    /// (design §5's keyed invalidation, task R-2).
    ///
    /// The measure cache is the counter — a sentinel entry per node id, and
    /// what survives [`Host::apply_slot_changes`] is what no measure pass
    /// will recompute. Not a timer in sight.
    #[test]
    fn a_layout_slot_change_dirties_only_its_bound_sites() {
        let (ctx, mut host) = boot(Demo {
            bound_pair: true,
            ..Demo::default()
        });
        host.apply_slot_changes(&[
            SlotChange::new("title", 1, SlotValue::Str("seed".to_owned())),
            SlotChange::new("flag", 1, SlotValue::Bool(false)),
        ])
        .expect("the first versions land");
        step(&ctx, &mut host, RawInput::default());
        warm_sentinels(&mut host);

        let touched = host
            .apply_slot_changes(&[SlotChange::new(
                "title",
                2,
                SlotValue::Str("after".to_owned()),
            )])
            .expect("a newer version lands");
        assert_eq!(
            touched,
            vec![("/root/label".to_owned(), PropKey::Text)],
            "exactly the property bound to `title` moves"
        );
        assert!(
            !held(&mut host, "/root/label"),
            "the changed site is re-measured"
        );
        assert!(
            !held(&mut host, "/root"),
            "and so is its ancestor: the site's size fed it"
        );
        assert!(
            held(&mut host, "/root/other"),
            "the sibling subtree keeps every measurement it had — the \
             damage stops at the subtree the change reached"
        );
    }

    /// The same seam, one dirty class down: a paint-class property names its
    /// site and invalidates no measurement at all (design §5: paint damage
    /// only, no layout).
    #[test]
    fn a_paint_slot_change_dirties_no_measurement() {
        let (ctx, mut host) = boot(Demo {
            bound_pair: true,
            ..Demo::default()
        });
        host.apply_slot_changes(&[
            SlotChange::new("title", 1, SlotValue::Str("seed".to_owned())),
            SlotChange::new("flag", 1, SlotValue::Bool(false)),
        ])
        .expect("the first versions land");
        step(&ctx, &mut host, RawInput::default());
        warm_sentinels(&mut host);

        let touched = host
            .apply_slot_changes(&[SlotChange::new("flag", 2, SlotValue::Bool(true))])
            .expect("a newer version lands");
        assert_eq!(
            touched,
            vec![("/root/label".to_owned(), PropKey::Disabled)],
            "exactly the property bound to `flag` moves"
        );
        assert!(
            held(&mut host, "/root/label"),
            "paint is not a measurement: the site keeps its size"
        );
        assert!(
            held(&mut host, "/root"),
            "and its ancestor keeps its measurement"
        );
        assert!(
            held(&mut host, "/root/other"),
            "and every sibling keeps its measurement"
        );
    }

    /// Pass with no input until the window asks for nothing, and answer how
    /// many passes that took. Panics rather than spinning: a window that
    /// never settles is the failure, not a reason to hang.
    fn passes_to_settle(ctx: &Context, host: &mut Host<Demo>) -> usize {
        for count in 1..=32 {
            if step(ctx, host, RawInput::default()) == std::time::Duration::MAX {
                return count;
            }
        }
        panic!("the window never settled over 32 quiet passes");
    }

    /// The first band a settled caret paints, for the tests that track one
    /// rectangle through a hop.
    fn settled_caret_bar(host: &Host<Demo>) -> egui::Rect {
        let frame = host.frame().expect("a frame");
        let target = crate::paint::focused_caret_target(frame).expect("something focused");
        crate::paint::caret_bands(target.mark, target.figure, frame.viewport.scale)
            .into_iter()
            .find(|band| band.width() > 0.0 && band.height() > 0.0)
            .expect("a figure paints at least one band")
    }

    /// A press with a button held is a press. It does **not** grab a
    /// control that never asked to be dragged, and it **does** make that
    /// control look pressed.
    ///
    /// The Demo page declares no `Interaction::Drag` anywhere, so this is
    /// the fall-through half of the grab rule through the shipped host:
    /// pressing still routes as a click and no capture is opened.
    ///
    /// # The half of this that changed, and why
    ///
    /// Until round 4 this test also asserted `pressed() == None` and
    /// `!semantics.active` everywhere, because `PointerState::pressed` was
    /// derived from the capture alone. That made `active` permanently false
    /// for every button, checkbox and menu item in `crate::component` — none
    /// of which declare `Drag` — so every `background@active` binding in the
    /// library was a token nothing could read, and a press animation had no
    /// state to key off.
    ///
    /// Pressed is not a routing fact. `input.rs`'s `down` bit answers it
    /// from the pointer instead, and the capture claim above is untouched:
    /// nothing is captured, nothing routes anywhere new. The two are
    /// asserted together here on purpose, because collapsing them again is
    /// the mistake this test now exists to catch in both directions.
    #[test]
    fn a_press_on_a_click_only_control_presses_it_without_grabbing_it() {
        let (ctx, mut host) = boot(Demo::default());
        let run = centre_of(&host, "/root/run");

        step(&ctx, &mut host, press_at(run));
        assert!(
            host.pointer().capture().is_none(),
            "nothing declared `Drag`, so no gesture may be opened"
        );
        assert_eq!(
            host.pointer().pressed(),
            Some("/root/run"),
            "the control under a held primary button is pressed, capture or no"
        );
        let frame = host.frame().expect("a frame");
        assert!(
            frame.placements.iter().all(|p| !p.semantics.captured),
            "nothing declared `Drag`, so nothing is captured"
        );
        let active: Vec<&str> = frame
            .placements
            .iter()
            .filter(|p| p.semantics.active)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(
            active,
            vec!["/root/run"],
            "exactly the node under the pointer is active"
        );
        assert_eq!(host.pointer().hovered(), Some("/root/run"));
    }

    /// A primary press on a focusable seats keyboard focus so the caret
    /// retargets. Clicking is not a second, silent focus world.
    #[test]
    fn a_press_on_a_focusable_moves_the_caret() {
        let (ctx, mut host) = construct(Demo::default());
        settle(&ctx, &mut host, 4);
        assert_eq!(host.state().focused.as_deref(), Some("/root/filter"));
        let run = centre_of(&host, "/root/run");
        step(&ctx, &mut host, press_at(run));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        assert_eq!(host.caret().id(), Some("/root/run"));
    }

    /// A press lands the caret on the pressed node on the press's own pass;
    /// only a key flies it. The shell's tab drag drew a box of accent bands
    /// in the empty editor, halfway between the status bar, where a key had
    /// left focus, and the tab under the pointer. Falsify by passing
    /// `fly: true` from `tick_caret`: the press pass is mid-flight.
    #[test]
    fn a_press_lands_the_caret_where_a_key_flies_it() {
        let (ctx, mut host) = construct(Demo::default());
        wake(&mut host);
        settle(&ctx, &mut host, 4);
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        assert!(host.caret().is_moving(), "a key flies the caret");
        step(&ctx, &mut host, key_press(Key::Tab, Modifiers::NONE));
        settle(&ctx, &mut host, 32);
        assert!(!host.caret().is_moving());
        assert_ne!(host.state().focused.as_deref(), Some("/root/run"));

        let run = centre_of(&host, "/root/run");
        step(&ctx, &mut host, press_at(run));
        assert_eq!(host.state().focused.as_deref(), Some("/root/run"));
        assert!(
            !host.caret().is_moving(),
            "a press flew the caret: {:?}",
            host.caret().bands()
        );
        assert_eq!(host.caret().rect(), Some(settled_caret_bar(&host)));
    }

    /// Both shapes of "copy this", and nothing else.
    ///
    /// The wiring below this predicate is one body, exercised end to end by
    /// the gallery's six clipboard captures through `InputEvent::Copy`. What
    /// only this test covers is the keystroke arm, which exists because the
    /// `winit` to `egui` seam cannot be constructed in a test at all:
    /// `winit::event::KeyEvent` carries a `pub(crate)` field, so no crate but
    /// `winit` can build one.
    #[test]
    fn a_copy_is_the_platforms_copy_event_or_the_chord_and_nothing_else() {
        use gorgon_petra::input::{InputEvent, KeyCode, Modifiers};
        let chord = |modifiers, pressed| InputEvent::Key {
            key: KeyCode::Char('c'),
            pressed,
            repeat: false,
            modifiers,
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let meta = Modifiers {
            meta: true,
            ..Modifiers::NONE
        };

        assert!(super::asks_for_a_copy(&InputEvent::Copy));
        assert!(super::asks_for_a_copy(&chord(ctrl, true)));
        assert!(super::asks_for_a_copy(&chord(meta, true)), "Cmd+C on macOS");

        assert!(
            !super::asks_for_a_copy(&chord(Modifiers::NONE, true)),
            "a bare c is a letter"
        );
        assert!(
            !super::asks_for_a_copy(&chord(Modifiers::shift(), true)),
            "Shift+C is a capital letter"
        );
        assert!(
            !super::asks_for_a_copy(&chord(ctrl, false)),
            "the release does not copy a second time"
        );
        assert!(
            !super::asks_for_a_copy(&InputEvent::Key {
                key: KeyCode::Char('x'),
                pressed: true,
                repeat: false,
                modifiers: ctrl,
            }),
            "cut is not copy, and Petra has nothing that cuts"
        );
    }

    // -- What a contributed control is allowed to claim. --

    /// One primary release at `pos`.
    fn release_at(pos: egui::Pos2) -> RawInput {
        let mut input = RawInput::default();
        input.events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::default(),
        });
        input
    }

    /// The centre of the one placement whose canonical id ends with
    /// `suffix`. Sibling of `centre_of`, which wants the whole id.
    fn centre_of_suffix(host: &Host<Demo>, suffix: &str) -> egui::Pos2 {
        let rect = host
            .frame()
            .expect("a frame")
            .placements
            .iter()
            .find(|p| p.id.ends_with(suffix))
            .unwrap_or_else(|| panic!("no placement id ends with {suffix}"))
            .rect;
        egui::Pos2::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
    }

    /// The operator's third complaint on 2026-09-09, in their words: "this
    /// auto reload tick box does not tick."
    ///
    /// This is the half of that this crate owns. A completed click on a real
    /// `component::checkbox` reaches the application as the pair the checkbox
    /// declared, so an application hosting a control it did not write has
    /// something to forward. Whether anything is on the other end of that
    /// forward is the shell's business, not the host's.
    ///
    /// The checkbox is the shipped constructor on purpose. A fixture node
    /// declaring `Toggle`/`OnRelease` by hand would pass this test whatever
    /// `component::controls` says, which is the drift it exists to catch.
    ///
    /// Falsified by dropping `.with_behaviour(TOGGLES_ON_RELEASE)` from
    /// `component::checkbox`:
    ///
    /// ```text
    /// a completed click on a checkbox fired []
    /// ```
    #[test]
    fn a_completed_click_on_a_checkbox_fires_the_pair_the_checkbox_declared() {
        let (ctx, mut host) = boot_in(
            Context::default(),
            Demo {
                checkbox: true,
                ..Demo::default()
            },
            default_presenter(),
            RawInput::default(),
        );
        let at = centre_of_suffix(&host, "/auto");
        step(&ctx, &mut host, press_at(at));
        step(&ctx, &mut host, release_at(at));
        let fired = &host.app().intents;
        assert_eq!(
            fired.len(),
            1,
            "a completed click on a checkbox fired {fired:?}"
        );
        assert_eq!(fired[0].intent, Intent::Toggle);
        assert_eq!(fired[0].phase, Phase::OnRelease);
        assert!(
            fired[0].node.ends_with("/auto"),
            "the intent names {}, not the checkbox",
            fired[0].node
        );
    }

    /// A release is only half a click. The press has to have been on the
    /// same control.
    ///
    /// A checkbox declares `Click` and never `Drag`, so no `GestureEnd` is
    /// produced on its release and there is no `GestureOutcome::Completed`
    /// to read. `pressed_on_node` is what stands in for one, and this is the
    /// case that proves it is load-bearing rather than decorative: press on
    /// the page, drag onto the checkbox, release there. A release-outside
    /// would not prove it — that release routes to whatever is under it, and
    /// the page has no behaviour, so nothing fires whether the guard is
    /// there or not.
    ///
    /// Falsified by dropping the `pressed_before == Some(node)` guard from
    /// `fired_behaviour`:
    ///
    /// ```text
    /// a release on the checkbox from a press that started elsewhere fired
    /// [FiredIntent { node: "/root/auto", intent: Toggle, phase: OnRelease }]
    /// ```
    #[test]
    fn a_release_on_a_checkbox_whose_press_began_elsewhere_fires_nothing() {
        let (ctx, mut host) = boot_in(
            Context::default(),
            Demo {
                checkbox: true,
                ..Demo::default()
            },
            default_presenter(),
            RawInput::default(),
        );
        let (_, outside) = placed_and_outside(&host, "/auto");
        let at = centre_of_suffix(&host, "/auto");
        step(&ctx, &mut host, press_at(outside));
        step(&ctx, &mut host, release_at(at));
        assert!(
            host.app().intents.is_empty(),
            "a release on the checkbox from a press that started elsewhere \
             fired {:?}",
            host.app().intents
        );
    }

    /// A node that declares no behaviour is not given one.
    ///
    /// The fixture's own `button` helper is `Role::Button` with `Click`,
    /// `Focus` and `Hover` and no `Behaviour` — which is every application
    /// widget written before spec 010 and every one written after it that
    /// keeps its own state. Those must keep reaching `App::handle` alone.
    #[test]
    fn a_widget_with_no_declared_behaviour_reports_no_intent() {
        let (ctx, mut host) = boot_in(
            Context::default(),
            Demo::default(),
            default_presenter(),
            RawInput::default(),
        );
        let at = centre_of_suffix(&host, "/run");
        step(&ctx, &mut host, press_at(at));
        step(&ctx, &mut host, release_at(at));
        assert!(
            host.app().intents.is_empty(),
            "a widget declaring no behaviour fired {:?}",
            host.app().intents
        );
    }

    /// A press on a slider rail fires Adjust / OnPress with the value the
    /// frame names at that pointer — never the pointer itself.
    ///
    /// Falsified by dropping the `adjust_from_frame` fill from
    /// `fired_behaviour`, or by dropping `.with_behaviour(ADJUSTS_ON_PRESS)`
    /// from the rail:
    ///
    /// ```text
    /// a press on the slider rail fired []
    /// ```
    /// or `value: None` on a non-empty fire.
    #[test]
    fn a_press_on_a_slider_rail_fires_adjust_with_a_value() {
        let (ctx, mut host) = boot_in(
            Context::default(),
            Demo {
                slider: true,
                ..Demo::default()
            },
            default_presenter(),
            RawInput::default(),
        );
        let at = centre_of_suffix(&host, "/rail");
        step(&ctx, &mut host, press_at(at));
        let fired = &host.app().intents;
        assert_eq!(fired.len(), 1, "a press on the slider rail fired {fired:?}");
        assert_eq!(fired[0].intent, Intent::Adjust);
        assert_eq!(fired[0].phase, Phase::OnPress);
        let value = fired[0]
            .value
            .expect("Adjust on a slider must carry a value, never a bare intent");
        assert!(
            (0.0..=1.0).contains(&value),
            "slider value must be normalised into [0, 1], got {value}"
        );
        assert!(
            fired[0].weights.is_none(),
            "a slider Adjust must not invent column weights"
        );
    }

    /// Enter on a focused control fires its `OnRelease` behaviour off the key
    /// *press*, because `input::activates` matches `pressed: true` only and a
    /// keyboard activation has no release half worth waiting for.
    ///
    /// Written down as a test rather than only in `fired_behaviour`'s doc,
    /// because the asymmetry is the kind of thing a later reader "fixes".
    ///
    /// Falsified by dropping the `Route::Keyboard` arm from
    /// `fired_behaviour`:
    ///
    /// ```text
    /// Enter on a focused checkbox fired []
    /// ```
    #[test]
    fn enter_on_a_focused_checkbox_fires_its_release_behaviour() {
        let (ctx, mut host) = boot_in(
            Context::default(),
            Demo {
                checkbox: true,
                ..Demo::default()
            },
            default_presenter(),
            RawInput::default(),
        );
        // Seat focus the way an operator does, with a click, then clear what
        // that click reported so only the keystroke is left to read.
        let at = centre_of_suffix(&host, "/auto");
        step(&ctx, &mut host, press_at(at));
        step(&ctx, &mut host, release_at(at));
        host.app_mut().intents.clear();
        let mut input = RawInput::default();
        input.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        step(&ctx, &mut host, input);
        let fired = &host.app().intents;
        assert_eq!(
            fired.len(),
            1,
            "Enter on a focused checkbox fired {fired:?}"
        );
        assert_eq!(fired[0].phase, Phase::OnRelease);
    }

    /// A cancelled gesture fires nothing, however it was cancelled.
    ///
    /// This is the captured half. A node declaring `Drag` takes the capture,
    /// so its release reports a `GestureOutcome`, and `Completed` is the only
    /// one a behaviour may fire on — the release-outside rule, the Escape
    /// rule, the blur rule and the vanished rule all arrive here as one
    /// value. Asserted against `fired_behaviour` with a real placed frame and
    /// a synthesised end, because driving four different cancellations
    /// through a window would test egui's event translation rather than this
    /// decision.
    ///
    /// Falsified by dropping the `is_completed` test from
    /// `fired_behaviour`:
    ///
    /// ```text
    /// a gesture cancelled as Left fired an intent
    /// ```
    #[test]
    fn a_cancelled_gesture_fires_nothing_however_it_was_cancelled() {
        use gorgon_petra::input::{CancelReason, GestureEnd, GestureOutcome, PointerButton};

        let (_, host) = boot_in(
            Context::default(),
            Demo {
                checkbox: true,
                ..Demo::default()
            },
            default_presenter(),
            RawInput::default(),
        );
        let frame = host.frame().expect("a frame");
        let id = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/auto"))
            .expect("the checkbox is placed")
            .id
            .clone();
        let release = InputEvent::PointerReleased {
            pos: Point::new(0.0, 0.0),
            button: PointerButton::Primary,
            modifiers: gorgon_petra::input::Modifiers::default(),
        };
        let route = Route::Pointer { node: id.clone() };
        assert!(
            fired_behaviour(
                &release,
                &route,
                Some(&GestureEnd {
                    node: id.clone(),
                    outcome: GestureOutcome::Completed,
                }),
                None,
                Some(frame),
            )
            .is_some(),
            "the fixture proves nothing: a completed capture fired no intent \
             either, so the cancellations below are not the reason"
        );
        for reason in [
            CancelReason::Left,
            CancelReason::Escape,
            CancelReason::Blurred,
            CancelReason::Vanished,
        ] {
            assert_eq!(
                fired_behaviour(
                    &release,
                    &route,
                    Some(&GestureEnd {
                        node: id.clone(),
                        outcome: GestureOutcome::Cancelled(reason),
                    }),
                    None,
                    Some(frame),
                ),
                None,
                "a gesture cancelled as {reason:?} fired an intent"
            );
        }
    }
}
