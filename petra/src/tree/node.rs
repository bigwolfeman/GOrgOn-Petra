//! The view node: plain nested data, no closures, no state, no toolkit types.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::keymap::binding::Binding;
use crate::tree::binding::{BoundProps, PropVal};
use crate::tree::key::Key;
use crate::tree::props::Props;

/// What a node is.
///
/// Thirteen built-ins. `Custom` defers measurement and painting to a
/// registered implementation named by `props.custom_kind`; an unregistered
/// name is a tree-acceptance error, never a render-time surprise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    /// One-axis distribution container.
    Stack,
    /// Two-axis track container.
    Grid,
    /// Children share the container's rect; z-order decides paint order.
    Overlay,
    /// Clips and offsets its content along one axis.
    Scroll,
    /// A virtualized row range read from a store-side source.
    Collection,
    /// An overlay surface (popup, toast, modal, frame-wide seat).
    Surface,
    /// A text run.
    Text,
    /// A bitmap or vector image.
    Image,
    /// An editable text field.
    Input,
    /// Empty, flexible space.
    Spacer,
    /// A one-logical-unit rule.
    Separator,
    /// Host-registered measurement and painting.
    Custom,
    /// A draw list the engine executes itself.
    ///
    /// A second kind beside [`NodeKind::Custom`], never a mode of it
    /// (`contracts/draw-list.md` §7, `research.md` D-06). The two differ on
    /// both halves of what a node kind decides:
    ///
    /// * **Size.** A `custom` node asks the measurement registry, because a
    ///   host-registered measurer supplies one. A draw list has no intrinsic
    ///   size at all — a list of coordinates is not a request for room — so a
    ///   canvas sizes from its layout constraints alone and never reaches that
    ///   registry ([`crate::layout::leaf::measure`]).
    /// * **The digest.** A `custom` node's picture reaches the frame digest as
    ///   the painter's *name*; a canvas's picture reaches it as the picture,
    ///   through [`crate::frame::digest::hash_paint_content`]. Merging the two
    ///   would make the wider of the two behaviours apply to both, and the
    ///   wider one is "the digest is blind here".
    Canvas,
    /// A named constructor from the component registry, not yet expanded.
    ///
    /// A plugin authoring a surface in Lua does not compose the component
    /// library out of primitives; there are 180 public constructors in
    /// `crate::component`, and re-deriving them in a second language means a
    /// second implementation of each, free to drift from the one that draws.
    /// A plugin names one instead, and
    /// [`crate::component::registry::expand`] rewrites the reference into the
    /// shipped subtree.
    ///
    /// This kind is a **wire form only**. It is gone before layout, before
    /// the digest, and before `validate` finishes: expansion runs on the
    /// shell side, immediately ahead of stage-2 acceptance, so a component
    /// reference crosses the wire (small) while layout only ever sees
    /// primitives. Nothing downstream of expansion may treat this kind as
    /// drawable, and the arms that could silently absorb it — layout's
    /// catch-alls — refuse it by name instead.
    Component,
}

impl NodeKind {
    /// Whether this kind lays out children.
    #[must_use]
    pub fn is_container(self) -> bool {
        matches!(
            self,
            Self::Stack
                | Self::Grid
                | Self::Overlay
                | Self::Scroll
                | Self::Collection
                | Self::Surface
        )
    }

    /// The kind's wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Component => "component",
            Self::Stack => "stack",
            Self::Grid => "grid",
            Self::Overlay => "overlay",
            Self::Scroll => "scroll",
            Self::Collection => "collection",
            Self::Surface => "surface",
            Self::Text => "text",
            Self::Image => "image",
            Self::Input => "input",
            Self::Spacer => "spacer",
            Self::Separator => "separator",
            Self::Custom => "custom",
            // A distinct string, so a driver response, the semantic tree and
            // the undrawn report all name which kind is on screen without
            // inspecting the payload (`contracts/draw-list.md` §7).
            Self::Canvas => "canvas",
        }
    }
}

/// Per-axis clamp and flexibility priority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AxisConstraint {
    /// Lower bound on the response, logical units.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    /// Upper bound on the response, logical units.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    /// Distribution priority. Higher groups negotiate first and give last.
    #[serde(skip_serializing_if = "is_zero")]
    pub priority: i32,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(v: &i32) -> bool {
    *v == 0
}

impl AxisConstraint {
    /// Clamp `value` into this constraint. `min` wins over `max` when the two
    /// contradict, so a node never reports less than its declared minimum.
    #[must_use]
    pub fn clamp(self, value: f32) -> f32 {
        let mut out = value;
        if let Some(max) = self.max {
            out = out.min(max);
        }
        if let Some(min) = self.min {
            out = out.max(min);
        }
        out
    }
}

/// Per-axis constraints on a node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Constraints {
    /// Horizontal clamp and priority.
    #[serde(skip_serializing_if = "is_default_axis")]
    pub horizontal: AxisConstraint,
    /// Vertical clamp and priority.
    #[serde(skip_serializing_if = "is_default_axis")]
    pub vertical: AxisConstraint,
}

fn is_default_axis(v: &AxisConstraint) -> bool {
    *v == AxisConstraint::default()
}

impl Constraints {
    /// The constraint on `axis`.
    #[must_use]
    pub fn axis(self, axis: crate::geom::Axis) -> AxisConstraint {
        match axis {
            crate::geom::Axis::Horizontal => self.horizontal,
            crate::geom::Axis::Vertical => self.vertical,
        }
    }

    /// Clamp a size on both axes.
    #[must_use]
    pub fn clamp_size(self, size: crate::geom::Size) -> crate::geom::Size {
        crate::geom::Size::new(self.horizontal.clamp(size.w), self.vertical.clamp(size.h))
    }
}

/// An interaction intent a node emits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Interaction {
    /// Primary activation.
    Click,
    /// Secondary-button (right-click) activation, spec 009 T014.
    ///
    /// A distinct variant rather than a modifier on [`Self::Click`]: a node
    /// that asks for one must not silently start accepting the other.
    /// [`crate::input::required_interaction_during`] is where the split is
    /// read off the pressed button, and a plain button — which declares
    /// only `Click` — is unreachable by a secondary press both before and
    /// after this variant existed. What changed is that a node can now
    /// declare this one too, alongside `Click`, and be reachable by both;
    /// see `component::context_menu`'s gallery page for a caller that does.
    SecondaryClick,
    /// Press-move-release.
    Drag,
    /// Pointer entry and exit.
    Hover,
    /// Can take keyboard focus.
    Focus,
    /// Accepts text input while focused.
    TextEdit,
    /// Accepts scroll deltas.
    Scroll,
    /// Accepts key events while focused.
    Key,
}

/// How a node takes part in engagement reveal: controls that show only while
/// the container around them is engaged.
///
/// The web spells this `.group:hover .child` plus `:focus-within`. A
/// container declares [`Reveal::Group`]; a descendant declares
/// [`Reveal::WithGroup`] and shows only while its nearest enclosing group is
/// **engaged**, which is any of three facts the frame already carries:
///
/// - the pointer is over the group or over anything inside it
///   ([`crate::layout::LayoutState::hovered`] names the group or a
///   descendant of it);
/// - keyboard focus is on the group or inside it
///   ([`crate::layout::LayoutState::focused`], the same ancestry test);
/// - the group itself declares [`Semantics::selected`].
///
/// Pointer and focus engage only the **nearest** group at or above the node
/// they name. A row nested in another row shows its own actions when the
/// pointer is on it, not its parent's.
///
/// A revealed node that is not shown is **concealed**: it keeps its whole
/// layout box, so nothing reflows when the pointer arrives; it paints at
/// opacity zero; and [`crate::input::hit_test`] passes through it. It stays
/// in the focus order and in the semantic tree, so a keyboard user can Tab
/// to it (focus inside the group then reveals it) and a screen reader lists
/// it. See [`crate::frame::PlacementSemantics::concealed`].
///
/// Engagement is derived during placement from the host's interaction
/// snapshot, never declared by an application, the way `hovered` is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reveal {
    /// Neither a group nor revealed by one. The default.
    #[default]
    Always,
    /// An engagement group. Tree acceptance requires it to declare
    /// [`Interaction::Hover`]: without it the pointer over the group's own
    /// background hovers nothing inside it, and only focus or selection could
    /// ever reveal what it holds. [`ViewNode::reveal_group`] adds it.
    Group,
    /// Shown only while the nearest enclosing [`Reveal::Group`] is engaged,
    /// and concealed with the whole subtree under it otherwise. Tree
    /// acceptance refuses one with no group above it.
    WithGroup,
}

