//! `field` — Carbon Text input (slice-e).
//!
//! Two styles: **Default** (this module's default constructors) and **Fluid**.
//! Default `field()` is a single `Input` of height [`SIZE_MD`] (40). Carbon's
//! label-above anatomy lives on [`field_labeled`], not on `field()`, because
//! `tests.rs` (`a_field_is_as_tall_as_size_md`) places `/root/name` and
//! asserts that rect is 40 tall. A label+input wrapper would be taller.
//!
//! [`field_password`] is the visibility-toggle well. Hidden text paints as
//! bullets (`layout::paint_content_of` reads `semantics.value == "password"`)
//! while `props.text` keeps the secret. The toggle is the word Show or Hide.
//! Focus geometry is host-owned; this file does not paint a ring.

use std::sync::Arc;

use super::icon::{IconMark, IconTone, icon_toned};
use super::kit;
use super::stack;
use super::text::text;
use super::tokens::{
    BORDER_STRONG, BORDER_SUBTLE, ICON_DISABLED, LINK_PRIMARY, SIZE_MD, SPACING_02, SPACING_03,
    SPACING_04, SUPPORT_ERROR, SUPPORT_WARNING, SURFACE_RAISED, TEXT_MUTED, TEXT_PRIMARY,
    TYPOGRAPHY_BODY, t,
};
use crate::geom::{Align, Axis};
use crate::tree::{
    AxisConstraint, Behaviour, Constraints, FocusFigure, FocusShownOn, InsetRefs, Intent,
    Interaction, Key, NodeKind, Phase, Props, Role, TextCursor, ViewNode,
};

/// What an editable text input declares.
///
/// `Click` is in the list because **a person reaches a field by clicking
/// it**. `hit_test` aims a press at `Interaction::Click`, and the host seats
/// keyboard focus only on a `Route::Pointer`; an input that declared
/// `Focus, Key, TextEdit` and no `Click` was therefore invisible to the
/// pointer. It could be Tab-ed to and driven by `Action::Focus`, which is why
/// three green tests missed it, and it could not be clicked into, which is
/// all an operator ever tries. `Click` does not make the field activate on
/// Enter: it already declares `Key`, so `route_above` was routing Enter to it
/// before this.
///
/// Shared with [`super::search`] and [`super::number_input`], which build the
/// same `NodeKind::Input` leaf and drifted from this list once already.
pub(super) const EDITABLE_TEXT_INTENTS: &[Interaction] = &[
    Interaction::Focus,
    Interaction::Click,
    Interaction::Key,
    Interaction::TextEdit,
];

/// Carbon Default sm. `tokens` only ships [`SIZE_MD`] (md / 40).
const SIZE_SM: f32 = 32.0;
/// Carbon Default lg.
const SIZE_LG: f32 = 48.0;
/// Carbon Fluid `min-block-size`. `pub(super)` so
/// [`super::date_picker::date_picker_fluid`] pins the one fluid height
/// against this constant rather than re-spelling `64.0` (one home per fact).
pub(super) const SIZE_FLUID: f32 = 64.0;

/// How one input well is finished.
#[derive(Clone, Copy)]
enum FieldChrome {
    /// Editable Default-style well: a fill and a bottom rule.
    Enabled,
    /// Invalid: same fill, a [`SUPPORT_ERROR`] outline on all four sides.
    Invalid,
    /// Warning: same fill, a [`SUPPORT_WARNING`] outline on all four sides.
    Warning,
    /// Readable, not editable. Keeps Focus; drops Key and TextEdit. No fill,
    /// a subtle bottom rule.
    ReadOnly,
    /// Fluid inner input. The wrapper is the well; this node has no fill.
    Nested,
}

/// Bind Carbon's field chrome onto `props`: the well every text-shaped
/// control in this library shares.
///
/// **A fill and a bottom rule, and nothing on the other three sides.** This
/// is `_text-input.scss`'s `.cds--text-input` — `background-color: $field`,
/// `border-block-end: 1px solid $border-strong` — and `_search.scss` and
/// `_number-input.scss` say the same of their wells (slice-e "Text input",
/// slice-d "Search", "Number input"). Square corners: Carbon's field has no
/// radius. Until 2026-09-04 every one of those wells drew a full
/// [`BORDER_SUBTLE`] box with a 2-unit radius, because a box was the only
/// edge the painter could draw, and the operator called all five rows "not
/// Carbon style" in one breath. `border-bottom` is the slot that exists so
/// this function can say what Carbon says.
///
/// `pub(super)` so [`super::search`] and [`super::number_input`] bind the
/// same three lines rather than three copies of them that drift; the
/// editable-intent list already went that way once
/// ([`EDITABLE_TEXT_INTENTS`]).
pub(super) fn bind_field_chrome(props: &mut Props) {
    props.tokens.insert("background".into(), t(SURFACE_RAISED));
    props
        .tokens
        .insert("border-bottom".into(), t(BORDER_STRONG));
    // The disabled edge: Carbon's disabled field rules take `$icon-disabled`
    // on the well's rule (the checkbox's `_checkbox.scss` quote in
    // `controls::empty_mark` is the same substitution at the same alpha), and
    // the rule is the field's whole boundary — fading it is the one part of
    // a disabled well that changes visibly besides its label. Shared here
    // for the same reason the resting pair is: five components own this
    // well.
    props
        .tokens
        .insert("border-bottom@disabled".into(), t(ICON_DISABLED));
}

/// The invalid or warning dressing on a form well's `props`: the house
/// fill with [`SUPPORT_ERROR`] or [`SUPPORT_WARNING`] on all four sides in
/// place of the resting bottom rule.
///
/// One home for the state hue every form-family well wears (FR-019). The
/// outline **replaces** the resting rule rather than stacking on it — the
/// `border-bottom` [`bind_field_chrome`] laid down is removed here — because
/// Carbon's invalid field is one 2px box and a red box over a grey underline
/// draws two boundaries in two hues. Never the accent: the accent is the
/// focus ring, and a state well in the accent is indistinguishable from a
/// focused one.
pub(super) fn bind_validation_chrome(props: &mut Props, support: &str) {
    props.tokens.insert("background".into(), t(SURFACE_RAISED));
    props.tokens.insert("border".into(), t(support));
    props.tokens.remove("border-bottom");
}

/// The shape of every `*_invalid` / `*_warning` constructor over a
/// form-family column (FR-019): the column [`labeled`] or the component's
/// own `labelled` builds, its `"field"` child dressed in `support`'s
/// chrome, and the shared helper row below it.
///
/// The field keeps the key and depth it has in the resting form, so a value
/// that moves from warn to legal does not re-key the node under the
/// operator's cursor. Where the well carries its underline as a `"rule"`
/// child ([`super::list_box::list_box_field`]'s well) rather than as
/// `border-bottom`, that child is recoloured to `support` too: one hue on
/// the boundary, whichever mechanism draws it, and never a layout change —
/// removing the child would move the row above it.
///
/// Children are shared nodes ([`Arc`]), so the dressing goes through
/// `Arc::get_mut`, which is safe here because this runs on the column's own
/// construction path before anything can share it — and loud if that ever
/// stops being true.
pub(super) fn validated_column(mut column: ViewNode, support: &str, helper: ViewNode) -> ViewNode {
    let field = column
        .children
        .iter_mut()
        .find(|c| c.key.as_str() == "field")
        .unwrap_or_else(|| panic!("a validated form column must carry a child keyed \"field\""));
    let field = Arc::get_mut(field)
        .expect("a validated column's field child is uniquely owned at construction");
    bind_validation_chrome(&mut field.props, support);
    if let Some(rule) = field.children.iter_mut().find(|c| c.key.as_str() == "rule") {
        let rule =
            Arc::get_mut(rule).expect("a field's rule child is uniquely owned at construction");
        rule.props.tokens.insert("background".into(), t(support));
    }
    column.children.push(Arc::new(helper));
    column
}

