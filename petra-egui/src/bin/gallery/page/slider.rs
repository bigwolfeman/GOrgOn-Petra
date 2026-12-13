//! Inventory row 30, Slider.

use gorgon_petra::component::{
    RangeThumb, section, slider, slider_input_text, slider_range_moved, slider_range_thumb,
    slider_range_value_at, slider_value_at, slider_value_of_input, valued,
};
use gorgon_petra::frame::PetrifiedFrame;
use gorgon_petra::input::{InputEvent, KeyCode};
use gorgon_petra::tree::ViewNode;

use super::Page;
use super::common::{body, path_has, sp};

const VOLUME: &str = "vol";
/// The without-number-input cell's key (register row 437).
const NO_NUMBER: &str = "no-num";
/// The custom-value cell's key (register row 438).
const CUSTOM: &str = "custom";
/// The handle inside a slider, the node a value tip hangs from.
const HANDLE: &str = "handle";
/// The two-handle range cell's key.
const RANGE: &str = "range";
/// The paired number input's key inside `slider`.
const INPUT: &str = "input";

/// Live state of the Slider page: the one value the handle drags, and
/// whether a drag is in flight.
pub struct Slider {
    /// Normalised into `[0, 1]`, the same range `slider` takes.
    volume: f32,
    /// What the paired number input shows. Rewritten from `volume` by a
    /// drag; edited a keystroke at a time by the keyboard, and parsed back
    /// into `volume` when it names a number, so a half-typed field does not
    /// jump the handle to zero.
    draft: String,
    /// Whether a press on the slider opened a gesture that has not ended.
    ///
    /// **This is the whole fix for "it drags when my mouse is close to it,
    /// whether I click it or not."** The handle declares `Hover`, so a
    /// pointer move over it routes to the page as a `PointerMoved` naming
    /// the handle — and that is the same event a drag delivers. The old
    /// `gesture` took a position from every move it was handed and could
    /// not tell a hover from a drag; the operator's pointer passing near the
    /// handle moved the value, and a fast move that left the 14-unit handle
    /// stopped "dragging" because nothing was captured and the hover ended.
    ///
    /// The engine's rule is that a press on a `Drag` node grants the
    /// capture, every positional event until the gesture ends routes to the
    /// holder unconditionally, and the end is always announced
    /// (`GestureEnded`, on release, blur, Escape, pointer-exit or the node
    /// vanishing). This bit mirrors exactly that: set by the press, cleared
    /// by the end, and no move is a drag without it.
    dragging: bool,
    /// The range cell's two values, normalised and ordered.
    range: (f32, f32),
    /// The thumb the range's open gesture moves, set by the press and
    /// cleared by the gesture's end: the range twin of `dragging`, holding
    /// *which* of two thumbs the capture belongs to.
    range_grab: Option<RangeThumb>,
    /// Which tip cell's handle the pointer is on: [`NO_NUMBER`],
    /// [`CUSTOM`], or neither.
    tip_hovered: Option<&'static str>,
    /// Which tip cell's handle holds keyboard focus.
    tip_focused: Option<&'static str>,
}

impl Default for Slider {
    fn default() -> Self {
        Self {
            volume: 0.4,
            draft: slider_input_text(0.4),
            dragging: false,
            range: (0.2, 0.8),
            range_grab: None,
            tip_hovered: None,
            tip_focused: None,
        }
    }
}

/// The tip cell whose handle `node` names, if any.
fn tip_cell_of(node: &str) -> Option<&'static str> {
    if !path_has(node, HANDLE) {
        return None;
    }
    [NO_NUMBER, CUSTOM]
        .into_iter()
        .find(|cell| path_has(node, cell))
}