impl Reveal {
    /// Whether this is the default, for `skip_serializing_if`.
    #[must_use]
    pub fn is_always(&self) -> bool {
        *self == Self::Always
    }
}

/// What a node's declared [`Behaviour`] *means*: which of four shapes the
/// interpreted gesture takes.
///
/// A closed, four-member vocabulary, frozen in
/// `specs/010-input-routing/contracts/input-intents.md` and derived from a
/// survey of all 45 files under `crate::component`, not from imagination.
/// `navigate`, `dismiss`, `sort` and `open` were considered and rejected:
/// each is mechanically identical to [`Self::Activate`] or [`Self::Toggle`]
/// at the [`Interaction`]/`GestureOutcome` level, so admitting them would add
/// vocabulary the engine cannot honour differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Intent {
    /// One shot, no state on the node, gated on `GestureOutcome::Completed`.
    /// `component::button`, `component::modal`'s dismiss, `component::code_snippet`'s
    /// copy affordance, `component::tag`'s dismiss cross, `component::link`,
    /// `component::pagination`'s page buttons.
    Activate,
    /// A click flips one boolean the node itself carries.
    /// `component::controls`' checkbox and toggle, `component::accordion`'s
    /// header, `component::toggletip`, `component::menu_button`, and the
    /// trigger of `component::dropdown`, `component::select` and
    /// `component::date_picker`.
    Toggle,
    /// Sets `selected` true, exclusive among siblings; never flips back on
    /// its own. `component::controls`' radio, `component::tabs`,
    /// `component::content_switcher`, `component::tree_view`,
    /// `component::structured_list`'s selectable row,
    /// `component::list_box`.
    Select,
    /// Changes a bound value under `Interaction::Drag`, not gated on
    /// `GestureOutcome::Completed` — the live middle of the drag is the
    /// intent. `component::slider`, `component::structured_list`'s column
    /// divider.
    Adjust,
}

/// Which moment of a gesture a declared [`Intent`] fires at.
///
/// A closed, three-member vocabulary alongside [`Intent`], frozen in the same
/// contract. A two-member press/release set cannot express a drag: the live
/// middle of a slider drag *is* the entire meaning of the gesture, and it
/// fires at neither endpoint, which is why [`Self::OnChange`] exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// The button goes down. `component::slider`'s track press, which jumps
    /// the value straight to the click point.
    OnPress,
    /// Fires repeatedly while the gesture is in force. `component::slider`'s
    /// drag and `component::structured_list`'s column-divider drag; without
    /// this member the two drag-driven components in the library are
    /// unauthorable.
    OnChange,
    /// Release inside the node. The dominant case, and — per
    /// `input.rs`'s router — the only outcome a component may treat as
    /// activation.
    OnRelease,
}

/// The interaction a node declares: what it means ([`Intent`]) and when it
/// fires ([`Phase`]).
///
/// Two components in the shipped library deliberately carry **no**
/// `Behaviour` at all, and that is not a gap:
///
/// * A text-editing control (`component::field`) has no honest phase to
///   report — the commit boundary is host policy inside `route_above`, not
///   something the component itself decides.
/// * `component::code_snippet`'s code well: its `Drag` is native text
///   selection on a read-only [`Role::TextInput`], not an authored intent.
///
/// [`ViewNode::behaviour`] is therefore `Option<Behaviour>`, and `None` is
/// the correct value for both, never a placeholder for one not yet wired.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Behaviour {
    /// What the interaction means.
    pub intent: Intent,
    /// When it fires.
    pub phase: Phase,
}

/// What a node is, for the semantic tree.
///
/// The wire form is the role name; a host role prints as `custom:<name>`
/// (`contracts/semantic-tree.md`). Additive-only after first release.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// A region of the screen.
    Pane,
    /// An ordered collection.
    List,
    /// One entry in a list.
    ListItem,
    /// An activatable control.
    Button,
    /// An editable text field.
    TextInput,
    /// Static text.
    Label,
    /// A state readout. Always carries a label: the shape-plus-text rule.
    Status,
    /// One tab in a tab list.
    Tab,
    /// A row of tabs.
    TabList,
    /// A scrollable region.
    Scroll,
    /// A layer above the main content.
    Overlay,
    /// A transient message.
    Toast,
    /// A focus-trapping surface.
    Dialog,
    /// A visual rule.
    Separator,
    /// A picture.
    Image,
    /// A determinate or indeterminate progress readout.
    Progress,
    /// A hierarchy.
    Tree,
    /// One entry in a tree.
    TreeItem,
    /// A grid of rows and cells.
    Table,
    /// One row of a table.
    Row,
    /// One cell of a row.
    Cell,
    /// A stretch of running text that goes somewhere when activated: a
    /// [`crate::tree::TextRun::link`]. A standalone link control is a
    /// [`Role::Button`] (`component::link`); this is the one that is words
    /// inside a paragraph.
    Link,
    /// A host-defined role, exposed under its own name.
    Custom(String),
}

/// Every built-in role name, in declaration order. Gates and documentation
/// read this; [`Role::parse`] and [`Role::as_wire`] are the two halves that
/// must agree with it, and `role_names_round_trip` is what makes them.
pub const ROLE_NAMES: &[&str] = &[
    "pane",
    "list",
    "listitem",
    "button",
    "textinput",
    "label",
    "status",
    "tab",
    "tablist",
    "scroll",
    "overlay",
    "toast",
    "dialog",
    "separator",
    "image",
    "progress",
    "tree",
    "treeitem",
    "table",
    "row",
    "cell",
    "link",
];

impl Role {
    /// The role's wire name. `Custom("gutter")` prints as `custom:gutter`.
    #[must_use]
    pub fn as_wire(&self) -> String {
        match self {
            Self::Custom(name) => format!("custom:{name}"),
            other => (*other.builtin_name().expect("non-custom role has a name")).to_owned(),
        }
    }

    /// Whether a placement with this role is one stop in Tab order however
    /// many focusable rows it holds (roving tabindex): Tab lands on its
    /// focused, selected or first row, and the application's arrow keys
    /// move within it. `Tree` alone today, as Carbon's tree view; a list
    /// box or a tab list would join here.
    #[must_use]
    pub fn roves(&self) -> bool {
        matches!(self, Self::Tree)
    }

    /// Whether this role names a **region**: an area of the screen
    /// ([`Self::Pane`]) or a scrolled one ([`Self::Scroll`]), as opposed to
    /// a control inside one.
    ///
    /// A region that takes focus wears [`FocusFigure::Border`] by default
    /// ([`ViewNode::interactive`] seats it). A region fills the seat it is
    /// given, so its bottom edge is the seat's: a bar under it lands at the
    /// foot of the tile, far from anything it marks.
    #[must_use]
    pub fn is_region(&self) -> bool {
        matches!(self, Self::Pane | Self::Scroll)
    }

    /// The static wire name of a built-in role, or `None` for [`Role::Custom`].
    #[must_use]
    pub fn builtin_name(&self) -> Option<&'static str> {
        let name = match self {
            Self::Pane => "pane",
            Self::List => "list",
            Self::ListItem => "listitem",
            Self::Button => "button",
            Self::TextInput => "textinput",
            Self::Label => "label",
            Self::Status => "status",
            Self::Tab => "tab",
            Self::TabList => "tablist",
            Self::Scroll => "scroll",
            Self::Overlay => "overlay",
            Self::Toast => "toast",
            Self::Dialog => "dialog",
            Self::Separator => "separator",
            Self::Image => "image",
            Self::Progress => "progress",
            Self::Tree => "tree",
            Self::TreeItem => "treeitem",
            Self::Table => "table",
            Self::Row => "row",
            Self::Cell => "cell",
            Self::Link => "link",
            Self::Custom(_) => return None,
        };
        Some(name)
    }

    /// Parse a wire name.
    ///
    /// # Errors
    /// Returns the unrecognised name. `custom:` with an empty suffix is
    /// rejected: an unnamed host role would collide with every other one.
    pub fn parse(wire: &str) -> Result<Self, String> {
        if let Some(name) = wire.strip_prefix("custom:") {
            return if name.is_empty() {
                Err(wire.to_owned())
            } else {
                Ok(Self::Custom(name.to_owned()))
            };
        }
        match wire {
            "pane" => Ok(Self::Pane),
            "list" => Ok(Self::List),
            "listitem" => Ok(Self::ListItem),
            "button" => Ok(Self::Button),
            "textinput" => Ok(Self::TextInput),
            "label" => Ok(Self::Label),
            "status" => Ok(Self::Status),
            "tab" => Ok(Self::Tab),
            "tablist" => Ok(Self::TabList),
            "scroll" => Ok(Self::Scroll),
            "overlay" => Ok(Self::Overlay),
            "toast" => Ok(Self::Toast),
            "dialog" => Ok(Self::Dialog),
            "separator" => Ok(Self::Separator),
            "image" => Ok(Self::Image),
            "progress" => Ok(Self::Progress),
            "tree" => Ok(Self::Tree),
            "treeitem" => Ok(Self::TreeItem),
            "table" => Ok(Self::Table),
            "row" => Ok(Self::Row),
            "cell" => Ok(Self::Cell),
            "link" => Ok(Self::Link),
            other => Err(other.to_owned()),
        }
    }
}

