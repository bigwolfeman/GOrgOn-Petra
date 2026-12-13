//! One module per catalog page.
//!
//! Each inventory row's page owns its own state, its own node-id constants,
//! its body and its handler, so two agents fixing two rows edit two files
//! and never the same `match`. `catalog.rs` keeps the chrome — the roster,
//! the open page, the index pane, Prev/Next — and reaches a page only
//! through [`Page`]. Adding a row is one new file here, one line in
//! [`all`], and the row in `inventory.rs`.
//!
//! Rationale and the alternatives weighed:
//! `.agents/notes/implemented/architecture/2026-09-04-one-module-per-catalog-page.md`.

pub mod common;

mod accordion;
mod ai_label;
mod avatar;
mod breadcrumb;
mod button;
mod button_group;
mod calendar_compound;
mod checkbox;
mod code_snippet;
mod combobox_compound;
mod command_compound;
mod contained_list;
mod content_switcher;
mod context_menu;
mod data_table;
mod data_table_compound;
mod date_picker;
mod drawer;
mod dropdown;
mod file_uploader;
mod form;
mod inline_loading;
mod input_group;
mod link;
mod list;
mod loading;
mod menu;
mod menu_buttons;
mod menubar;
mod modal;
mod notification;
mod number_input;
mod otp;
mod pagination;
mod popover;
mod progress_bar;
mod progress_indicator;
mod radio_button;
mod rating;
mod search;
mod select;
mod selection_palette_compound;
mod slider;
mod structured_list;
mod tabs;
mod tag;
mod text_input;
mod textarea;
mod tile;
mod toggle;
mod toggle_button;
mod toggletip;
mod tooltip;
mod tree_view;
mod ui_shell_header;
mod ui_shell_left_panel;
mod ui_shell_right_panel;

use std::path::PathBuf;

use gorgon_petra::frame::PetrifiedFrame;
use gorgon_petra::input::InputEvent;
use gorgon_petra::token::ThemeMode;
use gorgon_petra::tree::ViewNode;
use gorgon_petra_egui::host::FilePick;

/// One catalog page: the state, body and handler for one inventory row.
///
/// The catalog rebuilds its whole tree every pass, so `body` is called once
/// per frame and builds from the page's own state; `handle` is called for
/// an activation the chrome has already accepted and did not consume.
pub trait Page {
    /// The inventory row name this renders, verbatim from `inventory.rs`.
    /// The chrome finds the open page by it.
    fn row(&self) -> &'static str;

    /// The host's clock, in seconds, for the pass about to call
    /// [`Page::body`]. Forwarded from `App::tick` to the open page.
    ///
    /// A page whose picture turns with time — the two loading rows — keeps
    /// it and builds from it; the default drops it, for the forty pages
    /// that draw nothing time-dependent.
    fn tick(&mut self, now: f64) {
        let _ = now;
    }

    /// A host-clock time this page wants another pass at, in the seconds
    /// [`Page::tick`] is handed.
    ///
    /// Forwarded to `App::wake_at`, whose doc carries the reasoning. Row 6 is
    /// the one page that names one: its copy feedback clears itself two
    /// seconds after the press, and an idle Petra window paints nothing, so
    /// without a deadline the word `Copied!` would sit there until the
    /// operator happened to touch something else.
    ///
    /// The default asks for nothing, which is the other forty-one rows.
    fn wake_at(&mut self) -> Option<f64> {
        None
    }

    /// Build the body from this page's own state.
    fn body(&self) -> ViewNode;

    /// The skeleton cell for this component's documented skeleton state
    /// (spec 008 T020, FR-013): the one shared `skeleton` shape composed at
    /// Carbon's published blocks for this component, at the host clock
    /// `now` — a call with the right arguments, never a second drawing
    /// routine (`specs/008-petra-carbon-variants/contracts/skeleton.md`).
    ///
    /// The chrome renders it as this page's own Skeleton cell, under the
    /// page body. The default is `None`, for the pages whose slice
    /// documents no skeleton state.
    fn skeleton(&self, now: f64) -> Option<ViewNode> {
        let _ = now;
        None
    }