/// A muted label above `control`, Carbon's `.cds--label` (slice-e "Text
/// input": `$text-secondary`, `margin-bottom: 8px`).
///
/// The one label shape every form control in the inventory shares, so it is
/// one function and not one per control. `key` names the wrapper; the
/// control keeps the key it was built with, and a route to the control
/// still names the wrapper's key in its path, so a page matching with
/// `path_has` on either works.
///
/// The wrapper has no role: it must not steal the control's.
#[must_use]
pub fn labeled(key: impl Into<Key>, label: impl Into<String>, control: ViewNode) -> ViewNode {
    let mut node = stack(
        key,
        Axis::Vertical,
        Some(SPACING_03),
        vec![muted_label("label", label), control],
    );
    // A vertical stack's cross axis is the width. Stretch passes a caller's
    // width down to the control, so a labelled field fills its column the
    // way a bare one does under `filled_body`.
    node.props.align = Some(Align::Stretch);
    node
}

/// An editable text field — Carbon Default, size md (40).
///
/// `label` fills both the placeholder shown in the empty box and the
/// accessible name announced for it — a `field` has no separate label
/// element, so the one string an author supplies is both, and there is no
/// path that constructs a `field` with one but not the other. Visible
/// label-above anatomy is [`field_labeled`].
///
/// # The well: a fill and a bottom rule
///
/// A field drew a `text.muted` box until 2026-08-25 — the same tone as the
/// placeholder text inside it, which is the specific way an outlined field
/// reads badly: the frame and the content are the same weight, and the frame
/// is longer. It then drew a [`BORDER_SUBTLE`] box with a 2-unit radius
/// until 2026-09-04, because that was the only edge the painter had, and the
/// operator called it "not IBM Carbon style" twice.
///
/// Carbon's field is [`bind_field_chrome`]: `$field` under a
/// `1px solid $border-strong` bottom rule, square, and nothing on the other
/// three sides. The fill is [`SURFACE_RAISED`] — `field-01` is `layer-01` by
/// definition (`FIELD_TOKENS` in `crate::token::shipped`), and `surface.raised`
/// is the name [`super::on_layer`] knows how to reseat — and the rule is
/// [`BORDER_STRONG`] through the `border-bottom` slot. The one-layer step
/// alone is 1.26:1 in dark and 1.12:1 in light, under SC 1.4.11's 3:1, which
/// is why the rule is there: it is the edge that identifies the control.
///
/// Keyboard focus on a field is two vertical bars hugging the left and
/// right, not the underline buttons get. The field declares that
/// ([`FocusFigure::Hug`]); the geometry is `FocusRing::hugs`, and the host
/// paints it. This file does not paint a focus ring. Carbon's is a 2px
/// outline on all four sides; that is the host's figure to change, not
/// this file's.
///
/// `NodeKind::Input` is a leaf kind, so unlike [`super::button`] it carries
/// no padding (`Props.padding` is refused on a leaf,
/// `crate::tree::validate::Violation::PaddingOnLeafKind`) — but a paint
/// slot is not a child, so the corner radius still applies directly to the
/// field's own rect. The text inset lives in the painter (`spacing-04`
/// horizontal, vertically centred) because that is the only place a leaf
/// has a chrome rect and a content origin as two different things.
pub fn field(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    input_field(key, label, SIZE_MD, FieldChrome::Enabled)
}

/// Register row #510. A text well with a Show / Hide toggle inside the
/// trailing edge.
///
/// `visible` false sets the input's `semantics.value` to `"password"`,
/// which is what the painter masks. `visible` true sets `"password-shown"`
/// and the painter draws `props.text`. The secret stays in `props.text`
/// either way. `value` is the current contents. An empty value paints the
/// placeholder, which is not masked.
pub fn field_password(
    key: impl Into<Key>,
    label: impl Into<String>,
    visible: bool,
    value: impl Into<String>,
) -> ViewNode {
    let label = label.into();
    let value = value.into();
    let mut input = input_field("input", label.clone(), SIZE_MD, FieldChrome::Nested);
    if !value.is_empty() {
        input = valued(input, value);
    }
    input.semantics.value = Some(
        if visible {
            "password-shown"
        } else {
            "password"
        }
        .into(),
    );
    input.semantics.focus_figure = FocusFigure::Sides;
    input.semantics.focus_shown_on = FocusShownOn::OnWell;

    let word = if visible { "Hide" } else { "Show" };
    let mut caption = text("label", word);
    caption
        .props
        .tokens
        .insert("foreground".into(), t(LINK_PRIMARY));
    let mut toggle = stack("toggle", Axis::Horizontal, None, vec![caption]);
    toggle.props.align = Some(Align::Center);
    toggle.props.padding = Some(InsetRefs {
        left: Some(t(SPACING_03)),
        right: Some(t(SPACING_03)),
        ..InsetRefs::default()
    });
    let toggle = toggle
        .interactive(
            Role::Button,
            word,
            &[Interaction::Focus, Interaction::Click, Interaction::Hover],
        )
        .with_behaviour(Behaviour {
            intent: Intent::Toggle,
            phase: Phase::OnRelease,
        });

    let mut well = stack(key, Axis::Horizontal, None, vec![input, toggle]);
    well.props.align = Some(Align::Center);
    bind_field_chrome(&mut well.props);
    well.semantics.focus_figure = FocusFigure::Sides;
    well.semantics.focus_shown_on = FocusShownOn::Well;
    well.semantics.label = Some(label);
    well.constraints.vertical.min = Some(SIZE_MD);
    well
}

/// Carbon Default, size sm (32).
pub fn field_sm(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    input_field(key, label, SIZE_SM, FieldChrome::Enabled)
}

/// Carbon Default, size lg (48).
pub fn field_lg(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    input_field(key, label, SIZE_LG, FieldChrome::Enabled)
}

/// Carbon Fluid: 64 tall, label stacked inside the well.
///
/// The wrapper is the 64-unit well (fill + edge). The inner `Input` holds
/// `Role::TextInput`; the wrapper does not steal it. Focus shows on the
/// wrapper: the wrapper is the hull ([`FocusFigure::Hug`]) and the input
/// says so ([`FocusFigure::HugWell`]), which is Carbon's 2px focus border
/// on `.cds--text-input--fluid` and not on the `<input>`.
///
/// The label sits in a cell padded [`SPACING_04`] on its leading edge: the
/// column the Input paints its text in (`text_inset_x` in the adapter), so
/// the label lines up with the value it names. The wrapper takes
/// [`SPACING_04`] on top, the nearest ramp step to Carbon Fluid's 13 (the
/// same step [`super::date_picker::date_picker_fluid`] takes). Until
/// 2026-12-13 the label sat flush on the well's top-left corner, 12 left of
/// the value and touching the well's top edge.
pub fn field_fluid(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    let label = label.into();
    let mut cell = stack(
        "label-cell",
        Axis::Horizontal,
        None,
        vec![muted_label("label", label.clone())],
    );
    cell.props.padding = Some(InsetRefs {
        left: Some(t(SPACING_04)),
        ..InsetRefs::default()
    });
    let mut node = stack(
        key,
        Axis::Vertical,
        Some(SPACING_02),
        vec![cell, input_field("input", label, 0.0, FieldChrome::Nested)],
    );
    node.props.padding = Some(InsetRefs {
        top: Some(t(SPACING_04)),
        ..InsetRefs::default()
    });
    bind_field_chrome(&mut node.props);
    node.semantics.focus_figure = FocusFigure::Sides;
    node.semantics.focus_shown_on = FocusShownOn::Well;
    node.constraints.vertical.min = Some(SIZE_FLUID);
    node
}

/// Carbon Default anatomy: muted label above a md Input.
///
/// [`labeled`] over [`field`]. The wrapper has no role. The `"input"` child
/// is the interactive `Role::TextInput` node, 40 tall.
///
/// The label is also the placeholder. Reasonable when the label is the only
/// thing there is to say; the word then appears twice, once above the well
/// and once inside it. [`hinted`] is what puts something else inside.
pub fn field_labeled(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    let label = label.into();
    labeled(
        key,
        label.clone(),
        input_field("input", label, SIZE_MD, FieldChrome::Enabled),
    )
}