impl Serialize for Role {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&self.as_wire())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let wire = String::deserialize(de)?;
        Self::parse(&wire).map_err(|bad| {
            serde::de::Error::custom(format!(
                "unknown semantic role {bad:?}; expected one of {} or custom:<name>",
                ROLE_NAMES.join(", ")
            ))
        })
    }
}

/// The **shape** keyboard focus takes on a node.
///
/// Three figures, and the choice is made by the component that builds the
/// node. A host must not guess it from the role: a select field, a dropdown
/// field, a date field and a toggletip trigger are all [`Role::Button`] and
/// are all wells a person picks into, while a menu item is [`Role::Button`]
/// and is not. Until 2026-09-05 `gorgon-petra-egui` decided the figure from
/// `role == TextInput`, in two places, and every field-shaped button
/// underlined into the surface it had just opened.
///
/// *Whose* rect the figure is drawn on is the other half of the question,
/// and it is [`FocusShownOn`]'s. The two are orthogonal: a node declares a
/// shape and a target, and every pairing is legal.
///
/// # Which figure a control wears
///
/// The operator set this policy on 2026-09-05, after a pass that left all
/// forty-two rows wearing [`Self::Border`] by inheriting it: *"it varies by
/// type (and should be overloadable per element) ... side bars on text
/// inputs. side bars on toggle tip and buttons. underlines are preferred to
/// boxes, boxes are just for when underlines stick too far off and look
/// bad."*
///
/// * [`Self::Sides`] — anything a person types into, and anything they press
///   that stands on its own: a field, a search, a button, a toggletip
///   trigger, a link.
/// * [`Self::BarUnder`] — **the default**, and what everything else wears: a
///   control with clear run below it, a checkbox row, a tag, a tile.
/// * [`Self::Border`] — the exception, for a control packed against a
///   neighbour. A bar hangs five units below the bottom edge
///   ([`crate::token::FocusRing::gap`] plus
///   [`crate::token::FocusRing::thickness`]), so on a stacked row it lands
///   *on* the next row instead of in empty space. That is the operator's
///   "sticks too far off": a menu item, a table row, a tab, a calendar cell.
///   It is also what a focusable **region** wears ([`Role::is_region`]: a
///   pane or a scroll that fills its tile, such as an empty editor group or
///   a diff), seated by [`ViewNode::interactive`]. A region's bottom edge is
///   its tile's, so a bar marks the foot of the tile and nothing in it; VS
///   Code outlines such a view instead.
///
/// The preference is the default on purpose. A component that declares
/// nothing gets the figure asked for most often, and every departure carries
/// its reason at the declaration — which is the opposite of the state this
/// policy replaced, where the exception was the default and no shipped
/// component declared anything.
///
/// Wire form is the kebab-case variant name; absent means [`Self::BarUnder`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FocusFigure {
    /// A closed ring on the rect's own edge: a [`crate::token::FocusRing::stroke`]
    /// accent band with a [`crate::token::FocusRing::halo`] ground band
    /// immediately inside it, both following the node's corner radius.
    ///
    /// Carbon's one focus figure: `@include focus-outline('outline')` is
    /// `outline: 2px solid $focus; outline-offset: -2px`
    /// (`utilities/_focus-outline.scss:29`), used 75 times across 62
    /// component files. Petra keeps it as the **exception** rather than the
    /// default, per the policy above: it is what a control wears when it is
    /// packed against a neighbour and a bar under it would land on that
    /// neighbour. The halo is Carbon's too — a primary
    /// button focuses with `box-shadow: inset 0 0 0 $button-outline-width
    /// $button-focus-color, inset 0 0 0 $button-border-width $background`
    /// (`components/button/_mixins.scss:133`) — and Petra needs it more
    /// sharply, because `focus.ring` is byte-identical to `accent.primary`
    /// and a primary button's fill *is* `accent.primary`.
    ///
    /// Contained by construction: neither band leaves the rect, so a row in
    /// a dense list shows focus without painting into its neighbours. That
    /// containment is the whole reason it is the figure for packed rows.
    Border,
    /// A bar under the rect: [`crate::token::FocusRing::thickness`] tall,
    /// [`crate::token::FocusRing::gap`] below the bottom edge, and as wide
    /// as the control's **content run** — see
    /// [`crate::focus::marked_rect`], which answers the width for both bar
    /// figures and says why it is not a fraction of the control.
    ///
    /// Carbon has no focus underline anywhere, so this is a Petra figure.
    /// It is nonetheless **the default**: the operator's rule is *"underlines
    /// are preferred to boxes"*, and the figure a component gets by
    /// declaring nothing should be the one wanted most often. A departure
    /// from it wants a reason; staying on it does not.
    ///
    /// It needs run below the node. Five units of it — [`crate::token::FocusRing::gap`]
    /// plus [`crate::token::FocusRing::thickness`] — and a control that does
    /// not have that much clear space under it wants [`Self::Border`]
    /// instead.
    ///
    /// It was briefly on all three tab variants, on a misread of
    /// `components/tabs/_tabs.scss:596`. That line is under `// Item
    /// Selected` and binds `$border-interactive`; Carbon focuses a tab with
    /// `focus-outline('outline')` at `:497-499`. Two accent marks two units
    /// apart, told apart only by width, was the result. See
    /// `component::tabs`' `a_tabs_ring_marks_edges_its_indicator_does_not`
    /// for why an indicator on one edge does not crowd a ring on four.
    #[default]
    BarUnder,
    /// Bars outside the rect's left and right edges:
    /// [`crate::token::FocusRing::thickness`] wide,
    /// [`crate::token::FocusRing::hug_gap`] clear of each edge, exactly the
    /// rect's height.
    ///
    /// A field well, and — by the operator's rule of 2026-09-05 — a button,
    /// a toggletip trigger and a link as well. Also a Petra figure: Carbon
    /// puts `focus-outline('outline')` on a text input too
    /// (`components/text-input/_text-input.scss:55`).
    ///
    /// Its virtue on a standalone control is that it takes no vertical room.
    /// A button in a row of buttons has neighbours to its left and right and
    /// clear space above and below; a bar under it is fine, but the sides
    /// read harder against the button's own filled edge, and on an inline
    /// link the bar would sit exactly where `link_inline`'s own underline
    /// already is.
    Sides,
    /// A bar on the rect's **own bottom edge, inside it**:
    /// [`crate::token::FocusRing::thickness`] tall, over the control's
    /// content run ([`crate::focus::marked_rect`]). The same stripe
    /// [`Self::BarUnder`] draws, moved up out of the neighbour's rect and
    /// into the node's own — the seat is the **only** thing that differs
    /// between the two, which is what
    /// `the_two_bars_differ_only_in_where_they_sit` holds.
    ///
    /// **The figure for a control that stacks flush.** Its *fill* is
    /// contained by construction, exactly as [`Self::Border`]'s is, so the
    /// accent itself can never land on the row below.
    ///
    /// Its **shadow** does, and that is the point of it. Every bar has cast
    /// [`crate::token::focus::BAR_SHADOW_TOKEN`] since the operator's ruling
    /// of 2026-09-06 — *"not all the cursors have the same shadow"* — and a
    /// shadow that stopped at the node's edge would not seat the stripe on
    /// anything. It reaches the same eight units below the accent here as it
    /// does under [`Self::BarUnder`], which is why the two still differ only
    /// in where they sit. What this figure buys over `BarUnder` on a packed
    /// row is that the *accent* stays home; the soft edge under it is a
    /// third of the ground's contrast and reads as depth, not as a mark on
    /// the neighbour.
    /// It is also still an underline, which is the shape the operator asks
    /// for and the shape a box is not.
    ///
    /// It exists because the library had no such figure and paid for that
    /// four times. A packed row wants an underline; [`Self::BarUnder`] hangs
    /// five units into its neighbour; the only contained figure was a box;
    /// so every packed component took the box, and each round of "fewer
    /// boxes, please" moved one to [`Self::BarUnder`], collided, and moved
    /// it back. `list_row`, `menu_item`, `tree_item`, `structured_list_row`,
    /// the data table's rows, the dropdown's options, the date picker's
    /// cells and five `ui_shell` rows all carry the same sentence at their
    /// declaration — *rows stack flush, so a bar under one lands on the
    /// next* — which is this figure's specification, written eight times
    /// over before the figure existed.
    ///
    /// It casts no shadow. [`Self::BarUnder`]'s
    /// [`crate::token::focus::BAR_SHADOW_TOKEN`] seats a bar on the card it
    /// hangs *over*; this one hangs over nothing, because it sits inside the
    /// fill it marks.
    BarInside,
    /// No figure: the control's own state outline already marks it, and a
    /// focus bar inside a refused field's error box draws two boundaries in
    /// two hues, which reads as neither. A refused field well declares it
    /// for as long as it is refused; the text caret still shows where the
    /// focus is. An editing code view (`code_editor::code_view`) declares
    /// it too: its caret is its focus mark, as in every editor. So does a
    /// terminal's grid, whose cursor is solid with focus and hollow without.
    /// Nothing else should.
    Quiet,
}