    /// The disabled cell(s) for this component's documented disabled
    /// state(s) (spec 008 T025, FR-022): the component's own constructor
    /// under [`gorgon_petra::component::disabled`], one cell per manifest
    /// `state` row (`contracts/disabled.md`'s binding register is keyed by
    /// those rows). One cell wraps its samples in a single `disabled()` call,
    /// so one cell is one coverage unit and one call site.
    ///
    /// The chrome renders each cell as this page's own Disabled section,
    /// beside the page body. The default is empty, for the pages whose slice
    /// documents no disabled state.
    fn disabled(&self) -> Vec<ViewNode> {
        Vec::new()
    }

    /// Built variant, modifier and state cells the body does not show
    /// (spec 005 T112): read-only and invalid states of the form family, a
    /// second form the body has no room for, and the exact constructor a
    /// `VARIANTS.md` row names as its evidence where the body reaches the
    /// same picture through a sibling. One cell is one coverage unit.
    ///
    /// The chrome renders the cells as this page's own Variants section,
    /// the first section after the body, and `lua_parity` seeds its
    /// `state.variants` from the same call. `cargo xtask gates
    /// carbon-variants` checks that every covered row with a constructor in
    /// its evidence is exhibited somewhere in the gallery. The default is
    /// empty.
    fn variants(&self) -> Vec<ViewNode> {
        Vec::new()
    }

    /// The warning cell(s) for this component's documented warning
    /// state(s) (spec 008 US4, FR-019): the component's own
    /// `*_warning` constructor, one cell per form-family component whose
    /// slice documents a warning state. One cell is one coverage unit and
    /// one call site.
    ///
    /// The chrome renders each cell as this page's own Warning section,
    /// beside the page body, and `lua_parity` seeds its `state.warning`
    /// from the same call (the seeding contract
    /// [`super::catalog::Catalog::warning_cells`] documents). The default
    /// is empty, for the pages whose slice documents no warning state.
    fn warning(&self) -> Vec<ViewNode> {
        Vec::new()
    }

    /// The size-step cell(s) for this component's built ramp (spec 008 T034,
    /// FR-025): one cell per built size step of every sized constructor the
    /// component ships — `tag_sm` / `tag` / `tag_lg` is three cells, not one.
    /// "A constructor no page calls is an untested claim" (FR-025), so this
    /// is the step census, complete or absent: a page whose component has a
    /// ramp answers for every step of it here, even when its body already
    /// shows one.
    ///
    /// The chrome renders the cells as this page's own Sizes section beside
    /// the page body, and `lua_parity` seeds its `state.sizes` from the same
    /// call (the seeding contract
    /// [`super::catalog::Catalog::size_cells`] documents). The default is
    /// empty, for the pages whose component has one height only.
    fn sizes(&self) -> Vec<ViewNode> {
        Vec::new()
    }

    /// A theme this page wants the whole catalog switched to, taken and
    /// cleared.
    ///
    /// Row 27's radio group is labelled Theme and offers Dark and Light, and
    /// until 2026-09-05 choosing Light moved a dot and nothing else. The
    /// operator: *"in here you have dark and light as options, actually
    /// implement that so I can see the light theme version."*
    ///
    /// A theme is application-wide, so a page cannot publish one; it asks,
    /// the chrome converts the mode into a `Theme`, and `App::theme_request`
    /// hands it to the host, which owns the `Presenter`. The default asks for
    /// nothing, which is forty-one of the forty-two rows.
    fn theme_request(&mut self) -> Option<ThemeMode> {
        None
    }

    /// Text this page wants on the system clipboard, taken and cleared.
    ///
    /// Row 6's Copy button had nowhere to put a string: `Page::handle` sees a
    /// route and an event and holds no handle to the window, so the control
    /// looked like it worked and dropped every press. The chrome forwards
    /// this to `App::clipboard_request`, which the host answers with
    /// `egui::Context::copy_text`.
    ///
    /// The default copies nothing.
    fn clipboard_request(&mut self) -> Option<String> {
        None
    }