/// Carbon Default anatomy with a required marker: muted label, a `*` text
/// child, and a md Input whose accessible name is `{label} (required)`.
///
/// A bare [`field`] is a leaf `Input` and cannot carry a text child, so the
/// required form is this labelled wrapper rather than a `required: bool` on
/// [`field`]. Colour is not a channel: the star is a character, the
/// accessible name says the word, and [`crate::tree::Semantics::required`]
/// is set on both the wrapper and the input.
pub fn field_required(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    let label = label.into();
    let accessible = format!("{label} (required)");
    let mut mark = text("required-mark", "*");
    mark.props
        .tokens
        .insert("foreground".into(), t(TEXT_PRIMARY));
    let mut label_row = stack(
        "label-row",
        Axis::Horizontal,
        Some(SPACING_02),
        vec![muted_label("label", label.clone()), mark],
    );
    label_row.props.align = Some(Align::Center);
    let mut input = input_field("input", label, SIZE_MD, FieldChrome::Enabled);
    input.semantics.label = Some(accessible);
    input.semantics.required = true;
    let mut node = stack(
        key,
        Axis::Vertical,
        Some(SPACING_03),
        vec![label_row, input],
    );
    node.props.align = Some(Align::Stretch);
    node.semantics.required = true;
    node
}

/// Invalid Default input plus a label-adjacent helper.
///
/// Colour is not the only channel: the Input outline is [`SUPPORT_ERROR`]
/// on all four sides (Carbon's invalid field is a 2px `$support-error`
/// outline, slice-e; this painter's edge is one unit) **and**
/// [`invalid_helper`] carries `Invalid: {message}` in [`TEXT_PRIMARY`]
/// beside an [`IconMark::ErrorFilled`] glyph. Against
/// [`field_warning`] that is two non-colour channels — word and silhouette
/// — which is the pair spec 008 T039 asserts (FR-018/FR-020).
pub fn field_invalid(
    key: impl Into<Key>,
    label: impl Into<String>,
    message: impl Into<String>,
) -> ViewNode {
    field_validated(key, label, Some(message.into()))
}

/// Warning Default input plus a label-adjacent helper.
///
/// Colour is not the only channel: the Input outline is [`SUPPORT_WARNING`]
/// on all four sides (Carbon's warn field is a 2px `$support-warning`
/// outline, the same anatomy as invalid; this painter's edge is one unit),
/// and [`warning_helper`] carries `Warning: {message}` in [`TEXT_PRIMARY`]
/// beside an [`IconMark::WarningAltFilled`] glyph — the triangle-with-bang
/// that pairs with [`field_invalid`]'s [`IconMark::ErrorFilled`]
/// circle-with-slash the way Carbon pairs `WarningAltFilled` with
/// `WarningFilled` through `useNormalizedInputProps` (FR-018). The operator
/// is red-green colour blind; a yellow edge on its own is not a channel he
/// can read.
///
/// The well sits at `{key}/input`, the same depth as [`field_invalid`], so
/// a value that moves from warn to legal does not re-key the node under the
/// cursor.
pub fn field_warning(
    key: impl Into<Key>,
    label: impl Into<String>,
    message: impl Into<String>,
) -> ViewNode {
    let mut children = vec![input_field("input", label, SIZE_MD, FieldChrome::Warning)];
    children.push(warning_helper(message));
    let mut node = stack(key, Axis::Vertical, Some(SPACING_02), children);
    node.props.align = Some(Align::Stretch);
    node
}

/// A Default input plus a muted description line under it (T036).
///
/// Same shape as [`field_warning`] with [`kit::description`] in place of
/// [`warning_helper`]: the well sits at `{key}/input`, the same depth as
/// every other field variant, so a value that gains or loses a description
/// does not re-key the node under the cursor. Position matches Carbon's own
/// TextInput anatomy (`.agents/research/08-25-2026/Carbon-Component-Inventory/
/// slice-e.md:185`: helper text sits below the field, not between the label
/// and it) rather than File uploader's Description-above-the-control
/// placement, which is specific to that component's own anatomy.
pub fn field_described(
    key: impl Into<Key>,
    label: impl Into<String>,
    description: impl Into<String>,
) -> ViewNode {
    let description = description.into();
    let children = vec![
        input_field("input", label, SIZE_MD, FieldChrome::Enabled),
        kit::description("description", &description),
    ];
    let mut node = stack(key, Axis::Vertical, Some(SPACING_02), children);
    node.props.align = Some(Align::Stretch);
    node
}

/// The shared state-helper row: the state's paired glyph plus
/// `{prefix}: {message}` in [`TEXT_PRIMARY`], whatever the state.
///
/// One shape for both states because FR-018's pairing is a shared
/// convention, not a per-component choice: Carbon injects `{icon,
/// description}` for every form field's state through
/// `useNormalizedInputProps`, and this — reached through
/// [`invalid_helper`] and [`warning_helper`] — is this library's version of
/// that hook. Warning and error therefore differ in exactly the two
/// channels spec 008 T039 measures: the word and the glyph's silhouette
/// (circle-with-slash against triangle-with-bang), never the hue alone.
fn state_helper(prefix: &str, mark: IconMark, message: impl Into<String>) -> ViewNode {
    let mut message_node = text("message", format!("{prefix}: {}", message.into()));
    message_node
        .props
        .tokens
        .insert("foreground".into(), t(TEXT_PRIMARY));
    let mut row = stack(
        "helper",
        Axis::Horizontal,
        Some(SPACING_02),
        vec![icon_toned("mark", mark, IconTone::Primary), message_node],
    );
    row.props.align = Some(Align::Center);
    row
}

/// Helper line for an invalid state: [`IconMark::ErrorFilled`] plus
/// `Invalid: {message}`.
///
/// The error half of the one shared glyph pairing (FR-018), against
/// [`warning_helper`]'s [`IconMark::WarningAltFilled`]. It used to be an
/// unadorned `text` node, hand-rolled inside each caller, which left the
/// error state word-only while warning grew a glyph — a pair with only one
/// member drawn.
///
/// Ink stays [`TEXT_PRIMARY`] rather than Carbon's `$text-error` (which
/// tints error text while warning text keeps `$text-primary`): tinting
/// would trade a channel the operator has for one he does not. The
/// divergence from Carbon is recorded with the T038 measurement in the
/// Phase 6 agent note, as spec 005 FR-005 requires.
pub(super) fn invalid_helper(message: impl Into<String>) -> ViewNode {
    state_helper("Invalid", IconMark::ErrorFilled, message)
}

/// Helper line for a warning: [`IconMark::WarningAltFilled`] plus
/// `Warning: {message}`.
///
/// Hue is not the only channel: the word and the triangle-with-bang are,
/// and against [`invalid_helper`]'s circle-with-slash the pair reads in
/// greyscale (spec 008 T039). Checkbox, radio and the whole form family
/// call this one helper (FR-018) so no constructor grows a second copy.
pub(super) fn warning_helper(message: impl Into<String>) -> ViewNode {
    state_helper("Warning", IconMark::WarningAltFilled, message)
}

/// A Default input that carries its own validity.
///
/// `None` builds the enabled well; `Some(message)` builds
/// [`field_invalid`]'s well plus its helper line.
///
/// **Both builds have the same shape**, so the well's id is `{key}/input`
/// either way. That is the whole reason this constructor exists rather than
/// the caller branching between [`field`] and [`field_invalid`]: those two
/// place the well at different depths, so the keystroke that made a value
/// legal would re-key the node under the operator's cursor and drop his
/// focus mid-edit. A one-child stack costs nothing — a vertical stack's
/// spacing only applies *between* children.
pub fn field_validated(
    key: impl Into<Key>,
    label: impl Into<String>,
    message: Option<String>,
) -> ViewNode {
    let chrome = if message.is_some() {
        FieldChrome::Invalid
    } else {
        FieldChrome::Enabled
    };
    let mut children = vec![input_field("input", label, SIZE_MD, chrome)];
    if let Some(message) = message {
        children.push(invalid_helper(message));
    }
    let mut node = stack(key, Axis::Vertical, Some(SPACING_02), children);
    // A vertical stack's cross axis is the width, so this is what passes a
    // caller's width down to the well. Without it the field hugged its own
    // placeholder while its plain siblings filled the column, and row 34
    // showed five fields at five widths.
    node.props.align = Some(Align::Stretch);
    node
}

/// Read-only md input: still focusable, not editable, not [`super::disabled`].
///
/// Drops `TextEdit` and `Key`. Keeps `Focus` and the placeholder. Sets
/// `Semantics.read_only` and does not set `disabled`.
pub fn field_readonly(key: impl Into<Key>, label: impl Into<String>) -> ViewNode {
    input_field(key, label, SIZE_MD, FieldChrome::ReadOnly)
}