impl FocusFigure {
    /// Whether this is the default figure, so the wire form can omit it.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::BarUnder
    }

    /// Whether this figure's width comes from the control's leading label
    /// rather than from the control's own rect.
    ///
    /// True for the two bars, false for the ring and the brackets: an
    /// underline marks a word, while a ring and a pair of brackets mark a
    /// whole control. [`crate::focus::marked_rect`] is the one caller and
    /// carries the reasoning.
    #[must_use]
    pub fn marks_the_label(&self) -> bool {
        matches!(self, Self::BarUnder | Self::BarInside)
    }
}

/// **Whose** rect a node's [`FocusFigure`] is drawn on.
///
/// Orthogonal to the shape. Two of these point away from the node that holds
/// focus, and they point opposite ways: [`Self::OnWell`] up the ancestor
/// chain, [`Self::OnHead`] down into the subtree. Both fall back to the
/// focused node's own rect rather than going blind.
///
/// Wire form is the kebab-case variant name; absent means [`Self::Own`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FocusShownOn {
    /// This node's own rect. Buttons, tabs, radios, menu items, list rows.
    #[default]
    Own,
    /// This node's own rect, and this node is the **hull** any descendant
    /// declaring [`Self::OnWell`] is shown on. A field well: a text input,
    /// a select or dropdown field, a date field, a toggletip trigger.
    Well,
    /// The nearest ancestor declaring [`Self::Well`], not this node.
    ///
    /// The `Input` leaf inside a search or number well: the leaf holds focus
    /// and the well shows it, the way Carbon's `:focus-within` puts
    /// `.cds--search--focus` on the wrapper and never on the `<input>`. A
    /// button inside the same well — a number stepper — keeps [`Self::Own`],
    /// because Carbon gives it its own outline (`_number-input.scss:178`).
    /// With no such ancestor the leaf shows focus on itself rather than
    /// going blind.
    OnWell,
    /// The nearest descendant declaring [`Self::Head`], not this node.
    ///
    /// A tree item: the item holds focus and its rect spans its whole
    /// expanded subtree, so an indicator on its own rect wraps the last
    /// grandchild. Carbon draws the ring on the item's head row and never on
    /// the item — `.cds--tree-node:focus > .cds--tree-node__label`
    /// (`_treeview.scss:59`), a direct-child selector, with `:focus` itself
    /// given `outline: none` on the line above.
    ///
    /// The mirror of [`Self::OnWell`], which points at an ancestor. With no
    /// such descendant the node shows focus on itself rather than going blind.
    OnHead,
    /// The head row a focused ancestor declaring [`Self::OnHead`] draws on.
    ///
    /// A marker and nothing more: the node carrying it is not interactive
    /// and never holds focus itself. Focused anyway, it shows focus on its
    /// own rect, which is what it is.
    Head,
}

impl FocusShownOn {
    /// Whether this is the default target, so the wire form can omit it.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::Own
    }
}

/// Semantic declarations carried by a node.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Semantics {
    /// What this node is. Required on interactive nodes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Human-readable name. Required on interactive nodes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Current value for inputs and status readouts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Declared disabled state.
    #[serde(skip_serializing_if = "is_false")]
    pub disabled: bool,
    /// Declared required state: this control must have a value before the
    /// form that contains it can submit.
    ///
    /// Not a colour, and not only a colour. A required field sets this flag
    /// **and** shows a marker that is not hue: the word `(required)` in the
    /// accessible name, plus a `*` text child on the label. The operator is
    /// red-green colour blind; a red asterisk alone is not a channel he can
    /// read. Default false is omitted on the wire
    /// (`skip_serializing_if = "is_false"`), so trees that never set this
    /// serialise the same as they did before the field existed.
    #[serde(skip_serializing_if = "is_false")]
    pub required: bool,
    /// Declared read-only state: the node shows a value it will not let this
    /// author edit.
    ///
    /// Not a softer `disabled`, and not implemented as one
    /// (`contracts/interaction-state.md` §5). A read-only node keeps its place
    /// in focus order, keeps its focus ring, and keeps answering `Hover`; what
    /// it drops is the interaction it will not honour, declared once in
    /// [`ViewNode::interactions`] rather than refused a second time deeper in.
    /// The contract also calls declaring both this and `disabled` a defect;
    /// the audit rule that reports it is not written yet, so today the two
    /// coexist silently.
    #[serde(skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// Declared skeleton state: this node is a placeholder for content that
    /// has not arrived.
    ///
    /// Outranks every other state in `contracts/interaction-state.md` §4's
    /// ladder: a skeleton is not a disabled control and not an empty one, it
    /// is the shape of a control that is still loading, so hover, press and
    /// disabled styling all give way to it. The flag is carried, digested and
    /// projected here; the ladder that acts on it lands with the state
    /// resolver.
    #[serde(skip_serializing_if = "is_false")]
    pub skeleton: bool,
    /// Declared selected state.
    #[serde(skip_serializing_if = "is_false")]
    pub selected: bool,
    /// Declared expanded state, for expandables only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    /// Declared staleness: the projection behind this node is past its
    /// freshness bound.
    #[serde(skip_serializing_if = "is_false")]
    pub stale: bool,
    /// Depth of this node in its hierarchy, counted from 1 at the top, as
    /// WAI-ARIA `aria-level`.
    ///
    /// A flattened list of rows (a virtualized tree) has no nesting for a
    /// reader to walk, so the depth has to be said as a number. Eager
    /// trees declare it too, so the two forms read the same.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// 1-based position of this node among its siblings, as `aria-posinset`.
    /// Declared with [`Self::set_size`] or not at all; acceptance refuses a
    /// half-declared pair.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos_in_set: Option<u32>,
    /// Number of siblings in this node's set, itself included, as
    /// `aria-setsize`. A set that is only partly built (a collection that
    /// mounts a window of rows) still declares its full size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_size: Option<u32>,
    /// The shape keyboard focus takes on this node. Declared by the
    /// component, never inferred from [`Self::role`]; see [`FocusFigure`].
    #[serde(skip_serializing_if = "FocusFigure::is_default")]
    pub focus_figure: FocusFigure,
    /// Which rect that shape is drawn on. Orthogonal to the shape; see
    /// [`FocusShownOn`].
    #[serde(skip_serializing_if = "FocusShownOn::is_default")]
    pub focus_shown_on: FocusShownOn,
    /// When an ancestor draws a bar figure, the bar spans **this** node
    /// rather than the ancestor's own content. On the node that draws the
    /// bar, the bar spans that node's whole rect: a field well whose text
    /// and trailing toggles are one control.
    ///
    /// A third, separate question from the other two: [`FocusFigure`] says
    /// what shape, [`FocusShownOn`] says on whose rect, and this says how
    /// wide. It narrows only the horizontal run — the bar still seats on the
    /// rect [`FocusShownOn`] chose, so a row keeps its stripe on its own
    /// bottom edge while the stripe spans only the row's title.
    ///
    /// # Why a component has to say it
    ///
    /// [`crate::focus::marked_rect`] otherwise takes the control's whole
    /// content, and that is right for a toggle, a tag and a checkbox, whose
    /// parts are all *the control*. It is wrong for a row with a **trailing
    /// affordance**. An accordion header is 868 wide with an 79-wide title
    /// at x 308 and a chevron at x 1128, so its content run is 836 — a
    /// stripe that spans the row and reads as the container's own rule,
    /// which is the picture the content rule replaced.
    ///
    /// Nothing geometric separates that chevron from a tag's dismiss cross,
    /// which *is* part of its control. Both are a trailing canvas a gap away
    /// from the label. The difference is what the control means by them, so
    /// the control is what says.
    #[serde(default, skip_serializing_if = "is_false")]
    pub focus_run: bool,
    /// A pointer press on this control leaves the focus indicator hidden
    /// until the next key. For a row whose selection fill already marks it
    /// after the press, where a second mark under the pointer reads as a
    /// second current row; the web's `:focus-visible` makes the same call
    /// for anything that is not a text field. Focus itself still moves, and
    /// a key shows the indicator again. The default keeps the Carbon
    /// picture, where a pressed field, tab or trigger shows its figure.
    #[serde(default, skip_serializing_if = "is_false")]
    pub focus_quiet_on_press: bool,
    /// This control owns the text inside it: a press there is the control's,
    /// no selection anchors in it, and a span that crosses it steps over its
    /// words rather than highlighting or copying them.
    ///
    /// # Why the flag is an opt *out*
    ///
    /// Every run in the library is selectable and this is the one way to say
    /// otherwise ([`crate::input::hit_text`]). The operator settled the
    /// polarity on 2026-09-06, in five words — *"it should be opt out not opt
    /// in"* — and the argument behind them is about which mistake survives
    /// being made. A component that forgets this flag gets text a person can
    /// drag a highlight across when they meant to press something: visible,
    /// annoying, reported in a day. A component that forgets the opposite flag
    /// gets text that silently cannot be selected, which is the defect he had
    /// to report twice, and which no gate could see because "nobody opted in"
    /// has no shape.
    ///
    /// So the default fails towards selectable.
    ///
    /// # Who sets it
    ///
    /// The question is **chrome or content**, and Carbon's own markup answers
    /// it: `user-select: none` is what a browser puts on a form control and
    /// never on the `<label>`, `<a>` or `<div>` beside one.
    ///
    /// So a `<button>` sets it — a button, a tab, a menu item, a trigger that
    /// opens a list. Its label names it, and dragging across one fires it and
    /// highlights its own name at the same time, because the catalog
    /// activates on the press and not on the release.
    ///
    /// Nothing else does. A table row, a tree item, a list row and a code
    /// well carry content and their press only selects. A checkbox's caption,
    /// a radio's, a toggle's are `<label>`s beside the control. A link, a
    /// breadcrumb item, a tile and the UI shell's nav rows are `<a>`s, whose
    /// words are the destination's name and not the control's chrome. Each of
    /// those pays for it — a drag that starts on one still fires it — and the
    /// operator took that trade on 2026-09-06 and again on 2026-09-07:
    /// *"check boxes need their text highlightable"*, *"links stop copying
    /// too"*.
    ///
    /// `every_press_acting_control_owns_its_text` holds the library to that
    /// line from both sides, and names each exception with its reason.
    ///
    /// It reaches a whole subtree. A button says it once, on the node that
    /// declares the interaction, and its label, its glyph and its state text
    /// are all covered.
    #[serde(default, skip_serializing_if = "is_false")]
    pub owns_its_text: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(v: &bool) -> bool {
    !*v
}