    /// A system file dialog this page wants opened, taken and cleared.
    ///
    /// Row 12's ask: *"should open file explorer for searching too when
    /// clicked"*. The page's `handle` sees the press on the drop zone and
    /// records the request; the chrome takes it on the same pass and the host
    /// opens the dialog. Same shape as [`Page::clipboard_request`], and for
    /// the same reason — a page holds no window.
    fn file_request(&mut self) -> Option<FilePick> {
        None
    }

    /// Files the operator chose, by path, whether by dropping them on the
    /// window or by picking them from the dialog above.
    ///
    /// One door for both, so a page cannot come to depend on which way a file
    /// arrived.
    fn files_dropped(&mut self, paths: &[PathBuf]) {
        let _ = paths;
    }

    /// React to an activation routed to `node`, the full id path of the node
    /// the press or key landed on. Returns whether the page consumed it.
    ///
    /// The whole path, not its last segment: a press on a knob or a label
    /// names that child in the route, and a page's own control can be two
    /// segments (`pager` and `next`), so an implementation matches with
    /// [`common::path_has`].
    fn handle(&mut self, event: &InputEvent, node: &str) -> bool;

    /// React to a pointer gesture — a press, a move or release under
    /// capture, or the `GestureEnded` report — routed to `node`, with the
    /// frame the route was computed against. Returns whether the page
    /// consumed it; a consumed event is not offered to [`Page::handle`].
    ///
    /// Separate from `handle` because the chrome offers `handle` only
    /// activations (a primary press, Enter, Space), and a drag is mostly
    /// moves. The frame is here and not on `handle` because a gesture is
    /// the one thing that needs geometry: a move is a window position, and
    /// the value it names is that position along some rect only the frame
    /// has (`gorgon_petra::component::slider_value_at`).
    ///
    /// `node` is empty for a pointer move or pointer-exit that routed
    /// nowhere — the pointer is over nothing that accepts hover. A page
    /// whose surface is revealed by hover (row 38, Tooltip) closes it on
    /// that; [`common::path_has`] on an empty path matches no key, so every
    /// other page ignores it exactly as it ignores a stranger's node.
    ///
    /// The default consumes nothing, so the forty pages with no drag and no
    /// hover-revealed surface declare none. A page that declares
    /// `Interaction::Drag` on a control overrides this, or the control is
    /// dead — exactly what row 30 was.
    fn gesture(&mut self, event: &InputEvent, node: &str, frame: &PetrifiedFrame) -> bool {
        let _ = (event, node, frame);
        false
    }

    /// Close every surface named in `ids`, each an
    /// `InputPolicy::DismissOutside` surface a press landed outside of.
    ///
    /// The ids are canonical placement ids, so a page matches its own
    /// surface with [`common::dismisses`] rather than by equality: the
    /// chrome's mount path is not the page's business.
    ///
    /// The chrome delivers this **after** [`Page::handle`] has seen the
    /// press, not before as the host does (`App::dismissed`). The order
    /// matters for the one control every popup page has: a trigger that
    /// toggles. Delivered first, a press on the open trigger would close the
    /// surface and then `handle` would toggle it straight back open; the
    /// press that closes a menu by landing on its own trigger would leave
    /// the menu open. Delivered second, `handle` toggles it shut and the
    /// dismissal finds it already closed.
    ///
    /// The default ignores dismissals, for the pages with no such surface.
    fn dismissed(&mut self, ids: &[String]) {
        let _ = ids;
    }

    /// Keyboard focus moved: `node` is the canonical placement id that now
    /// holds it, `None` when nothing does. Delivered from the host's own
    /// focus tree (`App::focus_changed`), so a page never keeps a second
    /// copy of who is focused; it reacts to the move.
    ///
    /// Focus is host-owned and painted by the engine, so the forty pages
    /// with nothing revealed by focus declare none. The one that does is
    /// row 38 (Tooltip): Carbon reveals the bubble on hover *and* on focus,
    /// and the bubble is a node only the page can mount.
    fn focused(&mut self, node: Option<&str>) {
        let _ = node;
    }
}