impl Slider {
    /// The range cell's drag: the press asks which thumb it grabbed and puts
    /// that thumb under the pointer, every move under the capture moves only
    /// that thumb, and the end lets go. The same open/close discipline as
    /// the single slider's `dragging`, with the thumb as the open state.
    fn range_gesture(&mut self, event: &InputEvent, node: &str, frame: &PetrifiedFrame) -> bool {
        match event {
            InputEvent::GestureEnded { .. } => self.range_grab.take().is_some(),
            InputEvent::PointerPressed { pos, .. } => {
                let Some(thumb) = slider_range_thumb(frame, node, *pos) else {
                    return false;
                };
                let Some(value) = slider_range_value_at(frame, node, *pos, thumb) else {
                    return false;
                };
                self.range_grab = Some(thumb);
                self.range = slider_range_moved(self.range.0, self.range.1, thumb, value);
                true
            }
            InputEvent::PointerMoved { pos } | InputEvent::PointerReleased { pos, .. } => {
                let Some(thumb) = self.range_grab else {
                    return false;
                };
                match slider_range_value_at(frame, node, *pos, thumb) {
                    Some(value) => {
                        self.range = slider_range_moved(self.range.0, self.range.1, thumb, value);
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// Whether `cell`'s value tip is showing. Carbon shows it while the
    /// handle is hovered or focused (slice-e:53, "shown on hover, focus,
    /// and active"); two reasons and not one, as row 38's Tooltip page
    /// keeps them, because they leave separately.
    fn tip_open(&self, cell: &str) -> bool {
        self.tip_hovered == Some(cell) || self.tip_focused == Some(cell)
    }

    fn set_from_pointer(&mut self, value: f32) {
        self.volume = value;
        self.draft = slider_input_text(value);
    }

    fn set_from_draft(&mut self) {
        if let Some(value) = slider_value_of_input(&self.draft) {
            self.volume = value;
        }
    }
}

impl Page for Slider {
    fn row(&self) -> &'static str {
        "Slider"
    }

    fn variants(&self) -> Vec<ViewNode> {
        use gorgon_petra::component::{slider_invalid, slider_readonly};

        // Register rows #443 and #446.
        vec![
            slider_invalid("var-invalid", "Volume", 0.9, "Above the safe limit"),
            slider_readonly("var-readonly", "Volume", 0.4),
        ]
    }

    /// The warning cell (spec 008 US4, FR-019): the slider's own
    /// `slider_warning`, one cell — the state the slice documents. The
    /// hue lands on the value input, never the rail.
    fn warning(&self) -> Vec<ViewNode> {
        use gorgon_petra::component::slider_warning;

        vec![slider_warning("sl-warn", "Volume", 0.4, "out of range")]
    }

    /// Carbon's slider skeleton (`_slider.scss`): the range labels are
    /// 12×20 `--skeleton` blocks (min and max); the track and thumb are not
    /// skeletonized — the track only gets `cursor: default`.
    fn skeleton(&self, now: f64) -> Option<ViewNode> {
        use gorgon_petra::component::{SizeStep, SkeletonAnatomy, skeleton};

        use super::common::{row, sp};
        Some(row(
            "skeleton-blocks",
            sp("spacing.md"),
            vec![
                skeleton(
                    "skeleton-min",
                    SkeletonAnatomy::Micro,
                    SizeStep::Md,
                    20.0,
                    now,
                ),
                skeleton(
                    "skeleton-max",
                    SkeletonAnatomy::Micro,
                    SizeStep::Md,
                    20.0,
                    now,
                ),
            ],
        ))
    }

    /// The documented disabled state (spec 008 T025, register row 445): the
    /// handle and track fade to `icon-disabled` and the label and value read
    /// in `text.muted` (slice-e States).
    fn disabled(&self) -> Vec<ViewNode> {
        use super::common::row;
        use gorgon_petra::component::disabled;

        vec![disabled(row(
            "disabled",
            sp("spacing.md"),
            // `slider` takes a normalised value: 0.4 is the "40" the
            // 0–100 labels name, not 40.0 (which clamps to 100).
            vec![slider("disabled-slider", "Volume", 0.4)],
        ))]
    }

    fn body(&self) -> ViewNode {
        use gorgon_petra::component::{
            heading, slider_range, slider_with_custom_value, slider_without_number_input,
        };

        section(
            "slide",
            "Slider",
            vec![body(
                "slid",
                sp("spacing.md"),
                vec![
                    valued(slider(VOLUME, "Volume", self.volume), self.draft.clone()),
                    heading("range-title", "Two-handle range"),
                    // Manifest row 436: both handles, the filled span, and
                    // the drag (`gesture` below). Normalised values: 0.2 is
                    // the "20" the 0–100 labels name.
                    slider_range(RANGE, "Temperature", self.range.0, self.range.1),
                    heading("no-num-title", "Without a number input"),
                    // Register row 437: the well is gone and the value rides
                    // a tooltip over the handle (slice-e: "replaces the input
                    // with a Tooltip shown on hover, focus, and active").
                    // Shut at rest; `gesture` and `focused` open it.
                    slider_without_number_input(NO_NUMBER, "Volume", 0.4, self.tip_open(NO_NUMBER)),
                    heading("custom-title", "With custom value"),
                    // Register row 438: the same tip reading bucket labels
                    // instead of the raw number.
                    slider_with_custom_value(
                        CUSTOM,
                        "Volume",
                        0.4,
                        &["Low", "Medium", "High"],
                        self.tip_open(CUSTOM),
                    ),
                ],
            )],
        )
    }

    /// The paired number input is a text field: digits append, backspace
    /// takes one back, and the handle follows whenever the text names a
    /// number.
    fn handle(&mut self, event: &InputEvent, node: &str) -> bool {
        if !(path_has(node, VOLUME) && path_has(node, INPUT)) {
            return false;
        }
        match event {
            InputEvent::Text(typed) => {
                let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
                if digits.is_empty() {
                    return false;
                }
                self.draft.push_str(&digits);
                self.set_from_draft();
                true
            }
            InputEvent::Key {
                key: KeyCode::Backspace,
                pressed: true,
                ..
            } => {
                self.draft.pop();
                self.set_from_draft();
                true
            }
            _ => false,
        }
    }

    /// The press seats the value under the pointer and opens the drag;
    /// every move and the release while it is open follow the pointer; the
    /// gesture's end closes it. A move with no drag open — a hover — is
    /// news the page does not act on, whatever node it names.
    ///
    /// A move also says which tip cell's handle the pointer is on, the way
    /// row 38's Tooltip page learns its trigger is hovered: a move that
    /// routed to a tip handle opens that tip, and one that routed anywhere
    /// else, or nowhere, or a pointer-exit, shuts it. That half consumes
    /// nothing.
    fn gesture(&mut self, event: &InputEvent, node: &str, frame: &PetrifiedFrame) -> bool {
        match event {
            InputEvent::PointerMoved { .. } => self.tip_hovered = tip_cell_of(node),
            InputEvent::PointerLeft => self.tip_hovered = None,
            _ => {}
        }
        if path_has(node, RANGE) {
            return self.range_gesture(event, node, frame);
        }
        if !path_has(node, VOLUME) || path_has(node, INPUT) {
            return false;
        }
        match event {
            InputEvent::GestureEnded { .. } => {
                // Carries no position and changes nothing: the last move
                // already put the value where the pointer let go.
                self.dragging = false;
                true
            }
            InputEvent::PointerPressed { pos, .. } => {
                let Some(value) = slider_value_at(frame, node, *pos) else {
                    return false;
                };
                self.dragging = true;
                self.set_from_pointer(value);
                true
            }
            InputEvent::PointerMoved { pos } | InputEvent::PointerReleased { pos, .. } => {
                if !self.dragging {
                    return false;
                }
                match slider_value_at(frame, node, *pos) {
                    Some(value) => {
                        self.set_from_pointer(value);
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// Focus on a tip cell's handle opens that tip; focus anywhere else,
    /// or nowhere, drops the focus reason for it.
    fn focused(&mut self, node: Option<&str>) {
        self.tip_focused = node.and_then(tip_cell_of);
    }
}

#[cfg(test)]
mod tests {
    use super::{CUSTOM, NO_NUMBER, Slider, VOLUME};
    use crate::page::Page;
    use crate::page::common::find;
    use gorgon_petra::frame::{PetrifiedFrame, TransitionActivity, Viewport, petrify};
    use gorgon_petra::geom::{Point, Size};
    use gorgon_petra::input::{GestureOutcome, InputEvent, KeyCode, Modifiers, PointerButton};
    use gorgon_petra::testing::{Harness, validated_with};
    use gorgon_petra::token::{ThemeMode, standard_vocabulary};
    use gorgon_petra::tree::Registry;

    fn value_of(page: &Slider) -> String {
        find(&page.body(), VOLUME)
            .unwrap()
            .semantics
            .value
            .clone()
            .unwrap()
    }

    fn input_text(page: &Slider) -> String {
        find(&page.body(), "input")
            .expect("the paired input is in the tree")
            .props
            .text
            .clone()
            .expect("the input shows text")
    }

    /// The page's frame, with the handle's id, its centre, and the rail's
    /// rect.
    fn placed(page: &Slider) -> (PetrifiedFrame, String, Point, gorgon_petra::geom::Rect) {
        let root = page.body();
        let registry = Registry::with_vocabulary(standard_vocabulary());
        let mut harness = Harness::new();
        let viewport = Viewport::new(Size::new(900.0, 700.0), ThemeMode::Dark);
        harness.scale = viewport.scale;
        let frame = petrify(
            1,
            validated_with(&root, &registry),
            &mut harness.ctx(),
            viewport,
            TransitionActivity::default(),
        );
        let handle = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/rail/handle"))
            .expect("the handle is placed");
        let rail = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/row/rail"))
            .expect("the rail is placed")
            .rect;
        let id = handle.id.clone();
        let centre = Point::new(
            handle.rect.x + handle.rect.w / 2.0,
            handle.rect.y + handle.rect.h / 2.0,
        );
        (frame, id, centre, rail)
    }

    fn pressed(pos: Point) -> InputEvent {
        InputEvent::PointerPressed {
            pos,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        }
    }

    fn released(pos: Point) -> InputEvent {
        InputEvent::PointerReleased {
            pos,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        }
    }

    /// A press on the handle, then a move under capture, then a release:
    /// the value follows the pointer along the rail and the readout the
    /// tree carries changes with it. The paired input follows too.
    #[test]
    fn a_drag_along_the_rail_moves_the_value_the_way_the_pointer_went() {
        let mut page = Slider::default();
        assert_eq!(value_of(&page), "40%");
        assert_eq!(input_text(&page), "40");
        let (frame, handle_id, start, rail) = placed(&page);
        let end = Point::new(rail.x + rail.w * 0.85, start.y);

        assert!(page.gesture(&pressed(start), &handle_id, &frame));
        assert_eq!(value_of(&page), "40%", "a press on the handle holds still");
        assert!(page.gesture(&InputEvent::PointerMoved { pos: end }, &handle_id, &frame));
        let after_move = page.volume;
        assert!(
            after_move > 0.4,
            "the pointer went right, so the value went up: {after_move}"
        );
        assert!(page.gesture(&released(end), &handle_id, &frame));
        assert_eq!(page.volume, after_move, "the release leaves it there");
        assert!(page.gesture(
            &InputEvent::GestureEnded {
                node: handle_id.clone(),
                outcome: GestureOutcome::Completed,
            },
            &handle_id,
            &frame,
        ));
        assert_ne!(value_of(&page), "40%");
        assert_eq!(input_text(&page), format!("{:.0}", after_move * 100.0));

        // A gesture on some other page's control is left alone.
        assert!(!page.gesture(
            &InputEvent::PointerMoved { pos: end },
            "/page/shell/main-scroll/main/nav/next",
            &frame,
        ));
        assert_eq!(page.volume, after_move);
    }

    /// **The operator's bug.** A pointer moving over the handle with no
    /// button down is a hover, and a hover routes to the page as the same
    /// `PointerMoved` a drag does. It must move nothing: no press opened a
    /// gesture. And after a gesture has ended, a move is a hover again.
    #[test]
    fn a_move_with_no_press_is_a_hover_and_moves_nothing() {
        let mut page = Slider::default();
        let (frame, handle_id, start, rail) = placed(&page);
        let far = Point::new(rail.x + rail.w * 0.9, start.y);

        assert!(
            !page.gesture(&InputEvent::PointerMoved { pos: far }, &handle_id, &frame),
            "a move with no press is not the page's to act on"
        );
        assert_eq!(
            page.volume, 0.4,
            "hovering across the track moved the value"
        );

        // A whole gesture, then its end, then a hover: still nothing.
        assert!(page.gesture(&pressed(start), &handle_id, &frame));
        assert!(page.gesture(&released(start), &handle_id, &frame));
        assert!(page.gesture(
            &InputEvent::GestureEnded {
                node: handle_id.clone(),
                outcome: GestureOutcome::Completed,
            },
            &handle_id,
            &frame,
        ));
        let settled = page.volume;
        assert!(!page.gesture(&InputEvent::PointerMoved { pos: far }, &handle_id, &frame));
        assert_eq!(
            page.volume, settled,
            "a hover after the gesture ended moved the value"
        );
    }

    /// A press on the track, away from the handle, jumps the value there
    /// (Carbon: "clicking anywhere on the track jumps the value to that
    /// point") and opens a drag from it.
    #[test]
    fn a_press_on_the_track_jumps_the_value_there() {
        let mut page = Slider::default();
        let (frame, _, start, rail) = placed(&page);
        let rail_id = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/row/rail"))
            .unwrap()
            .id
            .clone();
        let at = Point::new(rail.x + rail.w * 0.8, start.y);
        assert!(page.gesture(&pressed(at), &rail_id, &frame));
        assert!(
            (page.volume - 0.8).abs() < 0.05,
            "the press put the value under the pointer: {}",
            page.volume
        );
        let further = Point::new(rail.x + rail.w * 0.95, start.y);
        assert!(page.gesture(&InputEvent::PointerMoved { pos: further }, &rail_id, &frame));
        assert!(page.volume > 0.9, "and the drag that followed moved it on");
    }

    /// Typing into the paired input moves the handle, and a half-typed
    /// field does not jump it to zero.
    #[test]
    fn typing_a_number_into_the_input_moves_the_handle() {
        let mut page = Slider::default();
        let input = "/page/x/slid/vol/row/input";
        let backspace = InputEvent::Key {
            key: KeyCode::Backspace,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(page.handle(&backspace, input));
        assert_eq!(input_text(&page), "4");
        assert!((page.volume - 0.04).abs() < 1e-6, "\"4\" names 4%");
        assert!(page.handle(&backspace, input));
        assert_eq!(input_text(&page), "");
        assert!(
            (page.volume - 0.04).abs() < 1e-6,
            "an emptied field names nothing and leaves the handle where it was"
        );
        assert!(page.handle(&InputEvent::Text("7".to_owned()), input));
        assert!(page.handle(&InputEvent::Text("5".to_owned()), input));
        assert_eq!(input_text(&page), "75");
        assert!((page.volume - 0.75).abs() < 1e-6);
        assert_eq!(value_of(&page), "75%");
        assert!(
            !page.handle(&InputEvent::Text("x".to_owned()), input),
            "a letter is refused"
        );
        assert!(
            !page.handle(
                &InputEvent::Text("1".to_owned()),
                "/page/x/slid/vol/row/rail"
            ),
            "text aimed at the rail is not the input's"
        );
    }

    /// Manifest row 436's drag, end to end through the page: a press on the
    /// rail near the high thumb grabs the high thumb and moves only it, a
    /// drag past the low thumb stops there instead of crossing, and after
    /// the gesture ends a move is a hover again.
    #[test]
    fn a_range_drag_moves_one_thumb_and_stops_at_the_other() {
        let mut page = Slider::default();
        let root = page.body();
        let registry = Registry::with_vocabulary(standard_vocabulary());
        let mut harness = Harness::new();
        let viewport = Viewport::new(Size::new(900.0, 700.0), ThemeMode::Dark);
        harness.scale = viewport.scale;
        let frame = petrify(
            1,
            validated_with(&root, &registry),
            &mut harness.ctx(),
            viewport,
            TransitionActivity::default(),
        );
        let rail = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/range/row/rail"))
            .expect("the range rail is placed");
        let (rail_id, r) = (rail.id.clone(), rail.rect);
        let y = r.y + r.h / 2.0;

        assert!(page.gesture(&pressed(Point::new(r.x + r.w * 0.9, y)), &rail_id, &frame));
        let (low, high) = page.range;
        assert_eq!(low, 0.2, "the low thumb did not move");
        assert!(
            high > 0.8,
            "the press moved the high thumb under it: {high}"
        );

        assert!(page.gesture(
            &InputEvent::PointerMoved {
                pos: Point::new(r.x, y)
            },
            &rail_id,
            &frame
        ));
        assert_eq!(
            page.range,
            (0.2, 0.2),
            "the high thumb stopped at the low one"
        );

        assert!(page.gesture(
            &InputEvent::GestureEnded {
                node: rail_id.clone(),
                outcome: GestureOutcome::Completed,
            },
            &rail_id,
            &frame,
        ));
        assert!(
            !page.gesture(
                &InputEvent::PointerMoved {
                    pos: Point::new(r.right(), y)
                },
                &rail_id,
                &frame
            ),
            "with no gesture open a move is a hover"
        );
        assert_eq!(page.range, (0.2, 0.2));
    }

    /// T054's variant cell (manifest row 436, `Slider variant range-slider`):
    /// the two-handle range is on the page — both handles and the span the
    /// selection fills. Its drag is
    /// `a_range_drag_moves_one_thumb_and_stops_at_the_other` above.
    #[test]
    fn the_page_carries_the_two_handle_range_with_both_handles() {
        let tree = Slider::default().body();
        let range = find(&tree, "range").expect("the range cell is on the page");
        assert!(
            find(range, "handle-low").is_some(),
            "the low handle is in the cell"
        );
        assert!(
            find(range, "handle-high").is_some(),
            "the high handle is in the cell"
        );
    }

    /// Register rows 437/438: the value tips are shut at rest, a move onto
    /// a handle opens that cell's tip and no other, a move off shuts it,
    /// and focus opens it independently of the pointer.
    #[test]
    fn a_value_tip_shows_on_hover_and_focus_and_is_shut_at_rest() {
        let tip = |page: &Slider, cell: &str| {
            find(
                find(&page.body(), cell).expect("the cell is on the page"),
                "value-tip",
            )
            .is_some()
        };
        let moved = |page: &mut Slider, node: &str| {
            let (frame, ..) = placed(page);
            let event = InputEvent::PointerMoved {
                pos: Point::new(0.0, 0.0),
            };
            page.gesture(&event, node, &frame);
        };
        let mut page = Slider::default();
        assert!(
            !tip(&page, NO_NUMBER) && !tip(&page, CUSTOM),
            "a tip is open at rest"
        );

        let handle = "/page/slid/custom/row/rail/handle-cell/handle";
        moved(&mut page, handle);
        assert!(
            tip(&page, CUSTOM),
            "hovering the handle did not open its tip"
        );
        assert!(
            !tip(&page, NO_NUMBER),
            "hovering one handle opened the other tip"
        );
        moved(&mut page, "/page/slid/custom/label");
        assert!(
            !tip(&page, CUSTOM),
            "moving off the handle left the tip open"
        );
        moved(&mut page, handle);
        moved(&mut page, "");
        assert!(
            !tip(&page, CUSTOM),
            "a move that routed nowhere left the tip open"
        );

        page.focused(Some("/page/slid/no-num/row/rail/handle-cell/handle"));
        assert!(
            tip(&page, NO_NUMBER),
            "focus on the handle did not open its tip"
        );
        moved(&mut page, "");
        assert!(
            tip(&page, NO_NUMBER),
            "the pointer leaving shut a focused tip"
        );
        page.focused(None);
        assert!(!tip(&page, NO_NUMBER), "losing focus left the tip open");
    }
}