/// A reference to a transition definition by name.
///
/// The tree holds a name, not a definition: `contracts/view-tree.md` keeps the
/// tree plain data, and the registry that resolves the name lives in
/// [`crate::anim`]. An unresolvable name is a tree-acceptance error.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TransitionRef(pub String);

impl TransitionRef {
    /// A reference to the named definition.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The definition name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// One element of a surface description.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewNode {
    /// What this node is.
    pub kind: NodeKind,
    /// Identity within the parent. Duplicate sibling keys refuse the tree.
    pub key: Key,
    /// Kind-specific parameters.
    #[serde(default, skip_serializing_if = "is_default_props")]
    pub props: Props,
    /// Clamps and distribution priority.
    #[serde(default, skip_serializing_if = "is_default_constraints")]
    pub constraints: Constraints,
    /// Declared animation for this node's animatable changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionRef>,
    /// Interaction intents this node emits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interactions: Vec<Interaction>,
    /// Semantic declarations.
    #[serde(default, skip_serializing_if = "is_default_semantics")]
    pub semantics: Semantics,
    /// Marks a deliberately endless animation, excluded from settle.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ambient: bool,
    /// Ordered children. Container kinds only.
    ///
    /// Shared via `Arc` so a host can hand back the exact allocation a
    /// previous frame placed and let the engine skip re-placing that
    /// subtree (`Arc::ptr_eq` is the proof of "unchanged" —
    /// `.agents/notes/implemented/architecture/2026-08-22-petra-incremental-frames.md`).
    /// Serde's `rc` feature serializes each `Arc` independently: a
    /// round-tripped tree does **not** preserve sharing, and that is fine —
    /// a deserialized tree has no previous frame to be shared with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Arc<ViewNode>>,
    /// Which registry constructor this node stands for, before expansion.
    ///
    /// `Some` exactly when [`NodeKind::Component`], and `None` on every other
    /// kind; `validate` refuses both halves of that biconditional, so a
    /// component reference cannot hide on a stack and a component node cannot
    /// arrive without a name to expand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<ComponentRef>,
    /// The interaction this node declares: what an event on it means, and
    /// when it fires. See [`Behaviour`].
    ///
    /// Optional, shaped like [`Self::component`], so the field being added
    /// changes no existing `ViewNode::new` call site (FR-014;
    /// `specs/010-input-routing/spec.md`). A node that declares none is not
    /// interaction-less — [`Self::interactions`] and
    /// [`Semantics::role`]/[`Semantics::label`] still carry that — it is one
    /// that either fires no [`Intent`] at all, or (`component::field`,
    /// `component::code_snippet`'s code well) has no honest phase to report;
    /// see [`Behaviour`]'s doc comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behaviour: Option<Behaviour>,
    /// Whether this node claims raw keyboard delivery: while focus sits
    /// inside it, matching key events reach it verbatim, ahead of the
    /// binding table (`specs/010-input-routing/spec.md` FR-019…FR-021).
    ///
    /// A dedicated field rather than an [`Interaction`] variant, and that is
    /// a decision already taken and not this field's to revisit:
    /// `required_interaction_during` returns exactly one [`Interaction`] per
    /// event, and there is no event whose *required* interaction is "raw" —
    /// raw is a property of the receiver, not of the event. A raw-claiming
    /// node still declares [`Interaction::Key`] to be routable at all; this
    /// flag only says the binding table never gets a look at what it
    /// receives. Routing on it is another agent's work — this field only
    /// carries the declaration and its projection onto
    /// [`crate::frame::PlacementSemantics`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub raw_claim: bool,
    /// Key bindings this node declares (spec 010 FR-007…FR-013a, FR-009).
    ///
    /// A binding rides as a field on the tree rather than as a second
    /// payload type on the contribution ledger — a decision already taken,
    /// not this field's to revisit. The daemon's `Contribution::tree`
    /// (`gorgon/gorgond/src/ui.rs`) is monomorphic in [`ViewNode`], and its
    /// `UiRegistry::register` is sealed `pub(crate)` on purpose, to keep
    /// exactly one path a binding can enter the tree through. Riding on the
    /// node also gives FR-009's
    /// "gone in the same frame the fiber unloads" for free: a binding's
    /// node is its declaration site, so retracting the node retracts the
    /// binding, the same lifecycle every other per-node declaration
    /// already has — nothing extra to track and nothing extra to leak. The
    /// declaration site is not the same thing as the binding's
    /// [`crate::keymap::scope::Scope`]: a node three levels deep may
    /// declare a [`crate::keymap::scope::Scope::Global`] binding, and that
    /// is legal — where a binding is *written* and where it is *reachable
    /// from* are independent questions.
    ///
    /// Shaped like [`Self::behaviour`] and [`Self::component`]: `Vec::new()`
    /// by default, so the field being added changes no existing
    /// `ViewNode::new` call site, and absent from the wire when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<Binding>,
    /// Property-value sources, expanded to literals before the frame's
    /// digest is computed. `Lit(v) | Bind(SlotKey) | Derive(Expr)`
    /// (design §5 of
    /// `.agents/notes/proposed/architecture/2026-09-27-bound-slot-table-ui-model.md`);
    /// see [`crate::tree::binding`] and the fold in
    /// [`crate::tree::binding_eval`].
    ///
    /// A property has exactly one source: a property with a literal *and* an
    /// entry here is refused ([`crate::tree::binding_eval::ResolveError::TwoSources`]).
    /// Empty (and absent from the wire) for every tree that binds nothing,
    /// so literal trees serialize exactly as they did before this field
    /// existed (`contracts/frame-identity.md` v4 pins that).
    ///
    /// Distinct from [`Self::bindings`] (spec 010 keymap bindings): that is
    /// what an event *means* when it lands on this node; this is what a
    /// property *holds* and where the value comes from.
    #[serde(default, skip_serializing_if = "BoundProps::is_empty")]
    pub bound: BoundProps,
    /// Whether this node is an engagement group, is revealed by one, or
    /// neither. See [`Reveal`]. Absent from the wire at the default, so a
    /// tree that reveals nothing serializes exactly as it did before.
    #[serde(default, skip_serializing_if = "Reveal::is_always")]
    pub reveal: Reveal,
}