/// Every page, in inventory order. One line per row.
pub fn all() -> Vec<Box<dyn Page>> {
    vec![
        Box::new(accordion::Accordion::default()),
        Box::new(ai_label::AiLabel::default()),
        Box::new(breadcrumb::Breadcrumb::default()),
        Box::new(button::Button::default()),
        Box::new(checkbox::Checkbox::default()),
        Box::new(code_snippet::CodeSnippet::default()),
        Box::new(contained_list::ContainedList::default()),
        Box::new(content_switcher::ContentSwitcher::default()),
        Box::new(data_table::DataTable::default()),
        Box::new(date_picker::DatePicker::default()),
        Box::new(dropdown::Dropdown::default()),
        Box::new(file_uploader::FileUploader::default()),
        Box::new(form::Form::default()),
        Box::new(inline_loading::InlineLoading::default()),
        Box::new(link::Link),
        Box::new(list::List),
        Box::new(loading::Loading::default()),
        Box::new(menu::Menu::default()),
        Box::new(menu_buttons::MenuButtons::default()),
        Box::new(modal::Modal::default()),
        Box::new(notification::Notification::default()),
        Box::new(number_input::NumberInput::default()),
        Box::new(pagination::Pagination::default()),
        Box::new(popover::Popover::default()),
        Box::new(progress_bar::ProgressBar::default()),
        Box::new(progress_indicator::ProgressIndicator),
        Box::new(radio_button::RadioButton::default()),
        Box::new(search::Search::default()),
        Box::new(select::Select::default()),
        Box::new(slider::Slider::default()),
        Box::new(structured_list::StructuredList::default()),
        Box::new(tabs::Tabs::default()),
        Box::new(tag::Tag::default()),
        Box::new(text_input::TextInput::default()),
        Box::new(tile::Tile::default()),
        Box::new(toggle::Toggle::default()),
        Box::new(toggletip::Toggletip::default()),
        Box::new(tooltip::Tooltip::default()),
        Box::new(tree_view::TreeView::default()),
        Box::new(ui_shell_header::UiShellHeader::default()),
        Box::new(ui_shell_left_panel::UiShellLeftPanel::default()),
        Box::new(ui_shell_right_panel::UiShellRightPanel::default()),
        Box::new(avatar::Avatar),
        Box::new(button_group::ButtonGroup),
        Box::new(context_menu::ContextMenu::default()),
        Box::new(drawer::Drawer::default()),
        Box::new(input_group::InputGroup::default()),
        Box::new(menubar::Menubar::default()),
        Box::new(otp::Otp::default()),
        Box::new(rating::Rating::default()),
        Box::new(textarea::Textarea::default()),
        Box::new(toggle_button::ToggleButton::default()),
        Box::new(combobox_compound::ComboboxCompoundPage::default()),
        Box::new(command_compound::CommandCompoundPage::default()),
        Box::new(calendar_compound::CalendarCompoundPage::default()),
        Box::new(data_table_compound::DataTableCompoundPage::default()),
        Box::new(selection_palette_compound::SelectionPaletteCompoundPage::default()),
    ]
}

#[cfg(test)]
mod tests {
    use super::all;
    use crate::inventory::ROWS;

    /// `all` names every inventory row exactly once, in inventory order, so
    /// the chrome's lookup by `Page::row` can never miss a built row and no
    /// two modules can claim the same one.
    #[test]
    fn every_inventory_row_has_exactly_one_page_in_inventory_order() {
        let pages = all();
        assert_eq!(pages.len(), ROWS.len());
        for (page, row) in pages.iter().zip(ROWS.iter()) {
            assert_eq!(page.row(), row.component);
        }
    }
}