/// Give the input inside `node` a placeholder of its own.
///
/// Carbon's `TextInput` carries `labelText` and `placeholder` as two props
/// and uses them for two things: the label names the field, the placeholder
/// shows an example of the value. This library builds an input from one
/// string that does both jobs ([`input_field`] binds it to
/// `Props::placeholder` and to the `Role::TextInput` accessible name), so a
/// field under a [`labeled`] wrapper printed its own name twice — once above
/// the well and once inside it. Photographed on the Form row 2026-09-05
/// against `ignored/carbon-ref/shots/13-form.png`, whose well is empty.
///
/// This changes **only** what the empty box draws. The accessible name stays
/// the label, which is the whole point: passing the hint as the label instead
/// would fix the picture and make a screen reader announce "fiber-7" for a
/// field the page calls "Name".
///
/// Shaped like [`valued`] — take a built control, reach the one
/// `NodeKind::Input` in it, change one field — so a page keeps the keys it
/// already routes on and this composes with `valued` in either order. It is
/// a no-op on a tree with no input, same as [`valued`].
#[must_use]
pub fn hinted(mut node: ViewNode, hint: impl Into<String>) -> ViewNode {
    let hint = hint.into();
    on_first_input(&mut node, &mut |input| {
        input.props.placeholder = Some(hint.clone());
    });
    node
}

/// Put a value in a field.
///
/// Every field constructor in this library takes `(key, label)` and nothing
/// else, so until now no field could contain anything: the engine paints
/// `props.text` when it is non-empty and falls back to `props.placeholder`
/// otherwise (`layout::paint_content_of`), and no constructor ever wrote
/// `text`. Four of the operator's rows on 2026-09-04 — Form, Number input,
/// Search and Text input — were all the same empty well seen four times.
///
/// A modifier rather than seven more constructors, and rather than a third
/// parameter on the seven that exist. [`super::disabled`] and
/// [`super::on_layer`] already establish the shape: a fact the *caller* knows
/// and the constructor cannot is stamped on afterwards. A value is exactly
/// that — the same `field("email", "you@example.com")` is empty on a fresh
/// form and full on a loaded one, and the constructor cannot tell which.
///
/// **It also swaps the ink.** A placeholder is a hint and takes
/// [`TEXT_MUTED`]; a value is content and takes [`TEXT_PRIMARY`]. Leaving the
/// muted tone on real content would make a filled field read as an empty one,
/// which is the defect this function exists to fix, wearing a hat.
///
/// Finds the first [`NodeKind::Input`] in the subtree, itself included, so it
/// works on the flat forms ([`field`], [`field_sm`]) and on the wrapped ones
/// ([`field_labeled`], [`field_fluid`]) without the caller knowing which shape
/// it holds. Passing a node with no `Input` in it returns the node unchanged:
/// there is nothing to fill, and panicking would make the modifier harder to
/// compose than the problem it solves.
///
/// Children are cloned out of their `Arc`s for [`super::disabled`]'s reason —
/// a shared subtree filled in one place and empty in another has to become two
/// subtrees.
#[must_use]
pub fn valued(mut node: ViewNode, value: impl Into<String>) -> ViewNode {
    let value = value.into();
    on_first_input(&mut node, &mut |input| {
        if !value.is_empty() {
            input
                .props
                .tokens
                .insert("foreground".into(), t(TEXT_PRIMARY));
            // A filled well's value is content ink and takes the label
            // rule's disabled partner (spec 008 FR-023): a disabled
            // field's value fades to `text.muted`, not out of the floor.
            super::text::disabled_label_ink(&mut input.props);
        }
        input.props.text = Some(value.clone());
    });
    node
}

/// Put a caret, or a selection, in a field: [`valued`]'s partner.
///
/// [`valued`] says what the field holds and this says where the caret is in
/// it, so an application that owns a field's typing states both on every
/// frame and the engine draws them. A collapsed cursor draws a caret bar; a
/// cursor that selects something draws the selection highlight and puts the
/// selected text on the clipboard on a copy, exactly as a document
/// selection does. A field opened for a rename passes
/// `TextCursor::spanning(0..stem)` and draws with its stem already selected.
///
/// The offsets are bytes into the value given to [`valued`], and the engine
/// clamps them to it ([`TextCursor::clamped`]), so the two modifiers compose
/// in either order. Like [`valued`] it reaches the first
/// [`NodeKind::Input`] in the subtree, and a tree with no input comes back
/// unchanged.
///
/// It draws whether or not the field has focus. Focus is the host's, but
/// whether the caret is live is the application's: a card that takes the
/// typing for a field it has made inert still wants the caret seen.
#[must_use]
pub fn with_cursor(mut node: ViewNode, cursor: TextCursor) -> ViewNode {
    on_first_input(&mut node, &mut |input| input.props.cursor = Some(cursor));
    node
}

/// Run `edit` on the first [`NodeKind::Input`] in `node`'s subtree, itself
/// included, and report whether there was one.
///
/// The walk [`hinted`], [`valued`] and [`with_cursor`] share. Children are
/// cloned out of their `Arc`s on the way down for [`super::disabled`]'s
/// reason: a shared subtree changed in one place and not in another has to
/// become two subtrees.
fn on_first_input(node: &mut ViewNode, edit: &mut dyn FnMut(&mut ViewNode)) -> bool {
    if node.kind == NodeKind::Input {
        edit(node);
        return true;
    }
    for child in &mut node.children {
        let mut owned = Arc::unwrap_or_clone(Arc::clone(child));
        if on_first_input(&mut owned, edit) {
            *child = Arc::new(owned);
            return true;
        }
    }
    false
}

/// The muted label rule every form control shares (`$text-secondary`).
///
/// `pub(super)` because the fluid dressing of a control that is not a plain
/// text input — [`super::date_picker::date_picker_fluid`] — stacks the same
/// label inside its well and must not restate the ink rule to do it.
pub(super) fn muted_label(key: impl Into<Key>, content: impl Into<String>) -> ViewNode {
    let mut node = text(key, content);
    node.props.tokens.insert("foreground".into(), t(TEXT_MUTED));
    node
}

fn input_field(
    key: impl Into<Key>,
    label: impl Into<String>,
    height: f32,
    chrome: FieldChrome,
) -> ViewNode {
    let label = label.into();
    let mut props = Props {
        placeholder: Some(label.clone()),
        style: Some(t(TYPOGRAPHY_BODY)),
        ..Props::default()
    };
    props.tokens.insert("foreground".into(), t(TEXT_MUTED));
    // The well's placeholder ink is a label to a reader who cannot see the
    // empty box as empty: it takes the label rule's partner too (spec 008
    // FR-023, `contracts/disabled.md`'s rows for Text input, Search,
    // Number input and Slider).
    super::text::disabled_label_ink(&mut props);
    match chrome {
        FieldChrome::Nested => {}
        FieldChrome::Enabled => bind_field_chrome(&mut props),
        FieldChrome::ReadOnly => {
            // Carbon's read-only field has no fill and a `$border-subtle`
            // rule (`_text-input.scss` `--readonly`: `background:
            // transparent`, `border-block-end-color: $border-subtle`). The
            // missing fill is the channel: a field you cannot type into
            // does not look like a well you could.
            props
                .tokens
                .insert("border-bottom".into(), t(BORDER_SUBTLE));
        }
        FieldChrome::Invalid => {
            // The error hue, not the accent, and on all four sides: the
            // shared [`bind_validation_chrome`] dressing every form well
            // wears. These were the same token as the accent once, so an
            // invalid field and a focused field drew the identical blue
            // edge. `SUPPORT_ERROR`'s doc says why the name looked missing
            // when it never was.
            bind_validation_chrome(&mut props, SUPPORT_ERROR);
        }
        FieldChrome::Warning => {
            // The warning hue, not the error and not the accent: Carbon's
            // warn field is the invalid outline in `$support-warning`. The
            // word and the bang glyph are the channels the operator can
            // read; this edge is the third.
            bind_validation_chrome(&mut props, SUPPORT_WARNING);
        }
    }
    let intents: &[Interaction] = match chrome {
        FieldChrome::ReadOnly => &[Interaction::Focus],
        FieldChrome::Enabled
        | FieldChrome::Invalid
        | FieldChrome::Warning
        | FieldChrome::Nested => EDITABLE_TEXT_INTENTS,
    };
    let mut node = ViewNode::new(NodeKind::Input, key)
        .with_props(props)
        .interactive(Role::TextInput, label, intents);
    if height > 0.0 {
        node = node.with_constraints(Constraints {
            vertical: AxisConstraint {
                min: Some(height),
                max: None,
                priority: 0,
            },
            ..Constraints::default()
        });
    }
    if matches!(chrome, FieldChrome::ReadOnly) {
        node.semantics.read_only = true;
    }
    // A bare input is its own well and hugs itself. A nested one sits in a
    // wrapper that is the well, and shows its focus there.
    node.semantics.focus_figure = FocusFigure::Sides;
    node.semantics.focus_shown_on = match chrome {
        FieldChrome::Nested => FocusShownOn::OnWell,
        FieldChrome::Enabled
        | FieldChrome::Invalid
        | FieldChrome::Warning
        | FieldChrome::ReadOnly => FocusShownOn::Well,
    };
    node
}