/// A component named on the wire, with the parameter table it was given.
///
/// The parameters stay unparsed here on purpose. Each registry row knows the
/// shape its constructor wants and deserializes into it with
/// `deny_unknown_fields`, so a misspelled parameter is refused by name rather
/// than dropped by a permissive shared struct.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentRef {
    /// The constructor's name, matching its Rust function exactly.
    pub name: String,
    /// The parameter table, as written in Lua.
    #[serde(default)]
    pub params: serde_json::Value,
    /// Parameters whose value comes from a slot, keyed by parameter name.
    ///
    /// Only a parameter the component declares openable
    /// ([`crate::component::registry::openable`]) may appear here, and never
    /// alongside a literal of the same name in `params`. Expansion folds each
    /// source to a literal before the constructor runs, and a later slot
    /// commit re-expands this reference's subtree alone
    /// (`.agents/notes/implemented/architecture/2026-09-28-bound-component-parameters.md`).
    /// Empty — and absent from the wire — on every literal reference.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bound: BTreeMap<String, PropVal>,
}

impl ComponentRef {
    /// A reference whose every parameter is a literal.
    #[must_use]
    pub fn literal(name: impl Into<String>, params: serde_json::Value) -> Self {
        Self {
            name: name.into(),
            params,
            bound: BTreeMap::new(),
        }
    }
}

fn is_default_props(v: &Props) -> bool {
    *v == Props::default()
}

fn is_default_constraints(v: &Constraints) -> bool {
    *v == Constraints::default()
}

fn is_default_semantics(v: &Semantics) -> bool {
    *v == Semantics::default()
}

impl ViewNode {
    /// A node of `kind` with `key` and nothing else declared.
    pub fn new(kind: NodeKind, key: impl Into<Key>) -> Self {
        Self {
            kind,
            key: key.into(),
            props: Props::default(),
            constraints: Constraints::default(),
            transition: None,
            interactions: Vec::new(),
            semantics: Semantics::default(),
            ambient: false,
            children: Vec::new(),
            component: None,
            behaviour: None,
            raw_claim: false,
            bindings: Vec::new(),
            bound: BoundProps::default(),
            reveal: Reveal::Always,
        }
    }

    /// Replace the props.
    #[must_use]
    pub fn with_props(mut self, props: Props) -> Self {
        self.props = props;
        self
    }

    /// Replace the constraints.
    #[must_use]
    pub fn with_constraints(mut self, constraints: Constraints) -> Self {
        self.constraints = constraints;
        self
    }

    /// Replace the children, building a fresh `Arc` for each.
    ///
    /// Correct but slower than [`ViewNode::with_shared_children`] when the
    /// caller already holds an `Arc` a previous frame used: rebuilding an
    /// identical subtree here always yields a new allocation, so it can
    /// never be pointer-equal to what the engine cached, and the subtree is
    /// re-placed rather than reused.
    #[must_use]
    pub fn with_children(mut self, children: Vec<ViewNode>) -> Self {
        self.children = children.into_iter().map(Arc::new).collect();
        self
    }

    /// Append one child, wrapping it in a fresh `Arc`.
    ///
    /// Correct but slower than [`ViewNode::child_shared`] when the caller
    /// already holds an `Arc` a previous frame used: rebuilding an
    /// identical subtree here always yields a new allocation, so it can
    /// never be pointer-equal to what the engine cached, and the subtree is
    /// re-placed rather than reused.
    #[must_use]
    pub fn child(mut self, child: ViewNode) -> Self {
        self.children.push(Arc::new(child));
        self
    }

    /// Replace the children with subtrees the caller already holds.
    ///
    /// Handing back the same `Arc` a previous frame used is what lets the
    /// engine skip re-placing that subtree (`Arc::ptr_eq` proves it is
    /// unchanged). Rebuilding an identical subtree with
    /// [`ViewNode::with_children`] instead is always correct, only slower.
    #[must_use]
    pub fn with_shared_children(mut self, children: Vec<Arc<ViewNode>>) -> Self {
        self.children = children;
        self
    }

    /// Append one child subtree the caller already holds.
    ///
    /// Handing back the same `Arc` a previous frame used is what lets the
    /// engine skip re-placing that subtree (`Arc::ptr_eq` proves it is
    /// unchanged). Rebuilding an identical subtree with [`ViewNode::child`]
    /// instead is always correct, only slower.
    #[must_use]
    pub fn child_shared(mut self, child: Arc<ViewNode>) -> Self {
        self.children.push(child);
        self
    }

    /// Declare interactions and the semantics they require.
    ///
    /// A focusable **region** ([`Role::is_region`]) that still wears the
    /// default figure takes [`FocusFigure::Border`] here: a closed ring
    /// inside its own edge, as VS Code outlines a focused view that has no
    /// caret. A figure declared after this call still wins, which is how a
    /// code view that marks focus with its caret says
    /// [`FocusFigure::Quiet`].
    #[must_use]
    pub fn interactive(
        mut self,
        role: Role,
        label: impl Into<String>,
        intents: &[Interaction],
    ) -> Self {
        if role.is_region()
            && intents.contains(&Interaction::Focus)
            && self.semantics.focus_figure.is_default()
        {
            self.semantics.focus_figure = FocusFigure::Border;
        }
        self.semantics.role = Some(role);
        self.semantics.label = Some(label.into());
        self.interactions = intents.to_vec();
        self
    }

    /// Declare the **shape** keyboard focus takes on this node.
    ///
    /// Chainable counterpart to writing `semantics.focus_figure` directly,
    /// so a component built in expression position can state its figure at
    /// the point it declares its interactions rather than needing a `let
    /// mut` binding to reach back into. Omitting it leaves
    /// [`FocusFigure::BarUnder`], which is the operator's preferred figure —
    /// see [`FocusFigure`] for which control wears which.
    #[must_use]
    pub fn with_focus_figure(mut self, figure: FocusFigure) -> Self {
        self.semantics.focus_figure = figure;
        self
    }

    /// Declare **whose** rect this node's focus figure is drawn on.
    ///
    /// Chainable counterpart to writing `semantics.focus_shown_on` directly,
    /// for the same reason as [`Self::with_focus_figure`].
    #[must_use]
    pub fn with_focus_run(mut self) -> Self {
        self.semantics.focus_run = true;
        self
    }

    /// Declare that a pointer press leaves this control's focus indicator
    /// hidden until a key. See [`Semantics::focus_quiet_on_press`].
    #[must_use]
    pub fn with_focus_quiet_on_press(mut self) -> Self {
        self.semantics.focus_quiet_on_press = true;
        self
    }

    /// Declare that this control owns the text inside it, so no selection
    /// anchors there. See [`Semantics::owns_its_text`].
    #[must_use]
    pub fn owning_its_text(mut self) -> Self {
        self.semantics.owns_its_text = true;
        self
    }

    /// Chainable counterpart to writing `semantics.focus_shown_on` directly,
    #[must_use]
    pub fn with_focus_shown_on(mut self, shown_on: FocusShownOn) -> Self {
        self.semantics.focus_shown_on = shown_on;
        self
    }

    /// Replace the semantics.
    #[must_use]
    pub fn with_semantics(mut self, semantics: Semantics) -> Self {
        self.semantics = semantics;
        self
    }