#[cfg(test)]
mod tests {
    use super::{valued, with_cursor};
    use crate::component::tests::{assert_fits_parent, petrify_lone};
    use crate::tree::TextCursor;

    use super::{
        BORDER_STRONG, BORDER_SUBTLE, SUPPORT_ERROR, SUPPORT_WARNING, SURFACE_RAISED, TEXT_MUTED,
        TEXT_PRIMARY,
    };
    // Not from `super`: no shipped code in this file names the accent any
    // more, and that is the change. The invalid field used to bind it, which
    // made it identical to a focused field. It survives here only so the test
    // can assert the two differ.
    use super::{
        SIZE_FLUID, SIZE_LG, SIZE_MD, SIZE_SM, field, field_described, field_fluid, field_invalid,
        field_labeled, field_lg, field_readonly, field_required, field_sm, field_validated,
        field_warning, hinted, labeled,
    };
    use crate::component::tokens::{ACCENT_PRIMARY, SURFACE_BASE, TYPOGRAPHY_BODY_COMPACT};
    use crate::component::{IconMark, IconTone, icon_toned};

    use crate::geom::Axis;

    use crate::token::{ColorValue, Theme, TokenName, TokenValue};
    use crate::tree::{FocusFigure, FocusShownOn, Interaction, NodeKind, Role, ViewNode};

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

    /// Every field declares its focus figure; the host does not guess it
    /// from `Role::TextInput`. A bare well hugs itself; the fluid well is
    /// the hull its nested input shows focus on.
    #[test]
    fn every_field_declares_where_its_focus_is_shown() {
        for (label, node) in [
            ("default", field("f", "Name")),
            ("sm", field_sm("f", "Name")),
            ("lg", field_lg("f", "Name")),
            ("readonly", field_readonly("f", "Name")),
        ] {
            assert_eq!(
                node.semantics.focus_figure,
                FocusFigure::Sides,
                "{label}: a well is bracketed, not ringed"
            );
            assert_eq!(
                node.semantics.focus_shown_on,
                FocusShownOn::Well,
                "{label}: a bare well is its own hull"
            );
        }
        for (label, node) in [
            ("labeled", field_labeled("f", "Name")),
            ("invalid", field_invalid("f", "Name", "required")),
            ("required", field_required("f", "Name")),
            ("warning", field_warning("f", "Name", "check the value")),
        ] {
            // The seat carries no figure assertion because it carries no
            // focus: `labeled` gives the wrapper no role and no
            // interactions, so whatever `focus_figure` holds on it is never
            // read. Asserting the inherited default here is what this line
            // used to do, and it broke the day the default moved — a test
            // watching a value nothing draws.
            assert!(
                node.interactions.is_empty() && node.semantics.role.is_none(),
                "{label}: the wrapper is a label seat, so it must not be \
                 focusable at all"
            );
            assert_eq!(
                node.semantics.focus_shown_on,
                FocusShownOn::Own,
                "{label}: a label seat points nowhere else"
            );
            assert_eq!(
                child(&node, "input").semantics.focus_figure,
                FocusFigure::Sides,
                "{label}: the input inside a label seat is the well"
            );
            assert_eq!(
                child(&node, "input").semantics.focus_shown_on,
                FocusShownOn::Well,
                "{label}: and it is its own hull"
            );
        }
        let fluid = field_fluid("f", "Name");
        assert_eq!(fluid.semantics.focus_figure, FocusFigure::Sides);
        assert_eq!(fluid.semantics.focus_shown_on, FocusShownOn::Well);
        assert_eq!(
            child(&fluid, "input").semantics.focus_figure,
            FocusFigure::Sides
        );
        assert_eq!(
            child(&fluid, "input").semantics.focus_shown_on,
            FocusShownOn::OnWell,
            "the fluid input shows its focus on the 64-tall well around it"
        );
    }

    #[test]
    fn default_field_is_a_single_size_md_input() {
        let node = field("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Input);
        assert_eq!(node.key.as_str(), "name");
        assert_eq!(node.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(SIZE_MD, 40.0);
        assert_eq!(node.semantics.role, Some(Role::TextInput));
        assert_eq!(node.semantics.label.as_deref(), Some("Fiber name"));
        assert_eq!(node.props.placeholder.as_deref(), Some("Fiber name"));
        assert_carbon_well(&node, "default");
        assert!(node.interactions.contains(&Interaction::Focus));
        assert!(node.interactions.contains(&Interaction::Key));
        assert!(node.interactions.contains(&Interaction::TextEdit));
        assert!(!node.semantics.read_only);
        assert!(!node.semantics.disabled);
        assert!(
            !node.semantics.required,
            "required is opt-in; default false must not appear as a new fact \
             on every existing field"
        );
        assert!(node.children.is_empty(), "default field is a leaf Input");
    }

    /// Carbon's field is a fill with a bottom rule: `$field` under
    /// `border-block-end: 1px solid $border-strong`, square, and **no** edge
    /// on the other three sides. Every editable well in this file binds
    /// exactly that, so it is one assertion and not five copies.
    ///
    /// The negative half is the one that catches the defect coming back: a
    /// well that binds `border` or `radius` again is the box the operator
    /// called "not IBM Carbon style" twice.
    fn assert_carbon_well(node: &ViewNode, label: &str) {
        assert_eq!(
            token(node, "background"),
            Some(SURFACE_RAISED),
            "{label}: the well is filled"
        );
        assert_eq!(
            token(node, "border-bottom"),
            Some(BORDER_STRONG),
            "{label}: the well's one edge is a strong bottom rule"
        );
        assert_eq!(
            token(node, "border"),
            None,
            "{label}: a Carbon field is not boxed"
        );
        assert_eq!(
            token(node, "radius"),
            None,
            "{label}: a Carbon field has square corners"
        );
        for side in ["border-top", "border-left", "border-right"] {
            assert_eq!(token(node, side), None, "{label}: no {side}");
        }
    }

    #[test]
    fn field_sm_is_32_tall() {
        let node = field_sm("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Input);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_SM));
        assert_eq!(SIZE_SM, 32.0);
        assert_eq!(node.semantics.role, Some(Role::TextInput));
        assert_carbon_well(&node, "sm");
    }

    #[test]
    fn field_lg_is_48_tall() {
        let node = field_lg("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Input);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_LG));
        assert_eq!(SIZE_LG, 48.0);
        assert_eq!(node.semantics.role, Some(Role::TextInput));
        assert_carbon_well(&node, "lg");
    }

    /// `labeled` puts Carbon's muted label over any control and stretches
    /// the control to the column, without taking the control's role.
    #[test]
    fn labeled_puts_a_muted_label_over_any_control_and_keeps_its_role() {
        let node = labeled("port", "Port", field_sm("input", "Port"));
        assert_eq!(node.kind, NodeKind::Stack);
        assert_eq!(node.props.axis, Some(Axis::Vertical));
        assert!(node.semantics.role.is_none(), "the wrapper has no role");
        assert_eq!(
            node.props.align,
            Some(crate::geom::Align::Stretch),
            "the control fills the column the wrapper is given"
        );
        let label = child(&node, "label");
        assert_eq!(label.props.text.as_deref(), Some("Port"));
        assert_eq!(token(label, "foreground"), Some(TEXT_MUTED));
        let input = child(&node, "input");
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        assert_eq!(input.constraints.vertical.min, Some(SIZE_SM));
    }

    #[test]
    fn field_fluid_is_64_tall_with_the_label_inside() {
        let node = field_fluid("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Stack);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_FLUID));
        assert_eq!(SIZE_FLUID, 64.0);
        assert!(
            node.semantics.role.is_none(),
            "wrapper must not steal TextInput"
        );
        assert_carbon_well(&node, "fluid wrapper");
        let label = child(child(&node, "label-cell"), "label");
        assert_eq!(label.kind, NodeKind::Text);
        assert_eq!(label.props.text.as_deref(), Some("Fiber name"));
        assert_eq!(token(label, "foreground"), Some(TEXT_MUTED));
        let input = child(&node, "input");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        assert_eq!(input.semantics.label.as_deref(), Some("Fiber name"));
        assert!(input.interactions.contains(&Interaction::TextEdit));
        assert!(
            token(input, "border").is_none() && token(input, "border-bottom").is_none(),
            "fluid chrome lives on the 64-tall wrapper"
        );
    }

    /// The fluid label starts where the value starts: the Input paints its
    /// text `spacing-04` in from its own edge, and the label's cell is
    /// padded by the same step. It also clears the well's top edge.
    #[test]
    fn the_fluid_label_lines_up_with_the_value_it_names() {
        let frame = crate::component::tests::petrify_lone(field_fluid("name", "Fiber name"));
        let rect = |tail: &str| {
            frame
                .placements
                .iter()
                .find(|p| p.id.ends_with(tail))
                .unwrap_or_else(|| panic!("`{tail}` is not placed"))
                .rect
        };
        let well = rect("/name");
        let label = rect("/label-cell/label");
        let input = rect("/name/input");
        assert_eq!(input.x, well.x, "the Input spans the well");
        assert_eq!(
            label.x - input.x,
            12.0,
            "the label starts at the Input's text column (spacing-04)"
        );
        assert_eq!(
            label.y - well.y,
            12.0,
            "the label clears the well's top edge"
        );
    }

    #[test]
    fn field_labeled_puts_a_muted_label_above_a_size_md_input() {
        let node = field_labeled("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Stack);
        assert!(
            node.semantics.role.is_none(),
            "wrapper must not steal TextInput"
        );
        assert!(node.constraints.vertical.min.is_none());
        let label = child(&node, "label");
        assert_eq!(label.kind, NodeKind::Text);
        assert_eq!(label.props.text.as_deref(), Some("Fiber name"));
        assert_eq!(token(label, "foreground"), Some(TEXT_MUTED));
        let input = child(&node, "input");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        assert_eq!(input.semantics.label.as_deref(), Some("Fiber name"));
        assert_carbon_well(input, "labeled input");
    }

    /// `hinted` changes the hint in the empty well and nothing else.
    ///
    /// The trap it exists to avoid: a labelled field printed its own label
    /// twice, once above the well and once inside it, because `input_field`
    /// uses one string for both the placeholder and the accessible name.
    /// The obvious fix — pass the hint as the label — swaps the name too,
    /// so a screen reader would announce "fiber-7" for a field the page
    /// labels "Name". Both halves are asserted, and the second is the one
    /// that would go quietly wrong.
    #[test]
    fn hinted_changes_the_hint_and_never_the_name() {
        let plain = field("name", "Fiber name");
        let one = hinted(field("name", "Fiber name"), "fiber-7");
        assert_eq!(
            one.props.placeholder.as_deref(),
            Some("fiber-7"),
            "the empty well shows the hint"
        );
        assert_eq!(
            one.semantics.label.as_deref(),
            Some("Fiber name"),
            "the accessible name is the label, never the hint"
        );
        assert_eq!(one.kind, plain.kind);
        assert_eq!(one.constraints.vertical.min, plain.constraints.vertical.min);
        assert_eq!(one.interactions, plain.interactions);
        assert_eq!(one.props.tokens, plain.props.tokens, "same Carbon well");
        assert_carbon_well(&one, "hinted input");
    }

    /// It reaches through a wrapper, and it composes with `valued` either
    /// way round: a page writes `hinted(valued(..))` or `valued(hinted(..))`
    /// depending on which reads better and gets the same tree.
    #[test]
    fn hinted_reaches_the_input_inside_a_wrapper_and_composes_with_valued() {
        let wrapped = labeled("item", "Name", field("name", "Name"));
        let one = hinted(wrapped.clone(), "fiber-7");
        assert_eq!(
            child(&one, "name").props.placeholder.as_deref(),
            Some("fiber-7")
        );
        assert_eq!(
            child(&one, "label").props.text.as_deref(),
            Some("Name"),
            "the label above the well is untouched"
        );
        let a = valued(hinted(wrapped.clone(), "fiber-7"), "p9");
        let b = hinted(valued(wrapped, "p9"), "fiber-7");
        let leaf = |n: &ViewNode| {
            let c = child(n, "name");
            (c.props.placeholder.clone(), c.props.text.clone())
        };
        assert_eq!(leaf(&a), leaf(&b), "the two orders disagree");
        assert_eq!(leaf(&a), (Some("fiber-7".into()), Some("p9".into())));
    }

    #[test]
    fn hinted_on_a_tree_with_no_input_is_a_no_op() {
        let plain = super::stack(
            "row",
            Axis::Horizontal,
            None,
            vec![crate::component::text("t", "no well here")],
        );
        assert_eq!(hinted(plain.clone(), "fiber-7"), plain);
    }

    /// An invalid field's edge is the error hue, never the accent, and the
    /// helper text says so in words as well.
    ///
    /// Both halves matter and the first is the one that shipped broken.
    /// `field_invalid` bound `ACCENT_PRIMARY` because `tokens.rs` had no
    /// error name re-exported, so an invalid field and a focused field drew
    /// the **identical** blue edge: the state had no visual channel at all
    /// beyond its message. Asserting the border merely "is not the default"
    /// would have passed the whole time.
    ///
    /// The inequality is asserted explicitly rather than left implied by the
    /// two token names, because the defect was precisely that two names which
    /// should differ resolved to one.
    #[test]
    fn field_invalid_draws_the_error_hue_and_says_so_in_words() {
        let node = field_invalid("name", "Fiber name", "required");
        assert_eq!(node.kind, NodeKind::Stack);
        assert!(
            node.semantics.role.is_none(),
            "wrapper must not steal TextInput"
        );
        let input = child(&node, "input");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        assert_eq!(input.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(token(input, "border"), Some(SUPPORT_ERROR));
        assert_ne!(
            token(input, "border"),
            Some(ACCENT_PRIMARY),
            "an invalid field must not wear the accent: a focused field wears \
             it too, and the two states became pixel-identical"
        );
        assert_eq!(
            token(input, "border-bottom"),
            None,
            "the invalid outline replaces the resting rule rather than \
             stacking on it: Carbon's invalid field is one red box"
        );
        assert_eq!(token(input, "background"), Some(SURFACE_RAISED));
        assert!(input.interactions.contains(&Interaction::TextEdit));
        let helper = child(&node, "helper");
        assert_eq!(
            helper.kind,
            NodeKind::Stack,
            "the helper is a mark + message row"
        );
        let message = child(helper, "message");
        assert!(
            message
                .props
                .text
                .as_deref()
                .is_some_and(|t| t.contains("Invalid")),
            "the error must be carried by a word as well as a hue: the \
             operator is red-green colour blind and cannot rely on the edge"
        );
        assert_eq!(message.props.text.as_deref(), Some("Invalid: required"));
        assert_eq!(token(message, "foreground"), Some(TEXT_PRIMARY));
        let mark = child(helper, "mark");
        let expected = icon_toned("mark", IconMark::ErrorFilled, IconTone::Primary);
        assert_eq!(
            mark.props.canvas, expected.props.canvas,
            "the helper's glyph is ErrorFilled — the paired error mark, \
             whose silhouette (circle-with-slash) is what a greyscale \
             reader distinguishes from warning's triangle-with-bang \
             (spec 008 T039)"
        );
    }

    /// A required field declares the flag and shows a marker that is not
    /// colour: a `*` text child plus `(required)` in the accessible name.
    ///
    /// Both halves matter. A red asterisk with no word is the channel the
    /// operator cannot read; a semantics flag with no picture is a tree
    /// fact nobody can see. The placeholder stays the label, so the empty
    /// well does not print "Name (required)" twice.
    #[test]
    fn field_required_declares_the_flag_and_shows_a_star() {
        let node = field_required("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Stack);
        assert!(
            node.semantics.required,
            "the constructor result answers required"
        );
        assert!(
            node.semantics.role.is_none(),
            "wrapper must not steal TextInput"
        );
        let star = child(child(&node, "label-row"), "required-mark");
        assert_eq!(star.kind, NodeKind::Text);
        assert_eq!(star.props.text.as_deref(), Some("*"));
        assert_eq!(token(star, "foreground"), Some(TEXT_PRIMARY));
        let label = child(child(&node, "label-row"), "label");
        assert_eq!(label.props.text.as_deref(), Some("Fiber name"));
        let input = child(&node, "input");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        assert!(input.semantics.required);
        assert_eq!(
            input.semantics.label.as_deref(),
            Some("Fiber name (required)")
        );
        assert_eq!(
            input.props.placeholder.as_deref(),
            Some("Fiber name"),
            "the empty well shows the label, not the spoken suffix"
        );
        assert_carbon_well(input, "required input");
    }

    /// A warning field's edge is the warning hue, never the error and never
    /// the accent, and the helper says so in words and in a glyph.
    ///
    /// Three channels, none of them hue alone. The operator is red-green
    /// colour blind; a yellow edge on its own is not a signal he can read.
    /// The inequality against `SUPPORT_ERROR` is asserted explicitly because
    /// the defect this exists to prevent is binding the error outline and
    /// calling it a warning.
    #[test]
    fn field_warning_draws_the_warning_hue_and_says_so_in_words_and_a_glyph() {
        let node = field_warning("name", "Fiber name", "check the value");
        assert_eq!(node.kind, NodeKind::Stack);
        assert!(
            node.semantics.role.is_none(),
            "wrapper must not steal TextInput"
        );
        let input = child(&node, "input");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        assert_eq!(input.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(token(input, "border"), Some(SUPPORT_WARNING));
        assert_ne!(
            token(input, "border"),
            Some(SUPPORT_ERROR),
            "a warning field must not wear the error outline"
        );
        assert_ne!(
            token(input, "border"),
            Some(ACCENT_PRIMARY),
            "a warning field must not wear the accent: a focused field wears \
             it too"
        );
        assert_eq!(
            token(input, "border-bottom"),
            None,
            "the warning outline replaces the resting rule rather than \
             stacking on it"
        );
        assert_eq!(token(input, "background"), Some(SURFACE_RAISED));
        assert!(input.interactions.contains(&Interaction::TextEdit));
        let helper = child(&node, "helper");
        let message = child(helper, "message");
        assert_eq!(message.kind, NodeKind::Text);
        assert_eq!(
            message.props.text.as_deref(),
            Some("Warning: check the value")
        );
        assert_eq!(token(message, "foreground"), Some(TEXT_PRIMARY));
        let mark = child(helper, "mark");
        let expected = icon_toned("mark", IconMark::WarningAltFilled, IconTone::Primary);
        assert_eq!(mark.kind, NodeKind::Canvas);
        assert_eq!(
            mark.props.canvas, expected.props.canvas,
            "the helper's glyph is WarningAltFilled — the paired form-family \
             warning mark, whose silhouette (triangle-with-bang) is what a \
             greyscale reader distinguishes from the invalid helper's \
             circle-with-slash (spec 008 T039) — not a swatch"
        );
        let invalid_mark = icon_toned("mark", IconMark::ErrorFilled, IconTone::Primary);
        assert_ne!(
            mark.props.canvas, invalid_mark.props.canvas,
            "warning and invalid must draw different glyphs: hue is not a \
             channel the operator has"
        );
    }

    /// T036: `field_described` puts [`kit::description`] under the well at
    /// `{key}/input`, the same depth [`field_warning`] and [`field_invalid`]
    /// use, in `body-compact-01` — not the `label-01` step
    /// `file_uploader.rs` mistakenly used before this task, and not the
    /// looser `body-01` [`kit::description`] itself shipped with.
    #[test]
    fn field_described_adds_a_muted_description_line_below_the_input() {
        let node = field_described("name", "Fiber name", "Letters and dashes only");
        assert_eq!(node.kind, NodeKind::Stack);
        let input = child(&node, "input");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.semantics.role, Some(Role::TextInput));
        let line = child(&node, "description");
        assert_eq!(line.props.text.as_deref(), Some("Letters and dashes only"));
        assert_eq!(token(line, "foreground"), Some(TEXT_MUTED));
        assert_eq!(
            line.props.style.as_ref().map(|s| s.as_str()),
            Some(TYPOGRAPHY_BODY_COMPACT)
        );
    }

    #[test]
    fn field_readonly_keeps_focus_and_drops_edit() {
        let node = field_readonly("name", "Fiber name");
        assert_eq!(node.kind, NodeKind::Input);
        assert_eq!(node.constraints.vertical.min, Some(SIZE_MD));
        assert_eq!(node.semantics.role, Some(Role::TextInput));
        assert!(node.semantics.read_only);
        assert!(!node.semantics.disabled);
        assert_eq!(node.interactions, vec![Interaction::Focus]);
        assert!(!node.interactions.contains(&Interaction::TextEdit));
        assert!(!node.interactions.contains(&Interaction::Key));
        assert_eq!(node.props.placeholder.as_deref(), Some("Fiber name"));
        // Carbon `--readonly`: transparent, `$border-subtle` rule. No fill
        // is the channel that says "not a well you can type into".
        assert_eq!(token(&node, "border-bottom"), Some(BORDER_SUBTLE));
        assert_eq!(token(&node, "border"), None);
        assert_eq!(
            token(&node, "background"),
            None,
            "a read-only field has no fill"
        );
    }

    fn color(theme: &Theme, name: &str) -> ColorValue {
        match theme.value(&TokenName::new(name).unwrap()).unwrap() {
            TokenValue::Color(c) => *c,
            other => panic!("{name} is not a colour: {other:?}"),
        }
    }

    /// Check C/D across every Default and Fluid form, including
    /// `field_invalid` (which is absent from the crate-wide
    /// `full_gallery()` tree — see `tests.rs`'s own comment above
    /// `carbon5` — so this is its only frame-level coverage).
    #[test]
    fn frame_geometry_has_no_degenerate_or_overflowing_placements() {
        let cases: Vec<(&str, ViewNode)> = vec![
            ("default", field("name", "Fiber name")),
            ("sm", field_sm("name", "Fiber name")),
            ("lg", field_lg("name", "Fiber name")),
            ("fluid", field_fluid("name", "Fiber name")),
            ("labeled", field_labeled("name", "Fiber name")),
            ("readonly", field_readonly("name", "Fiber name")),
            ("invalid", field_invalid("name", "Fiber name", "required")),
            ("required", field_required("name", "Fiber name")),
            (
                "warning",
                field_warning("name", "Fiber name", "check the value"),
            ),
            (
                "disabled",
                crate::component::disabled(field("name", "Fiber name")),
            ),
        ];
        for (label, node) in cases {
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

    /// Check F: an enabled field and a read-only field (which keeps
    /// `Focus`, this module's own doc) are both reachable; a disabled one
    /// is not.
    #[test]
    fn field_focus_reachability_matches_disabled_state() {
        for (label, node, suffix, should_be_focusable) in [
            ("enabled", field("name", "Fiber name"), "/name", true),
            (
                "readonly",
                field_readonly("name", "Fiber name"),
                "/name",
                true,
            ),
            (
                "disabled",
                crate::component::disabled(field("name", "Fiber name")),
                "/name",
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
                .find(|p| p.id.ends_with(suffix))
                .unwrap_or_else(|| panic!("{label}: no placement ending {suffix}"));
            let reachable = focus.order().iter().any(|o| o == &placement.id);
            assert_eq!(
                reachable, should_be_focusable,
                "{label}: focus reachability was {reachable}, expected {should_be_focusable}"
            );
        }
    }

    /// Check E: the placeholder text against the well's own resting fill,
    /// across Default, sm, lg and read-only, in both themes.
    ///
    /// A read-only field has no fill of its own (Carbon `--readonly` is
    /// transparent), so its placeholder is judged against the base surface
    /// it shows through.
    #[test]
    fn placeholder_clears_aa_contrast_against_its_own_well_fill() {
        const MIN_TEXT_CONTRAST: f32 = 4.5;
        for theme in [crate::token::light(), crate::token::dark()] {
            for (label, node) in [
                ("default", field("name", "Fiber name")),
                ("sm", field_sm("name", "Fiber name")),
                ("lg", field_lg("name", "Fiber name")),
                ("readonly", field_readonly("name", "Fiber name")),
            ] {
                let well_bg_name = node
                    .props
                    .tokens
                    .get("background")
                    .map_or(SURFACE_BASE, TokenName::as_str);
                let well_bg = color(&theme, well_bg_name);
                let fg_name = node
                    .props
                    .tokens
                    .get("foreground")
                    .unwrap_or_else(|| panic!("{label}: well binds a foreground"));
                let opacity = node.props.opacity.unwrap_or(1.0);
                let fg = color(&theme, fg_name.as_str()).faded(opacity).over(well_bg);
                let ratio = fg.contrast_ratio(well_bg);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label}: at {ratio:.2}:1 against {well_bg_name} fails AA {MIN_TEXT_CONTRAST}:1"
                );
            }
        }
    }

    /// A field with a value paints the value, not the placeholder, and paints
    /// it in content ink.
    ///
    /// This is the whole of what was missing. `layout::paint_content_of`
    /// already prefers a non-empty `props.text` over `props.placeholder` for
    /// every `NodeKind::Input`; no constructor had ever written `text`, so
    /// four of the operator's rows were the same empty well seen four times.
    ///
    /// Asserts the ink as well as the string. A value left in `TEXT_MUTED`
    /// still reads as a placeholder, so painting the right characters in the
    /// wrong tone would satisfy a text-only assertion and keep the defect.
    #[test]
    fn a_valued_field_paints_its_value_in_content_ink() {
        let empty = field("f", "you@example.com");
        assert_eq!(empty.props.text, None);
        assert_eq!(
            empty.props.tokens.get("foreground").map(TokenName::as_str),
            Some(TEXT_MUTED),
            "an empty field's placeholder is a hint and takes the muted tone"
        );

        let full = valued(field("f", "you@example.com"), "wolfe@gorgon.dev");
        assert_eq!(full.props.text.as_deref(), Some("wolfe@gorgon.dev"));
        assert_eq!(
            full.props.tokens.get("foreground").map(TokenName::as_str),
            Some(TEXT_PRIMARY),
            "a value is content, not a hint: leaving it muted makes a filled \
             field read as an empty one, which is the defect this fixes"
        );
        assert_eq!(
            full.props.placeholder.as_deref(),
            Some("you@example.com"),
            "the placeholder survives, so clearing the value restores the hint"
        );
    }

    /// `valued` reaches the `Input` inside a wrapper, so a caller does not
    /// have to know which shape a constructor returned.
    ///
    /// `field` is an `Input` at its root; `field_labeled` and `field_fluid`
    /// wrap one in a stack. A modifier that only handled the flat case would
    /// silently do nothing for two of the seven constructors — silently, which
    /// is why this asserts rather than trusting the walk.
    #[test]
    fn valued_reaches_the_input_inside_a_wrapper() {
        for node in [
            valued(field_labeled("f", "Name"), "Wolfe"),
            valued(field_fluid("f", "Name"), "Wolfe"),
        ] {
            let input = child(&node, "input");
            assert_eq!(input.kind, NodeKind::Input);
            assert_eq!(
                input.props.text.as_deref(),
                Some("Wolfe"),
                "the wrapper's Input child never received the value"
            );
        }
    }

    /// A node with no `Input` comes back untouched rather than panicking.
    ///
    /// Composing modifiers is the point of this shape, and a modifier that
    /// panics on a tree it does not recognise is harder to compose than
    /// writing the field out by hand.
    /// The painted payload of the one input in `node`, petrified alone.
    fn input_paint(node: ViewNode) -> (crate::frame::PaintContent, Option<String>) {
        let frame = petrify_lone(node);
        let content = frame
            .drawn()
            .find(|(placement, _)| placement.kind == NodeKind::Input)
            .map(|(_, content)| content.clone())
            .expect("the field places its input");
        (content, frame.selected_text())
    }

    /// A rename field opens with the stem selected: the range reaches the
    /// painted payload, draws no bar, and is what a copy takes. Without
    /// `with_cursor` the same field paints neither.
    #[test]
    fn a_selection_in_a_field_paints_highlights_and_copies() {
        let (bare, copied) = input_paint(valued(field("f", "Name"), "notes.md"));
        assert_eq!((bare.selection, bare.insertion, copied), (None, None, None));

        let node = with_cursor(
            valued(field_labeled("f", "Name"), "notes.md"),
            TextCursor::spanning(0..5),
        );
        let (content, copied) = input_paint(node);
        assert_eq!(content.selection, Some(0..5));
        assert_eq!(content.insertion, None, "a selection draws no bar");
        assert_eq!(copied.as_deref(), Some("notes"));
    }

    /// A collapsed cursor is a bar at its offset; an empty field puts the bar
    /// at the start of the value even while it paints the placeholder; a
    /// cursor left past a shorter value lands on its end.
    #[test]
    fn a_caret_in_a_field_is_a_bar_at_its_offset() {
        let at = |value: &str, cursor| {
            input_paint(with_cursor(valued(field("f", "Name"), value), cursor)).0
        };
        let mid = at("notes.md", TextCursor::at(5));
        assert_eq!((mid.selection, mid.insertion), (None, Some(5)));
        let empty = at("", TextCursor::at(3));
        assert_eq!(empty.text.expect("paints").text, "Name");
        assert_eq!((empty.selection, empty.insertion), (None, Some(0)));
        let stale = at("añ", TextCursor::at(9));
        assert_eq!(stale.insertion, Some(3));
        let inside = at("añ", TextCursor::at(2));
        assert_eq!(inside.insertion, Some(1), "floored off the middle of `ñ`");
    }

    /// A password field paints one bullet per character, so its cursor is
    /// carried over by character: selecting the secret's second character
    /// highlights the second bullet, and a copy takes bullets, never the
    /// secret.
    #[test]
    fn a_password_cursor_counts_characters_onto_the_bullets() {
        let node = with_cursor(
            super::field_password("pw", "Password", false, "añb"),
            TextCursor::spanning(1..3),
        );
        let (content, copied) = input_paint(node);
        let bullet = '•'.len_utf8();
        assert_eq!(content.selection, Some(bullet..2 * bullet));
        assert_eq!(copied.as_deref(), Some("•"));
    }

    #[test]
    fn valued_on_a_tree_with_no_input_is_a_no_op() {
        let plain = super::text("t", "not a field");
        let after = valued(plain.clone(), "ignored");
        assert_eq!(after.props.text, plain.props.text);
    }

    /// A validating field must not move its own well when the value becomes
    /// legal.
    ///
    /// The gallery's Port row branched between `field` and `field_invalid`,
    /// which place the well at `{key}` and at `{key}/input` respectively.
    /// The keystroke that made the value a number therefore re-keyed the
    /// node the operator's cursor was sitting in, and focus went with it.
    /// Both builds are one shape now, and this is the assertion that keeps
    /// them one shape.
    #[test]
    fn a_validating_field_keeps_its_well_at_the_same_key_either_way() {
        let bad = field_validated("port", "Port", Some("must be a number".to_owned()));
        let good = field_validated("port", "Port", None);

        for (node, what) in [(&bad, "invalid"), (&good, "valid")] {
            assert_eq!(node.key.as_str(), "port", "{what}: wrapper key");
            assert_eq!(
                node.children[0].key.as_str(),
                "input",
                "{what}: the well is the first child, at the same key"
            );
            assert_eq!(node.children[0].kind, NodeKind::Input, "{what}");
        }

        assert_eq!(bad.children.len(), 2, "the invalid build carries a helper");
        assert_eq!(good.children.len(), 1, "the valid build carries none");
        assert_eq!(
            token(&bad.children[0], "border"),
            Some(SUPPORT_ERROR),
            "and only the invalid build binds the error edge"
        );
        assert_eq!(good.children[0].props.tokens.get("border"), None);
    }
}