    /// Name a transition definition.
    #[must_use]
    pub fn with_transition(mut self, name: impl Into<String>) -> Self {
        self.transition = Some(TransitionRef::new(name));
        self
    }

    /// Mark this node as hosting a deliberately endless animation.
    #[must_use]
    pub fn with_ambient(mut self, ambient: bool) -> Self {
        self.ambient = ambient;
        self
    }

    /// Declare this node's [`Behaviour`]: what an event on it means, and
    /// when it fires.
    #[must_use]
    pub fn with_behaviour(mut self, behaviour: Behaviour) -> Self {
        self.behaviour = Some(behaviour);
        self
    }

    /// Claim raw keyboard delivery: while focus sits inside this node,
    /// matching key events reach it verbatim, ahead of the binding table.
    /// See [`Self::raw_claim`].
    #[must_use]
    pub fn with_raw_claim(mut self) -> Self {
        self.raw_claim = true;
        self
    }

    /// Declare one key binding on this node. See [`Self::bindings`].
    #[must_use]
    pub fn with_binding(mut self, binding: Binding) -> Self {
        self.bindings.push(binding);
        self
    }

    /// Declare this node an engagement group ([`Reveal::Group`]) and add
    /// [`Interaction::Hover`] if it is missing, which a group needs so the
    /// pointer over its own background engages it.
    ///
    /// A node that declares an interaction needs a role and a label
    /// (`tree::validate`), so give the group both.
    #[must_use]
    pub fn reveal_group(mut self) -> Self {
        self.reveal = Reveal::Group;
        if !self.interactions.contains(&Interaction::Hover) {
            self.interactions.push(Interaction::Hover);
        }
        self
    }

    /// Show this node, and everything under it, only while its nearest
    /// enclosing engagement group is engaged ([`Reveal::WithGroup`]).
    #[must_use]
    pub fn revealed_with_group(mut self) -> Self {
        self.reveal = Reveal::WithGroup;
        self
    }

    /// Whether this node declares any interaction.
    #[must_use]
    pub fn is_interactive(&self) -> bool {
        !self.interactions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Behaviour, Constraints, Intent, Interaction, NodeKind, Phase, Role, ViewNode};
    use crate::input::KeyCode;
    use crate::keymap::binding::{Binding, Owner};
    use crate::keymap::chord::Chord;
    use crate::keymap::command::CommandName;
    use crate::keymap::scope::Scope;
    use crate::testing::gap;
    use crate::tree::props::Props;

    /// A focusable region wears a ring inside its edge; a region that takes
    /// no focus, a control, and a figure declared after the call keep
    /// theirs.
    #[test]
    fn a_focusable_region_wears_the_border() {
        use super::FocusFigure;
        let figure = |role: Role, intents: &[Interaction]| {
            ViewNode::new(NodeKind::Stack, "n")
                .interactive(role, "n", intents)
                .semantics
                .focus_figure
        };
        let focus = [Interaction::Focus, Interaction::Key];
        assert_eq!(figure(Role::Pane, &focus), FocusFigure::Border);
        assert_eq!(figure(Role::Scroll, &focus), FocusFigure::Border);
        assert_eq!(
            figure(Role::Pane, &[Interaction::Drag, Interaction::Click]),
            FocusFigure::BarUnder,
            "a region that takes no focus declares nothing"
        );
        assert_eq!(figure(Role::Button, &focus), FocusFigure::BarUnder);
        let quiet = ViewNode::new(NodeKind::Scroll, "code")
            .interactive(Role::Scroll, "code", &focus)
            .with_focus_figure(FocusFigure::Quiet);
        assert_eq!(quiet.semantics.focus_figure, FocusFigure::Quiet);
        let sides = ViewNode::new(NodeKind::Stack, "well")
            .with_focus_figure(FocusFigure::Sides)
            .interactive(Role::Pane, "well", &focus);
        assert_eq!(
            sides.semantics.focus_figure,
            FocusFigure::Sides,
            "a figure declared first is not the default, so it stays"
        );
    }

    /// The wire form is the shape a Lua table produces: declared keys only.
    #[test]
    fn a_bare_node_serializes_to_two_keys() {
        let node = ViewNode::new(NodeKind::Stack, "root");
        let json = serde_json::to_string(&node).unwrap();
        assert_eq!(json, r#"{"kind":"stack","key":"root"}"#);
    }

    #[test]
    fn a_populated_tree_round_trips() {
        let tree = ViewNode::new(NodeKind::Stack, "root")
            .with_props(Props {
                spacing: gap(8.0),
                ..Props::default()
            })
            .child(ViewNode::new(NodeKind::Text, "title").with_props(Props {
                text: Some("Fibers".into()),
                ..Props::default()
            }))
            .child(ViewNode::new(NodeKind::Input, "filter").interactive(
                Role::TextInput,
                "Filter fibers",
                &[Interaction::Focus, Interaction::TextEdit],
            ));
        let json = serde_json::to_string(&tree).unwrap();
        let back: ViewNode = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tree);
    }

    #[test]
    fn unknown_node_fields_are_refused() {
        let err = serde_json::from_str::<ViewNode>(r#"{"kind":"stack","key":"a","kids":[]}"#)
            .unwrap_err();
        assert!(err.to_string().contains("kids"), "{err}");
    }

    /// `NodeKind` is a closed thirteen-variant enum with
    /// `#[serde(rename_all = "lowercase")]`, so a kind name outside the
    /// thirteen is unrepresentable in Rust and is refused here, at the
    /// deserialization boundary, before a tree exists for
    /// `crate::tree::validate` to walk. That is why `Violation` carries no
    /// `UnknownKind` variant: one would be dead code, since nothing can ever
    /// construct a `ViewNode` whose `kind` holds such a value for `validate`
    /// to see (`specs/003-petra-layout-engine/tasks.md`, T009).
    #[test]
    fn an_unknown_node_kind_is_refused_at_deserialization() {
        let err = serde_json::from_str::<ViewNode>(r#"{"kind":"widget","key":"a"}"#).unwrap_err();
        assert!(err.to_string().contains("widget"), "{err}");
    }

    #[test]
    fn custom_roles_carry_their_name() {
        assert_eq!(Role::Button.as_wire(), "button");
        assert_eq!(Role::Custom("gutter".into()).as_wire(), "custom:gutter");
        assert_eq!(
            Role::parse("custom:gutter"),
            Ok(Role::Custom("gutter".into()))
        );
        assert!(Role::parse("custom:").is_err());
        assert!(Role::parse("widget").is_err());
    }

    /// `as_wire` and `parse` are two hand-written halves of one table. This is
    /// what stops them drifting: every name in `ROLE_NAMES` must parse, and
    /// every parse must print back to the same name.
    #[test]
    fn role_names_round_trip() {
        for name in super::ROLE_NAMES {
            let role = Role::parse(name).unwrap_or_else(|_| panic!("{name} must parse"));
            assert_eq!(&role.as_wire(), name);
            assert_eq!(role.builtin_name(), Some(*name));
        }
        assert_eq!(super::ROLE_NAMES.len(), 22);
        assert!(Role::Custom("x".into()).builtin_name().is_none());
    }

    #[test]
    fn min_beats_max_when_they_contradict() {
        let c = Constraints {
            horizontal: super::AxisConstraint {
                min: Some(50.0),
                max: Some(10.0),
                priority: 0,
            },
            vertical: super::AxisConstraint::default(),
        };
        assert_eq!(c.horizontal.clamp(30.0), 50.0);
    }

    #[test]
    fn container_kinds_are_the_six_that_place_children() {
        let containers: Vec<&str> = [
            NodeKind::Stack,
            NodeKind::Grid,
            NodeKind::Overlay,
            NodeKind::Scroll,
            NodeKind::Collection,
            NodeKind::Surface,
            NodeKind::Text,
            NodeKind::Image,
            NodeKind::Input,
            NodeKind::Spacer,
            NodeKind::Separator,
            NodeKind::Custom,
            NodeKind::Canvas,
        ]
        .into_iter()
        .filter(|k| k.is_container())
        .map(NodeKind::as_str)
        .collect();
        assert_eq!(
            containers,
            [
                "stack",
                "grid",
                "overlay",
                "scroll",
                "collection",
                "surface"
            ]
        );
    }

    /// `canvas` is its own wire name, distinct from `custom`.
    ///
    /// `contracts/draw-list.md` §7 turns on this string: a driver response,
    /// the semantic tree and the undrawn report all name which kind is on
    /// screen from it, and if a canvas printed as `custom` every one of them
    /// would describe a digest-visible picture as a digest-blind one.
    #[test]
    fn a_canvas_is_a_second_kind_beside_custom_and_says_so() {
        assert_eq!(NodeKind::Canvas.as_str(), "canvas");
        assert_ne!(NodeKind::Canvas, NodeKind::Custom);
        assert_ne!(NodeKind::Canvas.as_str(), NodeKind::Custom.as_str());
        assert!(!NodeKind::Canvas.is_container(), "a canvas places no child");
        let node: ViewNode = serde_json::from_str(r#"{"kind":"canvas","key":"plot"}"#).unwrap();
        assert_eq!(node.kind, NodeKind::Canvas);
        assert_eq!(
            serde_json::to_string(&ViewNode::new(NodeKind::Canvas, "plot")).unwrap(),
            r#"{"kind":"canvas","key":"plot"}"#
        );
    }

    /// `child_shared` attaches the caller's own allocation, not a copy of it
    /// — that identity is what lets the engine skip re-placing an unchanged
    /// subtree (`Arc::ptr_eq` against what the previous frame placed).
    #[test]
    fn child_shared_attaches_the_same_allocation() {
        let shared = Arc::new(ViewNode::new(NodeKind::Text, "title"));
        let node = ViewNode::new(NodeKind::Stack, "root").child_shared(Arc::clone(&shared));
        assert!(Arc::ptr_eq(&shared, &node.children[0]));
    }

    /// `child` always builds a fresh `Arc`, even for an identical subtree.
    /// This pins the false-negative behaviour as intended: a host that does
    /// not opt into sharing gets a correct but non-reusable subtree, never a
    /// wrongly-reused one.
    #[test]
    fn child_does_not_share_across_two_builds() {
        let a =
            ViewNode::new(NodeKind::Stack, "root").child(ViewNode::new(NodeKind::Text, "title"));
        let b =
            ViewNode::new(NodeKind::Stack, "root").child(ViewNode::new(NodeKind::Text, "title"));
        assert!(!Arc::ptr_eq(&a.children[0], &b.children[0]));
    }

    /// `behaviour` is absent from the wire by default, so it costs nothing
    /// on the 780 call sites that never set it.
    #[test]
    fn a_node_with_no_behaviour_carries_no_behaviour_key() {
        let node = ViewNode::new(NodeKind::Text, "label");
        assert_eq!(node.behaviour, None);
        let json = serde_json::to_string(&node).unwrap();
        assert!(!json.contains("behaviour"), "{json}");
    }

    /// Every `Intent`/`Phase` pairing round-trips through JSON with the
    /// exact wire strings the contract freezes, hyphens included.
    #[test]
    fn behaviour_round_trips() {
        let cases = [
            (
                Intent::Activate,
                Phase::OnRelease,
                r#""activate""#,
                r#""on-release""#,
            ),
            (
                Intent::Toggle,
                Phase::OnPress,
                r#""toggle""#,
                r#""on-press""#,
            ),
            (
                Intent::Select,
                Phase::OnRelease,
                r#""select""#,
                r#""on-release""#,
            ),
            (
                Intent::Adjust,
                Phase::OnChange,
                r#""adjust""#,
                r#""on-change""#,
            ),
        ];
        for (intent, phase, intent_wire, phase_wire) in cases {
            let node =
                ViewNode::new(NodeKind::Text, "n").with_behaviour(Behaviour { intent, phase });
            let json = serde_json::to_string(&node).unwrap();
            assert!(
                json.contains(&format!(r#""intent":{intent_wire}"#)),
                "{json}"
            );
            assert!(json.contains(&format!(r#""phase":{phase_wire}"#)), "{json}");
            let back: ViewNode = serde_json::from_str(&json).unwrap();
            assert_eq!(back, node);
            assert_eq!(back.behaviour, Some(Behaviour { intent, phase }));
        }
    }

    /// A misspelled or invented member of either vocabulary is a compile
    /// error for a Rust author and a deserialization error on the wire —
    /// never a silent no-op. This is the wire half of that guarantee.
    #[test]
    fn an_unknown_intent_or_phase_name_is_refused() {
        let bad_intent = serde_json::from_str::<ViewNode>(
            r#"{"kind":"text","key":"n","behaviour":{"intent":"navigate","phase":"on-release"}}"#,
        )
        .unwrap_err();
        assert!(bad_intent.to_string().contains("navigate"), "{bad_intent}");

        let bad_phase = serde_json::from_str::<ViewNode>(
            r#"{"kind":"text","key":"n","behaviour":{"intent":"activate","phase":"pressed"}}"#,
        )
        .unwrap_err();
        assert!(bad_phase.to_string().contains("pressed"), "{bad_phase}");
    }

    /// `raw_claim` is absent from the wire when unset, present and `true`
    /// when declared, and round-trips either way.
    #[test]
    fn raw_claim_round_trips() {
        let plain = ViewNode::new(NodeKind::Custom, "term");
        assert!(!plain.raw_claim);
        assert!(!serde_json::to_string(&plain).unwrap().contains("raw_claim"));

        let claimed = ViewNode::new(NodeKind::Custom, "term").with_raw_claim();
        let json = serde_json::to_string(&claimed).unwrap();
        assert!(json.contains(r#""raw_claim":true"#), "{json}");
        let back: ViewNode = serde_json::from_str(&json).unwrap();
        assert_eq!(back, claimed);
        assert!(back.raw_claim);
    }

    /// `bindings` is absent from the wire when a node declares none, and
    /// round-trips through JSON when it does — a global-scope binding and a
    /// subtree-scope one together, so both `Scope` shapes are exercised.
    #[test]
    fn bindings_on_a_view_node_round_trip() {
        let plain = ViewNode::new(NodeKind::Text, "n");
        assert!(plain.bindings.is_empty());
        assert!(!serde_json::to_string(&plain).unwrap().contains("bindings"));

        let global = Binding::new(
            vec![Chord {
                key: KeyCode::Char('k'),
                modifiers: crate::input::Modifiers {
                    ctrl: true,
                    ..crate::input::Modifiers::NONE
                },
            }],
            CommandName::builtin("save"),
            Scope::Global,
            Owner::Operator,
        )
        .unwrap();
        let subtree = Binding::new(
            vec![Chord::bare(KeyCode::Char('j'))],
            CommandName::scoped("vim-motions", "down"),
            Scope::Subtree {
                root: "panel:1".to_owned(),
            },
            Owner::Plugin("vim-motions".to_owned()),
        )
        .unwrap();

        let node = ViewNode::new(NodeKind::Custom, "panel")
            .with_binding(global.clone())
            .with_binding(subtree.clone());
        assert_eq!(node.bindings, vec![global, subtree]);

        let json = serde_json::to_string(&node).unwrap();
        assert!(json.contains("bindings"), "{json}");
        let back: ViewNode = serde_json::from_str(&json).unwrap();
        assert_eq!(back, node);
    }
}

/// Bounded proofs over this module. See
/// `.agents/notes/proposed/testing/2026-08-30-kani-bounded-verification.md`.
#[cfg(kani)]
mod proofs {
    use super::AxisConstraint;

    /// When both bounds are set and do not contradict (`min <= max`),
    /// `clamp` always returns a value inside `[min, max]`, for every input
    /// value including NaN and the infinities. `clamp` leans on
    /// `f32::min`/`f32::max`'s NaN-is-not-preferred semantics to get this
    /// without an explicit `is_nan` check, which is exactly the kind of
    /// interaction a sampler is unlikely to hit.
    #[kani::proof]
    fn clamp_stays_within_noncontradictory_bounds() {
        let min: f32 = kani::any();
        let max: f32 = kani::any();
        kani::assume(min.is_finite() && max.is_finite() && min <= max);
        let value: f32 = kani::any();
        let c = AxisConstraint {
            min: Some(min),
            max: Some(max),
            priority: 0,
        };
        let out = c.clamp(value);
        assert!(out.is_finite());
        assert!(out >= min && out <= max);
    }

    /// When the two bounds contradict (`min > max`), `clamp` returns `min`
    /// for every input value: the declared minimum always wins, which is
    /// exactly what the doc comment on `clamp` claims in prose.
    #[kani::proof]
    fn clamp_prefers_min_when_bounds_contradict() {
        let min: f32 = kani::any();
        let max: f32 = kani::any();
        kani::assume(min.is_finite() && max.is_finite() && min > max);
        let value: f32 = kani::any();
        let c = AxisConstraint {
            min: Some(min),
            max: Some(max),
            priority: 0,
        };
        assert_eq!(c.clamp(value), min);
    }
}
