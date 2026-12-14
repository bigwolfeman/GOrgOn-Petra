//! The Carbon catalog window: one inventory row per page.
//!
//! `examples/gallery.rs` is the working page over the thirteen components
//! Petra ships today. This binary is the 42-row Carbon inventory. Wave 1
//! rows (Wave 1 and Wave 2) are built constructors. The rest say so in
//! words rather than drawing a stand-in.
//!
//! This file is the chrome only: the roster, the open page, the index pane,
//! Prev/Next and the page header. Every row's own page — its state, node
//! ids, body and handler — is a module under `page/`, reached through
//! [`Page`].

use std::ops::Range;
use std::sync::Arc;

use egui::ViewportBuilder;
use gorgon_petra::component::{
    button, content_switcher, content_switcher_item, heading, list_row, seat_cards, section, text,
};
use gorgon_petra::frame::PetrifiedFrame;
use gorgon_petra::geom::{Align, Axis};
use gorgon_petra::input::{InputEvent, KeyCode, PointerButton, Route, activates};
use gorgon_petra::layout::{ChangeSet, RowSource};
use gorgon_petra::token::{Presenter, Theme, ThemeId, ThemeMode};
use gorgon_petra::tree::{
    AxisConstraint, Constraints, InsetRefs, Interaction, NodeKind, Props, Role, TrackSize, ViewNode,
};
use gorgon_petra_egui::host::{App, FilePick, Host};

use crate::cell::Cell;
use crate::page::common::{body, column, path_has, row, sp, tok, wrapped};
use crate::page::{self, Page};

/// Inner size an interactive catalog window asks for. Not a layout pin: the
/// host lays out at whatever the compositor grants.
pub(crate) const WINDOW: [f32; 2] = [1200.0, 900.0];

const PREV: &str = "prev";
const NEXT: &str = "next";
/// The chrome's own theme switcher, and its two segments.
///
/// Deliberately specific ids. `Catalog::press` asks the open page before it
/// asks the chrome — `NEXT` is `next` and Pagination's own button routes as
/// `pager/next`, which is the collision that ordering exists to avoid — so a
/// chrome control has to carry a name no page would reuse.
const THEME: &str = "theme";
pub(crate) const THEME_DARK: &str = "theme-dark";
pub(crate) const THEME_LIGHT: &str = "theme-light";

/// Environment variable naming the theme the catalog opens in.
///
/// Same spelling as `examples/gallery.rs`'s, because it is the same binary
/// name to the hand that types it. Until 2026-09-05 this binary read no
/// theme variable at all: `catalog::run` built its presenter from
/// `default_presenter()`, which is dark and nothing else, so
/// `PETRA_GALLERY_THEME=light` in front of `--bin gallery` did exactly
/// nothing and gave no sign that it had. The operator: *"Light mode no
/// longer loads from any place I select it."*
const THEME_VAR: &str = "PETRA_GALLERY_THEME";

/// The theme the catalog opens in.
///
/// Any of the four theme names (`white`, `g10`, `g90`, `g100`), or `light`
/// and `dark` for White and Gray 100; unset opens Gray 100. An unrecognised
/// value is reported on stderr rather than silently ignored — a typo that
/// opens the wrong theme with no message is the defect this function was
/// added to fix, one layer down.
fn initial_theme() -> ThemeId {
    theme_named(std::env::var(THEME_VAR).ok().as_deref())
}

/// [`initial_theme`] without the environment read, so it is testable.
///
/// Setting a process-wide variable from a test is `unsafe` under the 2024
/// edition and races every other test in the binary; splitting the decision
/// out is what lets the decision be gated at all.
fn theme_named(value: Option<&str>) -> ThemeId {
    match value {
        Some("light") => ThemeId::White,
        Some("dark") | None => ThemeId::Gray100,
        Some(other) => ThemeId::from_name(other).unwrap_or_else(|| {
            eprintln!(
                "gallery: {THEME_VAR}={other:?} is not white, g10, g90, g100, light or dark; \
                 opening g100"
            );
            ThemeId::Gray100
        }),
    }
}

/// The shipped theme a [`ThemeId`] names.
fn theme_of(id: ThemeId) -> Theme {
    gorgon_petra::token::shipped(id)
}

/// The theme a polarity names, where only a polarity is given: the chrome's
/// two segments and row 27's radio group. Light is White and dark is
/// Gray 100, the two themes the catalog shipped before the other two.
fn theme_for_mode(mode: ThemeMode) -> ThemeId {
    match mode {
        ThemeMode::Light => ThemeId::White,
        ThemeMode::Dark => ThemeId::Gray100,
    }
}
/// Key prefix for a row in the left index (`idx-36` is Toggle).
const IDX: &str = "idx-";
/// Width of the scrolling index pane, logical units.
pub(crate) const INDEX_WIDTH: f32 = 240.0;

/// Symmetric padding from two spacing steps, horizontal first — the same
/// argument order [`InsetRefs::symmetric`] uses.
fn pad(horizontal: &str, vertical: &str) -> InsetRefs {
    InsetRefs::symmetric(tok(horizontal), tok(vertical))
}

/// One row of the 42-row index pane.
///
/// [`list_row`] with the pane's own density put back over it. The index is
/// the gallery's chrome, not a Carbon contained list on display, and the two
/// want different things: Carbon's item is `padding: $spacing-04 $spacing-05`
/// so a list of three reads as a list of three, and this pane has 42 rows to
/// fit in 900 logical units. They were one decision until `list_row` was
/// given Carbon's real inset for row 7, at which point six rows fell off the
/// bottom of the pane and two of this module's own tests went red.
///
/// Only the padding is restated. The four selection-state fills stay in the
/// component, where a fifth state would be added once rather than twice.
fn index_row(key: String, label: String, selected: bool) -> ViewNode {
    let mut node = list_row(key, label, selected);
    node.props.padding = Some(pad("spacing-03", "spacing-02"));
    node
}

/// Whether `event` should act on the node it routed to.
///
/// [`activates`] answers only for Enter or Space on the focused node. A
/// press that reaches [`Route::Pointer`] has already passed hit-test for
/// [`gorgon_petra::tree::Interaction::Click`], so acting on it is the point.
fn activated(event: &InputEvent) -> bool {
    activates(event)
        || matches!(
            event,
            InputEvent::PointerPressed {
                button: PointerButton::Primary,
                ..
            }
        )
}

fn path_idx(node: &str) -> Option<u8> {
    node.split('/')
        .find_map(|part| part.strip_prefix(IDX)?.parse().ok())
}

/// The catalog application: the paging chrome over the 42 pages.
///
/// Holds no control state of its own. Every control lives in the page
/// module that draws it (`page/`), and this struct reaches it only through
/// [`Page`].
pub struct Catalog {
    roster: Vec<Cell>,
    /// Index into `roster` of the open row.
    page: usize,
    /// One page per row, from [`page::all`], found by [`Page::row`].
    pages: Vec<Box<dyn Page>>,
    /// Dismissals the host reported for the event now being handled,
    /// held until the open page has seen the press. See
    /// [`Page::dismissed`] for why the order is inverted from the host's.
    pending_dismiss: Vec<String>,
    /// Which theme is on. The presenter is the theme's real home; this is
    /// what the switcher's two polarity segments are drawn from, so the
    /// control and the window can never disagree about which one is on.
    pub(crate) theme: ThemeId,
    /// Set by a press on the switcher, taken by the host on the next pass.
    /// `None` between presses so the theme is published once rather than
    /// republished every frame — `Presenter::publish` moves the revision on
    /// every call, and `Host::rebind_theme_if_stale` rebinds and clears the
    /// shaper cache on every move of it.
    pending_theme: Option<ThemeId>,
    /// The host's clock for the pass about to build the open page's body,
    /// forwarded from [`App::tick`] to [`Page::skeleton`]: the phase the
    /// shared skeleton shape pulses at (spec 008 T020).
    now: f64,
}

impl Default for Catalog {
    fn default() -> Self {
        let roster = Cell::roster();
        let open = roster
            .iter()
            .position(|cell| cell.row.component == "Toggle")
            .expect("the Toggle row is in the inventory");
        Self {
            roster,
            page: open,
            pages: page::all(),
            pending_dismiss: Vec::new(),
            theme: initial_theme(),
            // Published only when it is not Gray 100. `catalog::run` builds
            // the presenter from the same `initial_theme()`, so there the
            // publication is one redundant rebind. A `Catalog` built without
            // `run` (every `shots.rs` camera) starts on `default_presenter()`,
            // which is Gray 100, and without this a `PETRA_GALLERY_THEME=g10`
            // capture showed the switcher on Light over a Gray 100 picture.
            pending_theme: (initial_theme() != ThemeId::Gray100).then(initial_theme),
            now: 0.0,
        }
    }
}

/// Test-only page selection by inventory row name.
///
/// `Catalog`'s fields are private and its `Default` opens the Toggle page, so
/// a driver outside this module has no way to say which page it wants. This
/// is that way, kept test-only because the shipped window pages by input and
/// never by name.
#[cfg(test)]
impl Catalog {
    /// Open the page whose inventory row is named `component`.
    ///
    /// # Panics
    /// If no row carries that name. The message lists every row name, because
    /// the usual cause is a spelling that differs from Carbon's by one capital
    /// letter and is otherwise invisible at a call site.
    pub(crate) fn on_page(component: &str) -> Self {
        let mut app = Self::default();
        app.page = app
            .roster
            .iter()
            .position(|cell| cell.row.component == component)
            .unwrap_or_else(|| {
                panic!(
                    "no inventory row is named {component:?}. Rows:\n  {}",
                    app.roster
                        .iter()
                        .map(|cell| cell.row.component)
                        .collect::<Vec<_>>()
                        .join("\n  ")
                )
            });
        app
    }

    /// The open page's body as the page builds it now, unseated.
    ///
    /// A driver reads state back from here when the frame cannot carry it:
    /// a placement has an id, a rect and its semantics, but not the text a
    /// leaf paints, so "the panel now reads South" is a question for the
    /// tree. Never a substitute for the picture — a tree that says so and a
    /// picture that does not is the defect this catalog exists to catch.
    pub(crate) fn open_page_body(&self) -> ViewNode {
        self.page_body_raw()
    }
}

impl Catalog {
    pub(crate) fn current(&self) -> &Cell {
        &self.roster[self.page]
    }

    /// Where in `pages` the open row's page is, or `None` when the row is
    /// unbuilt and there is no page to show.
    ///
    /// # Panics
    /// If the row is built and no module in [`page::all`] claims it. That
    /// is a wiring error `page::tests` catches before it can happen live,
    /// and drawing nothing in its place would hide it.
    fn open_page_index(&self) -> Option<usize> {
        let cell = self.current();
        if !cell.is_built() {
            return None;
        }
        let index = self
            .pages
            .iter()
            .position(|page| page.row() == cell.row.component)
            .unwrap_or_else(|| {
                panic!(
                    "row {} ({}) is built but no module in page::all claims it",
                    cell.row.number, cell.row.component
                )
            });
        Some(index)
    }

    fn open_page(&self) -> Option<&dyn Page> {
        let index = self.open_page_index()?;
        Some(self.pages[index].as_ref())
    }

    fn open_page_mut(&mut self) -> Option<&mut dyn Page> {
        let index = self.open_page_index()?;
        Some(self.pages[index].as_mut())
    }

    fn prev(&mut self) {
        self.page = if self.page == 0 {
            self.roster.len() - 1
        } else {
            self.page - 1
        };
    }

    fn next(&mut self) {
        self.page = (self.page + 1) % self.roster.len();
    }

    /// Choose `mode`, unless it is already chosen.
    ///
    /// The guard is not an optimisation. `Presenter::publish` moves the
    /// revision on every call including one that republishes an identical
    /// theme, and `Host::rebind_theme_if_stale` answers that move by
    /// recomposing the vocabulary, rebuilding the typography and clearing
    /// every shaped galley. Pressing the segment that is already on would
    /// pay all of that for no change on screen.
    fn set_theme(&mut self, id: ThemeId) {
        if self.theme != id {
            self.pending_theme = Some(id);
        }
    }

    fn go_to(&mut self, number: u8) {
        if let Some(i) = self.roster.iter().position(|c| c.row.number == number) {
            self.page = i;
        }
    }

    /// Open the row named `component`, keeping every page's own state.
    ///
    /// The theme is one page's state — row 27's radio group — and the host
    /// holds whatever that page last published. So a driver that wants a
    /// light-theme photograph of some *other* row has to visit row 27,
    /// choose Light, and come back, and `shots.rs`'s `Camera::light` is that
    /// walk. Clicking the index row would do it too, but only for a row
    /// inside the pane's un-scrolled fold, which rules out half the roster.
    ///
    /// # Panics
    /// If no row carries that name.
    #[cfg(test)]
    pub(crate) fn open(&mut self, component: &str) {
        self.page = self
            .roster
            .iter()
            .position(|cell| cell.row.component == component)
            .unwrap_or_else(|| panic!("no inventory row is named {component:?}"));
    }

    fn index_pane(&self) -> ViewNode {
        let rows: Vec<ViewNode> = self
            .roster
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let key = format!("{IDX}{}", cell.row.number);
                let label = format!("{:>2}  {}", cell.row.number, cell.row.component);
                index_row(key, label, i == self.page)
            })
            .collect();
        let mut list = column("rows", sp("spacing.2xs"), rows);
        // Without this, `rows` is a `Grid` whose single column is a weighted
        // track (fills `INDEX_WIDTH`) but whose *children* still align
        // `Start` in it — each row is measured at its own text's width, not
        // stretched to the column, so "1 Accordion" comes out narrower than
        // "8 Content switcher" and the sidebar stair-steps.
        list.props.align = Some(Align::Stretch);
        let mut scroll = ViewNode::new(NodeKind::Scroll, "index")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                overscan: Some(64.0),
                ..Props::default()
            })
            // Without `Interaction::Scroll`, `route`'s `hit_test` finds no
            // placement at the pointer that accepts a wheel event — not
            // even this node itself — and the event is dropped before it
            // ever reaches a scroll offset (`input.rs`'s `hit_test` checks
            // `semantics.actions`, which is `node.interactions`, which
            // `with_props` never sets).
            .interactive(Role::Scroll, "Component index", &[Interaction::Scroll]);
        scroll
            .props
            .tokens
            .insert("background".into(), tok("surface.raised"));
        scroll = scroll.child(list);
        scroll.with_constraints(Constraints {
            horizontal: AxisConstraint {
                min: Some(INDEX_WIDTH),
                max: Some(INDEX_WIDTH),
                priority: 0,
            },
            ..Constraints::default()
        })
    }

    /// The open page's own skeleton cell — the pulse its Skeleton section
    /// card stands beside (spec 008 T020), or `None` for a page whose slice
    /// documents no skeleton state.
    ///
    /// One home for the question rather than one per caller: [`Self::page_body`]
    /// places the cell it returns, and `lua_parity`'s chrome proof seeds its
    /// `state.skeleton` from the same call, so the Lua mirror and the Rust
    /// chrome cannot disagree about which page has one or what phase it
    /// pulses at.
    pub(crate) fn skeleton_cell(&self) -> Option<ViewNode> {
        self.open_page().and_then(|page| page.skeleton(self.now))
    }

    /// The open page's own disabled cell(s) (spec 008 T025) — one per
    /// disabled state the component's slice documents, or none.
    ///
    /// One home for the question rather than one per caller, the same seam
    /// [`Self::skeleton_cell`] is: [`Self::page_body`] places the cells it
    /// returns, `lua_parity`'s chrome proof seeds its `state.disabled` from
    /// the same call, and `disabled_states.rs` reads the treatment back out
    /// of them — so the Lua mirror, the picture and the assertions can never
    /// disagree about which page has a disabled cell or what it contains.
    pub(crate) fn disabled_cells(&self) -> Vec<ViewNode> {
        self.open_page()
            .map(|page| page.disabled())
            .unwrap_or_default()
    }

    /// The open page's own variant cell(s) (spec 005 T112): the built
    /// forms and states its body does not show. The same one-home seam as
    /// [`Self::disabled_cells`]: [`Self::page_body`] places them and
    /// `lua_parity` seeds `state.variants` from this call.
    pub(crate) fn variant_cells(&self) -> Vec<ViewNode> {
        self.open_page()
            .map(|page| page.variants())
            .unwrap_or_default()
    }

    /// The open page's own warning cell(s) (spec 008 US4) — one per
    /// warning state the component's slice documents, or none.
    ///
    /// One home for the question rather than one per caller, the same seam
    /// [`Self::skeleton_cell`], [`Self::disabled_cells`] and
    /// [`Self::size_cells`] are: [`Self::page_body`] places the cells it
    /// returns, `lua_parity`'s chrome proof seeds its `state.warning` from
    /// the same call, and `warning_states.rs` reads the treatment back out
    /// of them — so the Lua mirror, the picture and the assertions can
    /// never disagree about which page has a warning cell or what it
    /// contains.
    pub(crate) fn warning_cells(&self) -> Vec<ViewNode> {
        self.open_page()
            .map(|page| page.warning())
            .unwrap_or_default()
    }

    /// The open page's size-step cell(s) (spec 008 T034, FR-025) — one per
    /// built size step of every sized constructor the component ships.
    ///
    /// One home for the question rather than one per caller, the same seam
    /// [`Self::skeleton_cell`] and [`Self::disabled_cells`] are:
    /// [`Self::page_body`] places the cells it returns, `lua_parity`'s
    /// chrome proof seeds its `state.sizes` from the same call, so the Lua
    /// mirror and the Rust chrome cannot disagree about which page has a
    /// ramp or how many steps it shows. A test can count every built step's
    /// cell here and nowhere else.
    pub(crate) fn size_cells(&self) -> Vec<ViewNode> {
        self.open_page()
            .map(|page| page.sizes())
            .unwrap_or_default()
    }

    /// The open page's body, re-seated against its card, with the page's own
    /// disabled cell(s), skeleton cell and size-step cell(s) beside it when
    /// the component has them (spec 008 T025, T020, T034).
    ///
    /// The re-seat walk is `component::seat_cards` now, shared with the Lua
    /// chrome mirror through the registry
    /// (`.agents/notes/implemented/architecture/2026-09-18-the-gallery-chrome-reaches-lua.md`).
    /// The state cells sit *beside* the body rather than inside it: each is
    /// its own top-level section, a card at the same depth as the body's
    /// cards, with the same tone and the same gap. Until 2026-12-13 only the
    /// body was re-seated, as one card even when it was a column of
    /// sections: the body's sections drew a step lighter than the state
    /// cards, with twice their gap, and a `surface.raised` fill in a state
    /// cell drew its card's own tone. Variants (spec 005 T112) come first, the
    /// forms the body has no room for; then Disabled, Warning, Skeleton
    /// and Sizes last: the disabled state is a state of the component the
    /// page displays, a warning is a validation state of the live one
    /// (FR-019), a skeleton is the placeholder for one that has not
    /// arrived, and a size step is the shape the component builds at
    /// (FR-025).
    fn page_body(&self) -> ViewNode {
        let mut sections = vec![self.page_body_raw()];
        let cells = self.variant_cells();
        if !cells.is_empty() {
            sections.push(section(
                "variants",
                "Variants",
                vec![body("variants-body", sp("spacing.md"), cells)],
            ));
        }
        let cells = self.disabled_cells();
        if !cells.is_empty() {
            sections.push(section(
                "disabled",
                "Disabled",
                vec![body("disabled-body", sp("spacing.md"), cells)],
            ));
        }
        let cells = self.warning_cells();
        if !cells.is_empty() {
            sections.push(section(
                "warning",
                "Warning",
                vec![body("warning-body", sp("spacing.md"), cells)],
            ));
        }
        if let Some(cell) = self.skeleton_cell() {
            sections.push(section(
                "skeleton",
                "Skeleton",
                vec![body("skeleton-body", sp("spacing.md"), vec![cell])],
            ));
        }
        let cells = self.size_cells();
        if !cells.is_empty() {
            sections.push(section(
                "sizes",
                "Sizes",
                vec![body("sizes-body", sp("spacing.md"), cells)],
            ));
        }
        // One column for every page, so one walk seats every card the same
        // way: `seat_cards` opens a body that is a column of sections and
        // gives its cards this column's gap.
        seat_cards(column("page-with-sections", sp("spacing.md"), sections))
    }

    fn page_body_raw(&self) -> ViewNode {
        let cell = self.current();
        match self.open_page() {
            None => {
                let letter = cell.row.slice.letter().to_ascii_lowercase();
                wrapped(
                    "unbuilt",
                    format!(
                        "This inventory row is unbuilt. No Petra component exists for {}. \
                         Anatomy, variants, sizes, and states live in slice-{letter}.md. \
                         This page does not draw a stand-in.",
                        cell.row.component
                    ),
                )
            }
            Some(page) => page.body(),
        }
    }
}

impl RowSource for Catalog {
    fn rows(&mut self, _source: &str, _range: Range<usize>) -> Vec<Arc<ViewNode>> {
        Vec::new()
    }
}

impl App for Catalog {
    fn tick(&mut self, now: f64) {
        self.now = now;
        if let Some(page) = self.open_page_mut() {
            page.tick(now);
        }
    }

    /// Forward the open page's deadline. Only the open page has one: a page
    /// the operator is not looking at has no picture to keep current.
    fn wake_at(&mut self) -> Option<f64> {
        self.open_page_mut()?.wake_at()
    }

    /// Forward the open page's theme choice, converted here.
    ///
    /// The page names a [`ThemeMode`] and the chrome turns it into a theme
    /// through [`theme_for_mode`], so the polarity-to-theme rule is written
    /// in one place rather than in whichever page happens to offer the
    /// switch. The host publishes it; see `App::theme_request`.
    /// Forward the open page's clipboard text.
    fn clipboard_request(&mut self) -> Option<String> {
        self.open_page_mut()?.clipboard_request()
    }

    fn file_request(&mut self) -> Option<FilePick> {
        self.open_page_mut()?.file_request()
    }

    /// Forwarded to the open page only. A drop lands on the window, not on a
    /// row, and delivering it to all forty-two would have forty-one pages
    /// react to a file the operator was not looking at.
    fn files_dropped(&mut self, paths: &[std::path::PathBuf]) {
        if let Some(page) = self.open_page_mut() {
            page.files_dropped(paths);
        }
    }

    /// The chrome's own switcher first, then the open page's.
    ///
    /// Both exist on purpose. The switcher in the nav row is reachable from
    /// all forty-two pages; row 27's radio group is a *demonstration* that a
    /// radio group can drive something real, and a control that names a
    /// thing and does not do it is the defect that page was built to avoid.
    /// Whichever fired last wins, and `self.theme` is written from both, so
    /// the switcher's segments still show the truth after the radio moves
    /// it.
    fn theme_request(&mut self) -> Option<Theme> {
        let id = match self.pending_theme.take() {
            Some(id) => id,
            None => theme_for_mode(self.open_page_mut()?.theme_request()?),
        };
        self.theme = id;
        Some(theme_of(id))
    }

    fn view(&mut self) -> ViewNode {
        let cell = self.current();
        let title = format!("{}  {}", cell.row.number, cell.row.component);
        let slice = match cell.row.slice {
            crate::inventory::Slice::G => "spec 009".to_owned(),
            slice => format!("slice {}", slice.letter()),
        };
        let status = if self.current().is_built() {
            "BUILT"
        } else {
            "UNBUILT"
        };

        let mut main = column(
            "main",
            sp("spacing.xl"),
            vec![
                heading("title", title),
                column(
                    "meta",
                    sp("spacing.sm"),
                    vec![text("slice", slice), text("status", status)],
                ),
                row(
                    "nav",
                    sp("spacing.md"),
                    vec![
                        button(PREV, "Prev"),
                        button(NEXT, "Next"),
                        content_switcher(
                            THEME,
                            vec![
                                content_switcher_item(
                                    THEME_DARK,
                                    "Dark",
                                    self.theme.mode() == ThemeMode::Dark,
                                ),
                                content_switcher_item(
                                    THEME_LIGHT,
                                    "Light",
                                    self.theme.mode() == ThemeMode::Light,
                                ),
                            ],
                        ),
                    ],
                ),
                self.page_body(),
            ],
        );
        main.props.padding = Some(pad("spacing.xl", "spacing.lg"));

        let mut main_scroll = ViewNode::new(NodeKind::Scroll, "main-scroll")
            .with_props(Props {
                axis: Some(Axis::Vertical),
                overscan: Some(64.0),
                ..Props::default()
            })
            .interactive(Role::Scroll, "Page content", &[Interaction::Scroll]);
        main_scroll = main_scroll.child(main);

        // Both rows of `shell` are `Weight`, not the implicit `FitContent`
        // an unspecified `rows` would give: a `FitContent` row takes its
        // content's own natural height, and this cell's content is 42 nav
        // rows — taller than the window — so the cell (and the scroll pane
        // inside it) would just grow to fit all 42 rather than being handed
        // a bounded viewport to scroll *within*. `Weight` makes the row's
        // height come from what `page` offers instead, which is what lets
        // `index_pane`'s `Scroll` report a real, shorter-than-content
        // viewport (`layout/scroll.rs`: "an `Exact` offer is honoured
        // exactly") and therefore actually have something to scroll.
        let mut shell = ViewNode::new(NodeKind::Grid, "shell").with_props(Props {
            columns: vec![
                TrackSize::Fixed { value: INDEX_WIDTH },
                TrackSize::Weight { weight: 1.0 },
            ],
            rows: vec![TrackSize::Weight { weight: 1.0 }],
            column_spacing: sp("spacing.md"),
            ..Props::default()
        });
        shell = shell.child(self.index_pane()).child(main_scroll);
        shell
            .props
            .tokens
            .insert("background".into(), tok("surface.base"));

        // `page` used to be the `Scroll`: one region, `shell` (nav and main
        // together) as its content, so scrolling moved both — the nav list
        // could never scroll on its own, only drag the whole page's main
        // content along with it. A `Scroll`'s own doc is explicit that it
        // offers its child `Unbounded` on the scrolling axis
        // (`layout/scroll.rs`), which is exactly what defeated `shell`'s
        // `Weight` row above: a row cannot divide an unbounded offer. `page`
        // is now a plain 1x1 `Grid` that passes the window's own bounded
        // size straight through to `shell`, and `index_pane` and
        // `main_scroll` each scroll their own content independently.
        let mut page = Props {
            columns: vec![TrackSize::Weight { weight: 1.0 }],
            rows: vec![TrackSize::Weight { weight: 1.0 }],
            ..Props::default()
        };
        page.tokens.insert("background".into(), tok("surface.base"));
        ViewNode::new(NodeKind::Grid, "page")
            .with_props(page)
            .child(shell)
    }

    fn handle(&mut self, event: &InputEvent, route: &Route, frame: Option<&PetrifiedFrame>) {
        self.route_event(event, route, frame);
        // The dismissals the host reported for this same event, delivered
        // now that the page has seen the press. `Page::dismissed` says why
        // this order and not the host's.
        let ids = std::mem::take(&mut self.pending_dismiss);
        if !ids.is_empty()
            && let Some(page) = self.open_page_mut()
        {
            page.dismissed(&ids);
        }
    }

    fn dismissed(&mut self, ids: &[String]) {
        self.pending_dismiss.extend_from_slice(ids);
    }

    fn focus_changed(&mut self, focused: Option<&str>) {
        if let Some(page) = self.open_page_mut() {
            page.focused(focused);
        }
    }

    fn take_changes(&mut self) -> ChangeSet {
        // The catalog rebuilds its whole tree every pass, so `All` is the
        // only honest answer. Naming individual nodes while handing back
        // fresh `Arc`s is the under-declaration
        // `ReuseState::verify_declaration` panics on in a debug build.
        ChangeSet::All
    }
}

impl Catalog {
    /// [`App::handle`] proper: the chrome's own shortcuts, then the open
    /// page's gesture hook, then the activation filter, then the page's
    /// handler, then the chrome's Prev/Next. Split from `handle` so every
    /// early return here still lands on the dismissal delivery there.
    fn route_event(&mut self, event: &InputEvent, route: &Route, frame: Option<&PetrifiedFrame>) {
        let node = match route {
            Route::Pointer { node } | Route::Keyboard { node } | Route::Raw { node } => {
                node.as_str()
            }
            // The shell resolves a reserved chord before any `App` ever sees
            // it (spec 010's interpretation order, step 1) — `Host` here
            // routes through `route_with_surfaces`, which never produces
            // this variant, so this arm cannot fire today. It is written out
            // rather than folded into the `Unrouted` arm below so a later
            // wiring change that starts producing it does not silently start
            // matching the wrong branch.
            Route::Reserved { .. } => return,
            // A pointer move or pointer-exit that landed on nothing is still
            // news to a page whose surface is revealed by hover: the pointer
            // has left the trigger for empty ground, and the tooltip has to
            // hear that or it never closes. The empty path matches no key
            // (`Page::gesture`), so no other page acts on it.
            //
            // A keystroke that routed nowhere yields the same empty path,
            // and that is load-bearing rather than incidental: the chrome's
            // own `[`, `]` and arrow paging lives *below* this match, so an
            // early return here is an early return past it. It used to sit
            // above, which is why returning was right then and is wrong now
            // — with the paging moved down, `Left` and `Right` stopped
            // turning the page whenever nothing held focus. Everything
            // downstream already guards on an empty node, so the empty path
            // costs nothing and the paging branch gets its turn.
            Route::Unrouted { .. } => match event {
                InputEvent::PointerMoved { .. } | InputEvent::PointerLeft => "",
                InputEvent::Key { .. } => "",
                _ => return,
            },
        };
        // A gesture reaches the open page before the activation filter
        // below, with the frame it was routed against: a pointer move under
        // capture is not an activation, and a page turning it into a value
        // needs a rect the route does not carry (`Page::gesture`). The route
        // named a node, so the frame is there; `App::handle`'s doc says
        // `None` comes only with an `Unrouted` route, and a first-pass
        // unrouted move has no frame to offer.
        if let Some(frame) = frame
            && self
                .open_page_mut()
                .is_some_and(|page| page.gesture(event, node, frame))
        {
            return;
        }
        // Typing is not an activation, so it never passes the filter below
        // and never reached a page. Arrow keys are the same: a command
        // palette cursor lives on Up/Down/Left/Right. Offer both to the open
        // page before the chrome's own paging, or `Left`/`Right` steal the
        // palette's cursor.
        //
        // **Typing needs a node; an arrow does not.** An edit belongs to the
        // field the route named, so an unrouted one goes nowhere. A palette
        // owns its cursor whether or not anything inside it holds focus, and
        // a command row is not a focus target — so requiring a node here is
        // exactly what let `Right` page the catalog out from under an open
        // palette. Pages that key off `path_has` decline an empty path by
        // construction (`Page::gesture`'s own doc), so offering an unrouted
        // arrow to all 42 costs nothing and is refused by 41 of them.
        let typing = matches!(event, InputEvent::Text(_))
            || matches!(
                event,
                InputEvent::Key {
                    key: KeyCode::Backspace,
                    pressed: true,
                    ..
                }
            );
        let arrow = matches!(
            event,
            InputEvent::Key {
                key: KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right,
                pressed: true,
                ..
            }
        );
        if typing || arrow {
            if (arrow || !node.is_empty())
                && let Some(page) = self.open_page_mut()
                && page.handle(event, node)
            {
                return;
            }
            if typing {
                return;
            }
        }
        // Whether this keystroke is aimed at something that accepts text.
        // The chrome pages on `[`, `]` and the arrows when the open page
        // did not consume them.
        let editing = match route {
            Route::Keyboard { node } => frame.is_some_and(|frame| {
                frame
                    .placements
                    .iter()
                    .any(|p| p.id == *node && p.semantics.role == Some(Role::TextInput))
            }),
            _ => false,
        };
        if !editing
            && let InputEvent::Key {
                key, pressed: true, ..
            } = event
        {
            match key {
                KeyCode::Left | KeyCode::Char('[') => {
                    self.prev();
                    return;
                }
                KeyCode::Right | KeyCode::Char(']') => {
                    self.next();
                    return;
                }
                _ => {}
            }
        }
        if node.is_empty() || !activated(event) {
            return;
        }
        // A press on a child (knob, label, state text) still names that
        // child in the route. Matching only the last segment dropped
        // every click that was not exactly on the interactive root, so
        // a focused toggle looked dead after the first hit.
        if let Some(number) = path_idx(node) {
            self.go_to(number);
            return;
        }
        // The open page is asked before the chrome's own Prev/Next, not
        // after. Pagination's own next button routes as `pager/next` and
        // `NEXT` is `next`, so a chrome-first `path_has` would page the
        // catalog on a press meant for the pager. That is the precedence
        // the one `else if` chain had before the split into `page/`, kept
        // rather than re-decided.
        if self
            .open_page_mut()
            .is_some_and(|page| page.handle(event, node))
        {
            return;
        }
        if path_has(node, PREV) {
            self.prev();
        } else if path_has(node, NEXT) {
            self.next();
        } else if path_has(node, THEME_DARK) {
            self.set_theme(theme_for_mode(ThemeMode::Dark));
        } else if path_has(node, THEME_LIGHT) {
            self.set_theme(theme_for_mode(ThemeMode::Light));
        }
    }
}

/// Move keyboard focus onto the sidebar row for the page now on screen, if
/// that row is currently visible.
///
/// [`gorgon_petra_egui::focus_caret::FocusCaret`] — the flying bar in the
/// index pane — tracks keyboard focus, not [`Catalog::page`]. Prev/Next and
/// the `[`/`]` shortcuts change the page without ever routing a pointer or
/// Tab event to the sidebar, so left alone the bar stays wherever it last
/// was (row 1, on a fresh [`Host`], since [`gorgon_petra::focus::FocusTree`]
/// defaults to the first focusable node) while the row's own highlight jumps
/// to the new page — two channels for "which page is open," disagreeing.
/// The operator is red-green colour blind: a fill a shade lighter is the
/// weak channel, the bar's position is the one that has to be trusted, so
/// the two must never disagree. This re-seats focus onto the open page's row
/// every time it is called; callers only call it when [`Catalog::page`]
/// actually changed, so a user tabbing around inside the page body is left
/// alone the rest of the time.
///
/// Looks the placement id up by its `idx-N` suffix rather than assuming the
/// full path, so a later reshuffle of `index_pane`'s own nesting cannot
/// silently turn this into a no-op.
///
/// **Does nothing for a row past the sidebar's fold.**
/// [`gorgon_petra::focus::FocusTree::focus`] refuses anything not focusable
/// this frame (`focus/mod.rs`'s doc: a placement is focusable only when
/// [`Placement::is_visible`] holds), and calling it here for such a row
/// would simply return its error. `gorgon-petra-egui`'s `Host` now carries a
/// scroll-into-view primitive (`Host::step_focus`, built for Tab), but nothing
/// wires it into *this* call path: Prev/Next changes `Catalog::page` without
/// ever routing a keystroke through `Host::deliver_input`, which is the only
/// place `step_focus` runs. Writing an offset here directly and hoping it
/// lands would still race `paint.rs`'s `PaintReport::blind_focus` — a
/// focused-but-invisible placement is exactly what that check exists to
/// catch (`gorgon-petra-egui/src/host.rs`'s `debug_assert!(report.is_complete())`
/// fires on it) — because a bare offset write is not synchronized with
/// petrify's own reconciliation pass the way `step_focus`'s deferred
/// `pending_focus` is. Giving Prev/Next the same primitive is future work,
/// out of `catalog.rs`'s own scope; see `.agents/notes/implemented/bug-fix/
/// 2026-09-03-no-input-path-writes-a-scroll-offset.md`.
pub(crate) fn seat_index_focus(host: &mut Host<Catalog>) {
    let Some(frame) = host.frame() else {
        return;
    };
    let suffix = format!("/{IDX}{}", host.app().current().row.number);
    let Some(row) = frame
        .placements
        .iter()
        .find(|p| p.id.ends_with(suffix.as_str()))
    else {
        return;
    };
    if !row.is_visible() {
        return;
    }
    let id = row.id.clone();
    let _ = host.focus_mut().focus(&id);
}

/// Wraps the host so the first pass can steal OS focus for Tab, and so the
/// flying focus bar can be re-seated exactly when the open page changes.
struct CatalogWindow {
    host: Host<Catalog>,
    grabbed_focus: bool,
    /// The page [`seat_index_focus`] last ran for. `None` until the first
    /// pass has placed a frame for [`seat_index_focus`] to search.
    focus_seated_for: Option<usize>,
}

impl eframe::App for CatalogWindow {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        raw_input.safe_area_insets = Some(egui::SafeAreaInsets::default());
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.grabbed_focus {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.grabbed_focus = true;
        }
        self.host.pass_in_window(&ctx, frame);
        let page = self.host.app().page;
        if self.focus_seated_for != Some(page) {
            seat_index_focus(&mut self.host);
            self.focus_seated_for = Some(page);
        }
    }
}

/// Open the catalog window. `DISPLAY` is the caller's problem.
///
/// # Errors
/// Whatever [`eframe::run_native`] reports: no display, a wgpu failure, or
/// a compositor that refuses the window.
pub fn run() -> eframe::Result<()> {
    let mut options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size(WINDOW)
            .with_active(true),
        ..eframe::NativeOptions::default()
    };
    // Latency 1, not eframe's `HIGH_THROUGHPUT` 2.
    //
    // The operator, row 30: *"Slider is laggy when moving compared to the
    // cursor under it. They should render in the same way."* The compositor
    // draws his pointer with no queue at all, so anything this window queues
    // is a gap he can see, and a slider handle is the one control whose whole
    // job is to sit under that pointer.
    //
    // `HIGH_THROUGHPUT` was chosen for the older example gallery so a caret
    // hop had a frame queued ahead and never stalled. That trade is right for
    // a *self-driven* animation, which has nothing to be measured against,
    // and wrong for *pointer tracking*, which is measured against the
    // hardware cursor on every frame. `SurfaceConfig::LOW_LATENCY` is
    // eframe's own recommendation for "GUIs with very little (or no) extra
    // GPU work", which is what a 2D component catalog is; the 160 ms caret
    // hop is about ten frames at 60 Hz and needs the host to keep asking for
    // repaints, which `FocusCaret::is_moving` already does, not a queued
    // frame.
    //
    // One frame of latency is left and cannot be removed by an application
    // that draws its own control: the pass that reads the move is the pass
    // that paints it, and that painting reaches the screen at the next vsync.
    options.wgpu_options = eframe::WgpuConfiguration::default()
        .with_surface_config(eframe::SurfaceConfig::LOW_LATENCY);
    eframe::run_native(
        "Petra Carbon catalog",
        options,
        Box::new(|cc| {
            // The presenter is built from the same `initial_theme()`
            // `Catalog::default` reads, so the window opens in the theme the
            // environment asked for rather than always in dark.
            Ok(Box::new(CatalogWindow {
                host: Host::new(
                    &cc.egui_ctx,
                    Catalog::default(),
                    Presenter::new(theme_of(initial_theme())),
                ),
                grabbed_focus: false,
                focus_seated_for: None,
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Catalog, Cell, IDX, NEXT, PREV, THEME_VAR, WINDOW, seat_index_focus, theme_named, theme_of,
    };
    use crate::cell::Content;
    use crate::page::common::find;
    use egui::{Context, Pos2, RawInput};
    use gorgon_petra::frame::{PetrifiedFrame, TransitionActivity, Viewport, petrify};
    use gorgon_petra::geom::{Point, Size};
    use gorgon_petra::input::{InputEvent, KeyCode, Modifiers, PointerButton, Route};
    use gorgon_petra::testing::{Harness, validated_with};
    use gorgon_petra::token::{Presenter, ThemeId, ThemeMode, standard_vocabulary};
    use gorgon_petra::tree::{Registry, ViewNode};
    use gorgon_petra_egui::host::{App, Host, default_presenter};
    use gorgon_petra_egui::inject::{Action, Target, inject_action};
    use gorgon_petra_egui::testing;

    /// `PETRA_GALLERY_THEME` decides the theme the window opens in.
    ///
    /// The environment read is split into [`theme_named`] so it can be
    /// gated at all: setting a process variable from a test is `unsafe`
    /// under the 2024 edition and races every other test in this binary.
    #[test]
    fn the_theme_variable_names_the_theme_the_catalog_opens_in() {
        assert_eq!(theme_named(Some("light")), ThemeId::White);
        assert_eq!(theme_named(Some("dark")), ThemeId::Gray100);
        for id in ThemeId::ALL {
            assert_eq!(
                theme_named(Some(id.as_str())),
                id,
                "{} by name",
                id.as_str()
            );
        }
        assert_eq!(
            theme_named(None),
            ThemeId::Gray100,
            "unset opens dark, which is what the catalog did before the \
             variable was read at all"
        );
        assert_eq!(
            theme_named(Some("Light")),
            ThemeId::Gray100,
            "and an unrecognised value opens dark rather than guessing; it \
             says so on stderr"
        );
        assert_eq!(
            THEME_VAR, "PETRA_GALLERY_THEME",
            "same spelling as `examples/gallery.rs`, because it is the same \
             binary name to the hand that types it"
        );
    }

    /// The frame a route into `app` would have been computed against: its
    /// own view, petrified at the catalog window. The tests below fabricate
    /// routes by path rather than by hit test, so what `handle` needs is a
    /// frame from this tree, not a route that was actually found in it.
    fn frame_of(app: &mut Catalog) -> PetrifiedFrame {
        frame_and_passes(app).0
    }

    /// [`frame_of`], and how many layout passes it took to settle its
    /// overlay room.
    fn frame_and_passes(app: &mut Catalog) -> (PetrifiedFrame, usize) {
        frame_of_root(&app.view())
    }

    /// `root` petrified as [`frame_and_passes`] petrifies a view.
    fn frame_of_root(root: &ViewNode) -> (PetrifiedFrame, usize) {
        frame_scrolled(root, Size::new(WINDOW[0], WINDOW[1]), 0.0)
    }

    /// The catalog's page scroll, as the shell names it.
    const MAIN_SCROLL: &str = "/page/shell/main-scroll";

    /// `root` petrified in a window `window` big, with the page scrolled
    /// down by `offset`.
    fn frame_scrolled(root: &ViewNode, window: Size, offset: f32) -> (PetrifiedFrame, usize) {
        // The shipped transition registry, as `Host::new` installs it: the
        // toggle page names `toggle-knob`, and a registry without it refuses
        // the tree.
        let mut registry = Registry::with_vocabulary(standard_vocabulary());
        gorgon_petra::anim::shipped_registry().declare_into(&mut registry);
        let mut harness = Harness::new();
        harness
            .state
            .scroll_offsets
            .insert(MAIN_SCROLL.to_owned(), offset);
        let viewport = Viewport::new(window, ThemeMode::Dark);
        harness.scale = viewport.scale;
        let mut ctx = harness.ctx();
        let frame = petrify(
            1,
            validated_with(root, &registry),
            &mut ctx,
            viewport,
            TransitionActivity::default(),
        );
        (frame, ctx.holding.passes)
    }

    /// Every overlay under `node`, as (path below the page body, node), a
    /// flyout inside an open menu included.
    fn overlays_under<'a>(node: &'a ViewNode, path: &str, out: &mut Vec<(String, &'a ViewNode)>) {
        for child in &node.children {
            let path = format!("{path}/{}", child.key.as_str());
            if child.semantics.role == Some(gorgon_petra::tree::Role::Overlay) {
                out.push((path.clone(), child));
            }
            overlays_under(child, &path, out);
        }
    }

    /// `node` without the subtree at `keys`, a run of keys from some node
    /// down: the page with that one overlay shut.
    fn without_path(node: &ViewNode, keys: &[&str]) -> ViewNode {
        let mut bare = node.clone();
        bare.children = node
            .children
            .iter()
            .filter(|child| !(keys.len() == 1 && child.key.as_str() == keys[0]))
            .map(|child| {
                let rest = if child.key.as_str() == keys[0] {
                    &keys[1..]
                } else {
                    keys
                };
                std::sync::Arc::new(without_path(child, rest))
            })
            .collect();
        bare
    }

    /// The axis an overlay is placed along: its anchor edge's, and down for
    /// a point, as `layout::overlay_surface` reads it.
    fn placed_along(anchor: Option<&gorgon_petra::tree::Anchor>) -> gorgon_petra::geom::Axis {
        anchor
            .and_then(gorgon_petra::tree::Anchor::node_terms)
            .map_or(gorgon_petra::geom::Axis::Vertical, |terms| {
                terms.edge.axis()
            })
    }

    /// A context menu a card holds is placed at a point on the page, not in
    /// the window: as the page scrolls, the card's room does not change and
    /// the menu moves with the card. And a press on a scrolled page opens
    /// the menu where the press landed.
    #[test]
    fn a_held_context_menu_keeps_its_room_and_its_place_as_the_page_scrolls() {
        // Short, so the page overflows and the offsets below are real.
        let window = Size::new(WINDOW[0], 300.0);
        let mut app = Catalog::on_page("Context menu");
        let tail = |frame: &PetrifiedFrame, tail: &str| {
            frame
                .placements
                .iter()
                .find(|p| p.id.ends_with(tail))
                .map(|p| p.rect)
                .unwrap_or_else(|| panic!("no placement ends with {tail}"))
        };
        let card = format!(
            "page-with-sections/{}",
            app.page_body().children[0].key.as_str()
        );
        let (still, _) = frame_scrolled(&app.view(), window, 0.0);
        assert!(
            still.scroll_overflow(MAIN_SCROLL, gorgon_petra::geom::Axis::Vertical) > 200.0,
            "the page must overflow the short window for this test to scroll it"
        );
        let held = tail(&still, &card);
        let menu = tail(&still, "/ctx");
        for offset in [60.0, 140.0, 200.0] {
            let (scrolled, _) = frame_scrolled(&app.view(), window, offset);
            let now = tail(&scrolled, &card);
            assert_eq!(
                (now.w, now.h),
                (held.w, held.h),
                "scrolling by {offset} changed the card's room"
            );
            assert_eq!(now.y, held.y - offset);
            let moved = tail(&scrolled, "/ctx");
            assert_eq!((moved.x, moved.y), (menu.x, menu.y - offset));
        }

        // Shut the menu, scroll the shut page, and press the trigger. The
        // page is shorter with the menu shut, so the offset is one the shut
        // page can take.
        let press = |pos: Point| InputEvent::PointerPressed {
            pos,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let trigger = |frame: &PetrifiedFrame| {
            let placed = frame
                .placements
                .iter()
                .find(|p| p.id.ends_with("/show-ctx"))
                .expect("the trigger");
            (
                Route::Pointer {
                    node: placed.id.clone(),
                },
                Point::new(placed.rect.x + 4.0, placed.rect.y + 4.0),
            )
        };
        let (route, pos) = trigger(&still);
        app.handle(&press(pos), &route, Some(&still));
        let (shut, _) = frame_scrolled(&app.view(), window, 0.0);
        assert!(
            !shut.placements.iter().any(|p| p.id.ends_with("/ctx")),
            "the first press shuts the menu that was open at rest"
        );
        let offset =
            (shut.scroll_overflow(MAIN_SCROLL, gorgon_petra::geom::Axis::Vertical) / 2.0).floor();
        assert!(offset > 20.0, "the shut page must still scroll");
        let (shut, _) = frame_scrolled(&app.view(), window, offset);
        let (route, pos) = trigger(&shut);
        app.handle(&press(pos), &route, Some(&shut));
        let (opened, _) = frame_scrolled(&app.view(), window, offset);
        let menu = tail(&opened, "/ctx");
        assert_eq!(
            (menu.x, menu.y),
            (pos.x, pos.y),
            "the menu opens where the press landed on the scrolled page"
        );
    }

    /// A held card never moves its controls across an overlay's placement
    /// axis. For each overlay a card holds, the page is laid out with that
    /// one overlay shut and again with it open: every control in the card,
    /// its own trigger included, keeps the x it has (the y, for an overlay
    /// beside its trigger). Room along the placement axis may move what
    /// follows; across it, the overlay is shifted to fit instead
    /// (`layout::hold`).
    #[test]
    fn every_trigger_in_a_held_card_keeps_its_place_across_its_overlay() {
        use gorgon_petra::geom::Axis;
        let mut app = Catalog::default();
        let mut moved = Vec::new();
        let mut triggers = 0;
        for index in 0..app.roster.len() {
            app.page = index;
            if !app.current().is_built() {
                continue;
            }
            let page = app.current().row.component;
            let column = app.page_body();
            let root = app.view();
            // A window tall enough that no page scrolls: an overlay that
            // makes the page overflow brings in the scroll bar, whose gutter
            // narrows the page, and that is not room across the row.
            let tall = Size::new(WINDOW[0], 8000.0);
            let (open, _) = frame_scrolled(&root, tall, 0.0);
            let find = |frame: &PetrifiedFrame, tail: &str| {
                frame
                    .placements
                    .iter()
                    .find(|p| p.id.ends_with(tail))
                    .map(|p| (p.id.clone(), p.rect))
            };
            for card in &column.children {
                let card_path = format!("page-with-sections/{}", card.key.as_str());
                let mut found = Vec::new();
                overlays_under(card, &card_path, &mut found);
                let overlay_ids: Vec<String> = found
                    .iter()
                    .filter_map(|(path, _)| find(&open, &format!("/{path}")).map(|(id, _)| id))
                    .collect();
                let in_card = format!("/{card_path}/");
                for (path, node) in &found {
                    let Some((own, _)) = find(&open, &format!("/{path}")) else {
                        continue;
                    };
                    let anchor = node.props.anchor.as_ref();
                    let axis = placed_along(anchor);
                    let trigger = match anchor {
                        Some(gorgon_petra::tree::Anchor::Sibling { key, .. }) => {
                            let parent = path.rsplit_once('/').map_or("", |(head, _)| head);
                            Some(format!("/{parent}/{}", key.as_str()))
                        }
                        Some(gorgon_petra::tree::Anchor::Node { id, .. }) => Some(id.clone()),
                        _ => None,
                    };
                    let keys: Vec<&str> = path.split('/').collect();
                    let (shut, _) = frame_scrolled(&without_path(&root, &keys), tall, 0.0);
                    let across = |rect: gorgon_petra::geom::Rect| match axis {
                        Axis::Vertical => rect.x,
                        Axis::Horizontal => rect.y,
                    };
                    if let Some(trigger) = &trigger
                        && find(&shut, trigger).is_some()
                    {
                        triggers += 1;
                    }
                    for placed in open.placements.iter().filter(|p| {
                        p.id.contains(&in_card)
                            && !overlay_ids.iter().any(|o| p.id.starts_with(o.as_str()))
                    }) {
                        let Some(before) = shut.placements.iter().find(|p| p.id == placed.id)
                        else {
                            continue;
                        };
                        let (b, a) = (across(before.rect), across(placed.rect));
                        if (b - a).abs() > 0.01 {
                            moved.push(format!(
                                "{page}: opening `{own}` moved `{}` across, from {b} to {a}",
                                placed.id
                            ));
                        }
                    }
                }
            }
        }
        assert!(moved.is_empty(), "{}", moved.join("\n"));
        assert!(triggers > 12, "only {triggers} triggers were found");
    }

    #[test]
    #[ignore = "a timing probe, run by hand"]
    fn frame_cost_of_pages() {
        fn median(mut v: Vec<f64>) -> f64 {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        }
        let mut registry = Registry::with_vocabulary(standard_vocabulary());
        gorgon_petra::anim::shipped_registry().declare_into(&mut registry);
        for name in [
            "Button",
            "Data table",
            "Toggle",
            "Popover",
            "Menu",
            "Tooltip",
        ] {
            let mut app = Catalog::default();
            let Some(index) = (0..app.roster.len()).find(|&i| {
                app.page = i;
                app.current().row.component == name
            }) else {
                continue;
            };
            app.page = index;
            let root = app.view();
            let viewport = Viewport::new(Size::new(WINDOW[0], WINDOW[1]), ThemeMode::Dark);
            let mut cold = Vec::new();
            for _ in 0..15 {
                let mut harness = Harness::new();
                harness.scale = viewport.scale;
                let start = std::time::Instant::now();
                let _ = petrify(
                    1,
                    validated_with(&root, &registry),
                    &mut harness.ctx(),
                    viewport,
                    TransitionActivity::default(),
                );
                cold.push(start.elapsed().as_secs_f64() * 1e3);
            }
            let mut harness = Harness::new();
            harness.scale = viewport.scale;
            let mut warm = Vec::new();
            let mut passes = 0;
            for _ in 0..40 {
                let mut ctx = harness.ctx();
                let start = std::time::Instant::now();
                let _ = petrify(
                    1,
                    validated_with(&root, &registry),
                    &mut ctx,
                    viewport,
                    TransitionActivity::default(),
                );
                warm.push(start.elapsed().as_secs_f64() * 1e3);
                passes = ctx.holding.passes;
            }
            println!(
                "frame-cost {name:12} cold {:7.2} ms  warm {:7.2} ms  passes {passes}",
                median(cold),
                median(warm)
            );
        }
    }

    fn tree_contains_text(node: &ViewNode, needle: &str) -> bool {
        node.props
            .text
            .as_deref()
            .is_some_and(|text| text.contains(needle))
            || node
                .children
                .iter()
                .any(|child| tree_contains_text(child, needle))
    }

    fn press(app: &mut Catalog, tail: &str) {
        let frame = frame_of(app);
        app.handle(
            &InputEvent::PointerPressed {
                pos: Point::ZERO,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            },
            &Route::Pointer {
                node: format!("/page/root/{tail}"),
            },
            Some(&frame),
        );
    }

    fn key(app: &mut Catalog, code: KeyCode) {
        let frame = frame_of(app);
        app.handle(
            &InputEvent::Key {
                key: code,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            &Route::Unrouted {
                reason: "catalog test".into(),
            },
            Some(&frame),
        );
    }

    /// One Tab keystroke as the platform reports it — the real path a
    /// physical keyboard or a driver's synthetic key takes, unlike [`key`]
    /// above (which calls [`Catalog::handle`] directly and never reaches
    /// [`gorgon_petra_egui::host::Host::deliver_input`]'s own traversal).
    fn tab_key(shift: bool) -> RawInput {
        let mut input = RawInput::default();
        input.events.push(egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: if shift {
                egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::NONE
            },
        });
        input
    }

    fn sized(mut input: RawInput) -> RawInput {
        input.screen_rect = Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(WINDOW[0], WINDOW[1]),
        ));
        input
    }

    /// The catalog's tests run at the window the catalog asks for (`WINDOW`),
    /// not at egui's default screen rect (10000×10000 tall): the index pane
    /// would then be as tall as its content and the five scroll tests would
    /// have nothing to scroll. These are one-line sizings of
    /// `gorgon_petra_egui::testing`'s procedure — the DD1 alias shape, with
    /// the procedure itself living in one place (DD9).
    fn headless() -> Context {
        testing::headless_with(sized(RawInput::default()))
    }

    fn construct<A: App>(app: A) -> (Context, Host<A>) {
        testing::construct_in(headless(), app, default_presenter())
    }

    fn boot<A: App>(app: A) -> (Context, Host<A>) {
        testing::boot_in(
            headless(),
            app,
            default_presenter(),
            sized(RawInput::default()),
        )
    }

    fn step<A: App>(ctx: &Context, host: &mut Host<A>, input: RawInput) -> std::time::Duration {
        testing::step(ctx, host, sized(input))
    }

    fn accepted(tree: &ViewNode) {
        let mut registry = gorgon_petra::tree::Registry::with_vocabulary(
            gorgon_petra::token::standard_vocabulary(),
        );
        gorgon_petra::anim::shipped_registry().declare_into(&mut registry);
        if let Err(errors) = gorgon_petra::tree::validate(tree, &registry) {
            panic!("the catalog's own tree is not acceptable: {errors}");
        }
    }

    #[test]
    fn the_catalog_opens_on_the_toggle_page() {
        let app = Catalog::default();
        assert_eq!(app.current().row.component, "Toggle");
        assert_eq!(app.current().row.number, 36);
        assert!(app.current().is_built());
        let tree = Catalog::default().view();
        assert!(tree_contains_text(&tree, "36  Toggle"));
        assert!(tree_contains_text(&tree, "slice F"));
        assert!(tree_contains_text(&tree, "BUILT"));
        // The page body is the Toggle page's: `page::toggle` owns these ids.
        assert!(find(&tree, "toggle-default-off").is_some());
        assert!(find(&tree, "toggle-default-on").is_some());
        assert!(find(&tree, "toggle-sm-off").is_some());
        assert!(find(&tree, "toggle-sm-on").is_some());
    }

    #[test]
    fn prev_and_next_wrap_through_all_forty_two_rows() {
        let mut app = Catalog::default();
        assert_eq!(app.current().row.component, "Toggle");
        press(&mut app, NEXT);
        assert_eq!(app.current().row.component, "Toggletip");
        press(&mut app, PREV);
        assert_eq!(app.current().row.component, "Toggle");
        press(&mut app, PREV);
        assert_eq!(app.current().row.component, "Tile");

        app.page = 0;
        press(&mut app, PREV);
        assert_eq!(
            app.current().row.number,
            crate::inventory::ROWS.last().unwrap().number
        );
        press(&mut app, NEXT);
        assert_eq!(app.current().row.number, 1);
    }

    #[test]
    fn left_and_right_keys_page_the_catalog() {
        let mut app = Catalog::default();
        key(&mut app, KeyCode::Right);
        assert_eq!(app.current().row.component, "Toggletip");
        key(&mut app, KeyCode::Left);
        assert_eq!(app.current().row.component, "Toggle");
        key(&mut app, KeyCode::Char(']'));
        assert_eq!(app.current().row.component, "Toggletip");
        key(&mut app, KeyCode::Char('['));
        assert_eq!(app.current().row.component, "Toggle");
    }

    #[test]
    fn an_unbuilt_page_names_the_slice_file_and_does_not_fake_a_component() {
        // All 42 inventory rows are built constructors as of this change
        // (`cell::BUILT` covers every row), so there is no live unbuilt row
        // left for the catalog to page to. The `Content::Unbuilt` arm in
        // `page_body` and the "UNBUILT" status text are still real code
        // paths (a future inventory addition lands unbuilt first), so this
        // test drives them directly by substituting an unbuilt `Cell` for a
        // real one rather than asserting on a fake component.
        let mut app = Catalog::default();
        let row = app.roster[0].row;
        assert_eq!(row.component, "Accordion");
        app.roster[0] = Cell {
            row,
            content: Content::Unbuilt,
        };
        app.page = 0;
        assert!(!app.current().is_built());
        let tree = app.view();
        assert!(tree_contains_text(&tree, "1  Accordion"));
        assert!(tree_contains_text(&tree, "UNBUILT"));
        assert!(tree_contains_text(&tree, "slice-a.md"));
        assert!(tree_contains_text(&tree, "unbuilt"));
        assert!(find(&tree, "toggle-default-off").is_none());
        accepted(&tree);
    }

    #[test]
    fn the_toggle_page_tree_is_accepted() {
        accepted(&Catalog::default().view());
    }

    #[test]
    fn every_built_page_tree_is_accepted() {
        let mut app = Catalog::default();
        for index in 0..app.roster.len() {
            app.page = index;
            if !app.current().is_built() {
                continue;
            }
            accepted(&app.view());
        }
    }

    /// A state section is a card, and what sits in it is re-seated against
    /// it the way the page body is. Until 2026-12-13 it was not: a fill
    /// bound to `surface.raised` inside Variants, Disabled, Warning,
    /// Skeleton or Sizes resolved to the card's own tone, so the right
    /// panel's Variants cell and every disabled tag drew no edge at all.
    #[test]
    fn every_state_section_re_seats_what_it_holds() {
        fn no_card_tone(node: &ViewNode, page: &str, section: &str) {
            for child in &node.children {
                for (slot, token) in &child.props.tokens {
                    assert_ne!(
                        token.as_str(),
                        "surface.raised",
                        "{page}: `{}` in {section} binds {slot} to the card's own tone",
                        child.key.as_str()
                    );
                }
                no_card_tone(child, page, section);
            }
        }
        let mut app = Catalog::default();
        let mut seen = 0;
        for index in 0..app.roster.len() {
            app.page = index;
            if !app.current().is_built() {
                continue;
            }
            let page = app.current().row.component;
            let tree = app.page_body();
            // The state sections are the top-level column's own children;
            // a search from the root could land on a node of the same key
            // inside the page body first.
            for card in tree.children.iter().skip(1) {
                let section = card.key.as_str();
                no_card_tone(card, page, section);
                seen += 1;
            }
        }
        assert!(seen > 0, "no page carried a state section to check");
    }

    /// Every card on a page wears one tone and stands one gap from the next.
    ///
    /// A card is the first node with a fill on the way down from the page's
    /// column; fill-less containers on the way are looked through. Until
    /// 2026-12-13 a page whose body was a column of sections drew those
    /// sections a layer step lighter than the state cards below them
    /// (`seat_card` took the fill-less column for the card), with the body
    /// column's own gap: Tag's Tags and Colours stood 32 apart, every other
    /// pair 12.
    #[test]
    fn every_card_in_the_catalog_has_one_tone_and_one_gap() {
        fn cards<'a>(node: &'a ViewNode, path: &str, out: &mut Vec<(String, &'a ViewNode)>) {
            for child in &node.children {
                let path = format!("{path}/{}", child.key.as_str());
                if child.props.tokens.contains_key("background") {
                    out.push((path, child));
                } else {
                    cards(child, &path, out);
                }
            }
        }
        // One tone and one gap across the whole catalog, not only within a
        // page: a page whose cards all sat in its own column was uniform
        // with itself and still one step lighter, and twice as far apart,
        // as every other page.
        let mut first_tone: Option<String> = None;
        let mut first_gap: Option<f32> = None;
        let mut app = Catalog::default();
        let mut checked = 0;
        for index in 0..app.roster.len() {
            app.page = index;
            if !app.current().is_built() {
                continue;
            }
            let page = app.current().row.component;
            let column = app.page_body();
            let mut found = Vec::new();
            cards(&column, "page-with-sections", &mut found);
            for (path, card) in &found {
                let tone = card.props.tokens["background"].as_str();
                let first = first_tone.get_or_insert_with(|| tone.to_owned());
                assert_eq!(
                    tone, first,
                    "{page}: `{path}` is `{tone}`, the catalog's first card is `{first}`"
                );
            }
            let frame = frame_of(&mut app);
            let mut rects: Vec<(String, gorgon_petra::geom::Rect)> = found
                .iter()
                .map(|(path, _)| {
                    let tail = format!("/{path}");
                    let placed = frame
                        .placements
                        .iter()
                        .find(|p| p.id.ends_with(&tail))
                        .unwrap_or_else(|| panic!("{page}: `{path}` is not placed"));
                    (path.clone(), placed.rect)
                })
                .collect();
            rects.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
            let gaps: Vec<(String, f32)> = rects
                .windows(2)
                .filter(|pair| pair[1].1.y >= pair[0].1.y + pair[0].1.h)
                .map(|pair| (pair[1].0.clone(), pair[1].1.y - (pair[0].1.y + pair[0].1.h)))
                .collect();
            for (path, gap) in &gaps {
                let first = *first_gap.get_or_insert(*gap);
                assert!(
                    (gap - first).abs() < 0.5,
                    "{page}: `{path}` stands {gap} below the card above it, the catalog's \
                     first gap is {first}"
                );
            }
            checked += 1;
        }
        assert!(checked > 40, "only {checked} pages were checked");
    }

    /// A bubble a page shows mounted at rest (the bubble is the variant)
    /// stays inside the card that holds it, on every page.
    ///
    /// An anchored overlay reserves no layout room, on purpose: a live
    /// tooltip must not shove the page. A card shows its component at rest,
    /// so `seat_card` makes each container that declares an overlay hold it
    /// (`Props::holds_overlays`): the container grows by the room the open
    /// overlay takes. Until 2026-12-13 nothing did, and twelve pages covered
    /// their own headings, the next card and the nav. The pixels showed it;
    /// this test holds it from the frame record.
    #[test]
    fn every_bubble_shown_at_rest_stays_inside_its_card() {
        use gorgon_petra::tree::Role;
        // Every overlay, a flyout inside an open menu included.
        fn overlays(node: &ViewNode, path: &str, out: &mut Vec<String>) {
            for child in &node.children {
                let path = format!("{path}/{}", child.key.as_str());
                if child.semantics.role == Some(Role::Overlay) {
                    out.push(path.clone());
                }
                overlays(child, &path, out);
            }
        }
        let mut app = Catalog::default();
        let mut spilling = Vec::new();
        let mut unsettled = Vec::new();
        let mut held = 0;
        for index in 0..app.roster.len() {
            app.page = index;
            if !app.current().is_built() {
                continue;
            }
            let page = app.current().row.component;
            let column = app.page_body();
            let (frame, passes) = frame_and_passes(&mut app);
            // A frame that used every pass stopped at the bound, not at a
            // settled room: its overlays sit wherever the last pass left them.
            if passes >= gorgon_petra::layout::hold::MAX_ROOM_PASSES {
                unsettled.push(format!("{page}: {passes} passes"));
            }
            let rect = |path: &str| {
                let tail = format!("/{path}");
                frame
                    .placements
                    .iter()
                    .find(|p| p.id.ends_with(&tail))
                    .map(|p| p.rect)
            };
            for card in &column.children {
                let card_path = format!("page-with-sections/{}", card.key.as_str());
                let Some(outer) = rect(&card_path) else {
                    continue;
                };
                let mut found = Vec::new();
                overlays(card, &card_path, &mut found);
                for path in found {
                    let Some(r) = rect(&path) else { continue };
                    held += 1;
                    let inside = r.x >= outer.x - 0.5
                        && r.y >= outer.y - 0.5
                        && r.x + r.w <= outer.x + outer.w + 0.5
                        && r.y + r.h <= outer.y + outer.h + 0.5;
                    if !inside {
                        spilling.push(format!("{page}: `{path}` at {r:?} leaves {outer:?}"));
                    }
                }
            }
        }
        assert!(spilling.is_empty(), "{}", spilling.join("\n"));
        assert!(unsettled.is_empty(), "{}", unsettled.join("\n"));
        // The twelve pages that spilled until 2026-12-13 show more than one
        // bubble each, so a walk that found none is a broken walk.
        assert!(held > 12, "only {held} bubbles were found at rest");
    }

    #[test]
    fn the_index_lists_every_inventory_row() {
        let tree = Catalog::default().view();
        assert!(find(&tree, "idx-1").is_some());
        assert!(find(&tree, "idx-36").is_some());
        assert!(find(&tree, "idx-42").is_some());
        assert!(find(&tree, "idx-43").is_some());
        assert!(find(&tree, &format!("idx-{}", crate::inventory::ROWS.len())).is_some());
        assert!(
            find(&tree, "idx-36").unwrap().semantics.selected,
            "the open page is selected in the index"
        );
        assert!(!find(&tree, "idx-1").unwrap().semantics.selected);
    }

    #[test]
    fn clicking_an_index_row_opens_that_page() {
        let mut app = Catalog::default();
        press(&mut app, "idx-1");
        assert_eq!(app.current().row.component, "Accordion");
        press(&mut app, "idx-36");
        assert_eq!(app.current().row.component, "Toggle");
    }

    /// `seat_index_focus` must land the flying focus bar on the row for the
    /// page a fresh [`Host`] actually opened, not row 1 — the default
    /// [`gorgon_petra::focus::FocusTree`] falls back to on an untouched
    /// tree. A caret still parked on row 1 while row 36's fill is selected
    /// is exactly the two-channels-disagree defect this exists to close.
    #[test]
    fn seat_index_focus_moves_the_caret_off_row_one_onto_the_open_page() {
        // Page 23, Pagination — the exact row the audit's own before-picture
        // named ("the highlight is correctly on 23 Pagination but the blue
        // bar is still under 1 Accordion") and, unlike the default Toggle
        // page, still inside the sidebar's un-scrolled fold, so this proves
        // the fix without also depending on scrolling (`seat_index_focus`
        // does not scroll; see its doc).
        let mut app = Catalog::default();
        app.go_to(23);
        let (_, mut host) = boot(app);
        assert!(
            host.focus()
                .current()
                .is_some_and(|id| id.ends_with("/idx-1")),
            "a fresh host defaults focus to the first nav row, got {:?}",
            host.focus().current()
        );

        seat_index_focus(&mut host);

        assert!(
            host.focus()
                .current()
                .is_some_and(|id| id.ends_with("/idx-23")),
            "focus must move to Pagination's own row (idx-23), the page \
             this host actually opened; got {:?}",
            host.focus().current()
        );
    }

    /// `index_pane`'s `Scroll` must have a *bounded* viewport of its own to
    /// scroll within — shorter than 42 rows — rather than growing to fit
    /// all of them, which is what let row 42 through the window's bottom
    /// edge with nothing to scroll. Before `shell`'s `rows` track was made
    /// `Weight` (this file's own fix), this node measured at its full
    /// content height instead.
    #[test]
    fn the_index_pane_has_a_bounded_viewport_shorter_than_its_content() {
        let (_, host) = boot(Catalog::default());

        let frame = host.frame().expect("a completed pass has a frame");
        let index = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with("/index"))
            .expect("the index pane is placed");
        let last_row = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}42")))
            .expect("row 42 is placed");
        assert!(
            index.rect.h < last_row.rect.y + last_row.rect.h,
            "the index pane's own viewport ({:?}) must be shorter than its \
             content (row 42 ends at {}), or it has nothing to scroll",
            index.rect,
            last_row.rect.y + last_row.rect.h
        );
        assert!(
            !last_row.is_visible(),
            "row 42 must start outside that viewport, or this test proves \
             nothing"
        );
    }

    /// Writing a new offset into [`gorgon_petra_egui::host::Host::state_mut`]
    /// — the mechanism [`seat_index_focus`] itself uses once a row is
    /// scrolled out of view — must bring row 42 into the index pane's
    /// viewport on the next pass. This is *not* a test of the mouse wheel:
    /// [`gorgon_petra_egui::inject::Action::Scroll`] was tried here first
    /// and never moved `state().scroll_offsets` at all — nothing in
    /// `gorgon-petra-egui`'s `host.rs` translates a routed
    /// [`gorgon_petra::input::InputEvent::Scroll`] into a scroll-offset
    /// write (`grep scroll_offsets` across the crate turns up only test
    /// harnesses setting it directly, this one included). That gap is
    /// outside `catalog.rs`; see this audit's report.
    #[test]
    fn writing_the_index_pane_scroll_offset_reveals_row_forty_two() {
        let (ctx, mut host) = boot(Catalog::default());

        let index_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with("/index"))
            .expect("the index pane is placed")
            .id
            .clone();
        // A fresh host's focus defaults to row 1, which this offset is
        // about to scroll out of view. Move focus to the always-visible
        // Next button first: a placement that is focused this pass and then
        // goes invisible next pass is exactly `PaintReport::blind_focus`,
        // which `host.rs`'s own `debug_assert!(report.is_complete())` would
        // otherwise catch on the very next `step`.
        let next_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{NEXT}")))
            .expect("the Next button is placed")
            .id
            .clone();
        host.focus_mut()
            .focus(&next_id)
            .expect("the Next button is focusable");
        host.state_mut().scroll_offsets.insert(index_id, 100_000.0);
        step(&ctx, &mut host, RawInput::default());

        let row_42 = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}42")))
            .expect("row 42 is still placed after scrolling");
        assert!(
            row_42.is_visible(),
            "a large enough offset must bring row 42 into the index pane's \
             viewport"
        );
    }

    /// The real path a physical mouse takes — [`inject_action`]'s
    /// `Action::Scroll` over the index pane — now does what the test above
    /// did by writing `state_mut().scroll_offsets` directly.
    /// `Host::apply_scroll` is the piece that used to be missing; see its
    /// doc in `gorgon-petra-egui`'s `host.rs`.
    #[test]
    fn wheeling_over_the_index_pane_writes_a_scroll_offset_and_shifts_the_frame() {
        let (ctx, mut host) = boot(Catalog::default());

        let index_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with("/index"))
            .expect("the index pane is placed")
            .id
            .clone();
        let next_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{NEXT}")))
            .expect("the Next button is placed")
            .id
            .clone();
        // Same reason as the direct-write test above: row 1 holds focus by
        // default, and a modest scroll can carry it out of view.
        host.focus_mut()
            .focus(&next_id)
            .expect("the Next button is focusable");
        let row_1_y_before = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}1")))
            .expect("row 1 is placed")
            .rect
            .y;

        let mut raw = RawInput::default();
        // egui's own doc on `Event::MouseWheel`: a *negative* Y moves the
        // content *up* — scrolling down the list, toward row 42.
        inject_action(
            &mut host,
            &Target::NodeId(index_id.clone()),
            &Action::Scroll {
                delta: Size::new(0.0, -200.0),
            },
            &mut raw,
        )
        .expect("the index pane resolves a point to scroll from");
        step(&ctx, &mut host, raw);

        assert_eq!(
            host.state().scroll_offsets.get(&index_id).copied(),
            Some(200.0),
            "a 200-unit wheel delta must write a 200-unit offset — nothing \
             this small should have clamped"
        );
        let row_1_y_after = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}1")))
            .expect("row 1 is still placed")
            .rect
            .y;
        assert!(
            row_1_y_after < row_1_y_before,
            "the index pane's content must have shifted up: row 1 was at \
             {row_1_y_before}, is now at {row_1_y_after}"
        );
    }

    /// The offset a wheel writes clamps at both ends: it cannot scroll past
    /// row 42, and scrolling back up cannot go negative.
    #[test]
    fn wheeling_past_either_end_of_the_index_pane_clamps_the_offset() {
        let (ctx, mut host) = boot(Catalog::default());

        let index_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with("/index"))
            .expect("the index pane is placed")
            .id
            .clone();
        let next_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{NEXT}")))
            .expect("the Next button is placed")
            .id
            .clone();
        host.focus_mut()
            .focus(&next_id)
            .expect("the Next button is focusable");

        let mut down = RawInput::default();
        inject_action(
            &mut host,
            &Target::NodeId(index_id.clone()),
            &Action::Scroll {
                delta: Size::new(0.0, -1_000_000.0),
            },
            &mut down,
        )
        .unwrap();
        step(&ctx, &mut host, down);
        let offset_at_bottom = host
            .state()
            .scroll_offsets
            .get(&index_id)
            .copied()
            .expect("a huge downward wheel must have written an offset");
        let row_42 = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}42")))
            .expect("row 42 is placed");
        assert!(
            row_42.is_visible(),
            "the far end of a million-unit scroll must show the last row"
        );

        // Scrolling the same enormous amount again must land on the exact
        // same offset — proof this is a clamp, not a number so large the
        // picture merely happens to still show row 42.
        let mut down_again = RawInput::default();
        inject_action(
            &mut host,
            &Target::NodeId(index_id.clone()),
            &Action::Scroll {
                delta: Size::new(0.0, -1_000_000.0),
            },
            &mut down_again,
        )
        .unwrap();
        step(&ctx, &mut host, down_again);
        assert_eq!(
            host.state().scroll_offsets.get(&index_id).copied(),
            Some(offset_at_bottom),
            "a second identical over-scroll must not move the offset past \
             its clamp"
        );

        let mut up = RawInput::default();
        inject_action(
            &mut host,
            &Target::NodeId(index_id.clone()),
            &Action::Scroll {
                delta: Size::new(0.0, 1_000_000.0),
            },
            &mut up,
        )
        .unwrap();
        step(&ctx, &mut host, up);
        let offset_at_top = host
            .state()
            .scroll_offsets
            .get(&index_id)
            .copied()
            .unwrap_or(0.0);
        assert_eq!(
            offset_at_top, 0.0,
            "a million-unit scroll back up must clamp at zero, not go negative"
        );
        let row_1 = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}1")))
            .expect("row 1 is placed");
        assert!(
            row_1.is_visible(),
            "scrolling back to zero must show row 1 again"
        );
    }

    /// FR-025's reachability promise, for the one part of the catalog large
    /// enough to hide behind its own scroll: Tab from row 30 — the last row
    /// visible on a fresh load — must reach row 31, and the index pane must
    /// have scrolled by the time it does.
    #[test]
    fn tab_from_the_last_visible_row_scrolls_the_index_pane_to_reveal_row_thirty_one() {
        let (ctx, mut host) = boot(Catalog::default());

        let row_30_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}30")))
            .expect("row 30 is placed and visible on a fresh load")
            .id
            .clone();
        host.focus_mut()
            .focus(&row_30_id)
            .expect("row 30 is focusable before any scroll");
        assert!(
            host.frame()
                .unwrap()
                .placements
                .iter()
                .find(|p| p.id.ends_with(&format!("/{IDX}31")))
                .is_some_and(|row_31| !row_31.is_visible()),
            "row 31 must start outside the viewport, or this test proves \
             nothing"
        );

        step(&ctx, &mut host, tab_key(false));

        assert!(
            host.focus()
                .current()
                .is_some_and(|id| id.ends_with(&format!("/{IDX}31"))),
            "Tab from row 30 must land on row 31, got {:?}",
            host.focus().current()
        );
        let row_31 = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}31")))
            .expect("row 31 is placed after the scroll");
        assert!(
            row_31.is_visible(),
            "row 31 must be on screen once Tab has moved to it, not merely \
             focused off screen"
        );

        // One more empty pass: `Host::step_focus` defers the actual
        // `FocusTree::focus` call to after this pass's own reconciliation
        // (`Host::pending_focus`'s doc), so the ring itself lands one frame
        // later — the same "seat it after petrify" shape
        // `enter_open_modal` already uses. This pass must settle without
        // tripping `PaintReport::blind_focus`'s `debug_assert`.
        step(&ctx, &mut host, RawInput::default());
        assert!(
            host.focus()
                .current()
                .is_some_and(|id| id.ends_with(&format!("/{IDX}31"))),
            "focus must still be on row 31 after the settling pass"
        );
    }

    /// Tab alone must be able to walk every one of the 42 index rows,
    /// scrolling the sidebar as it goes — not just the one hop across the
    /// fold the test above pins down.
    #[test]
    fn tab_walks_all_forty_two_index_rows_scrolling_as_it_goes() {
        let (ctx, mut host) = boot(Catalog::default());
        assert!(
            host.focus()
                .current()
                .is_some_and(|id| id.ends_with(&format!("/{IDX}1"))),
            "a fresh host starts focus on row 1"
        );

        for expected in 2..=crate::inventory::CARBON_COUNT {
            step(&ctx, &mut host, tab_key(false));
            let suffix = format!("/{IDX}{expected}");
            assert!(
                host.focus()
                    .current()
                    .is_some_and(|id| id.ends_with(suffix.as_str())),
                "Tab number {expected} landed on {:?}, not row {expected}",
                host.focus().current()
            );
            let row = host
                .frame()
                .unwrap()
                .placements
                .iter()
                .find(|p| p.id.ends_with(suffix.as_str()))
                .unwrap_or_else(|| panic!("row {expected} is placed"));
            assert!(
                row.is_visible(),
                "row {expected} must be visible once Tab reaches it"
            );
        }
    }

    /// Rasterizes the index pane after a real wheel scroll has carried it to
    /// its far end, so a human or an agent can look at the picture rather
    /// than trust the frame record — the same discipline
    /// `every_built_page_rasterizes_to_more_than_one_colour` holds every
    /// catalog page to. Set `PETRA_SHOT_DIR` to write the PNG there.
    #[test]
    fn the_scrolled_index_pane_rasterizes_with_row_forty_two_on_screen() {
        let dir = std::env::var_os("PETRA_SHOT_DIR").map(std::path::PathBuf::from);
        if let Some(dir) = &dir {
            std::fs::create_dir_all(dir).expect("shot dir");
        }

        let (ctx, mut host) = boot(Catalog::default());

        let index_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with("/index"))
            .expect("the index pane is placed")
            .id
            .clone();
        let next_id = host
            .frame()
            .unwrap()
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{NEXT}")))
            .expect("the Next button is placed")
            .id
            .clone();
        host.focus_mut()
            .focus(&next_id)
            .expect("the Next button is focusable");

        let mut raw = RawInput::default();
        inject_action(
            &mut host,
            &Target::NodeId(index_id),
            &Action::Scroll {
                delta: Size::new(0.0, -1_000_000.0),
            },
            &mut raw,
        )
        .unwrap();

        host.set_reduced_motion(true);
        let output = ctx.run_ui(sized(raw), |_| host.pass(&ctx));
        let frame = host.frame().expect("the scrolling pass produced a frame");
        let row_42 = frame
            .placements
            .iter()
            .find(|p| p.id.ends_with(&format!("/{IDX}42")))
            .expect("row 42 is placed");
        assert!(
            row_42.is_visible(),
            "the frame about to be photographed must actually show row 42, \
             or the picture proves nothing"
        );

        let mut shooter = gorgon_petra_testkit::snapshot::Snapshotter::new();
        let shot = shooter
            .capture(&ctx, &output, frame, None)
            .expect("capture refused");
        output.drop_without_applying_deltas();

        if let Some(dir) = &dir {
            std::fs::write(dir.join("scrolled-index-pane.png"), &shot.png).expect("write shot");
        }

        let image = image::load_from_memory(&shot.png)
            .expect("shot is not a PNG")
            .to_rgba8();
        let mut seen: std::collections::HashSet<[u8; 4]> = std::collections::HashSet::new();
        for px in image.pixels() {
            seen.insert(px.0);
            if seen.len() > 1 {
                break;
            }
        }
        assert!(
            seen.len() > 1,
            "the scrolled index pane rasterized to a single flat colour"
        );
    }

    /// A routed press inside the open page reaches that page's handler,
    /// through the real full path a physical pointer produces and on a
    /// descendant (the knob), not the interactive root. This is the
    /// delegation seam the split into `page/` introduced; that the page
    /// itself flips is `page::toggle`'s own test.
    #[test]
    fn a_routed_press_inside_the_open_page_reaches_that_page() {
        let mut app = Catalog::default();
        let knob =
            "/page/shell/main-scroll/main/states/toggles/toggle-default-off/appearance/track/knob";
        assert!(
            !find(&app.view(), "toggle-default-off")
                .unwrap()
                .semantics
                .selected
        );
        let frame = frame_of(&mut app);
        app.handle(
            &InputEvent::PointerPressed {
                pos: Point::ZERO,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            },
            &Route::Pointer { node: knob.into() },
            Some(&frame),
        );
        assert!(
            find(&app.view(), "toggle-default-off")
                .unwrap()
                .semantics
                .selected,
            "the chrome accepted the press but never handed it to the open page"
        );
    }

    /// Pagination's own next button routes as `.../pager/next`, and the
    /// chrome's Next is `next`. The page must win, or a press on the pager
    /// turns the page of the catalog instead. Pins the precedence the split
    /// preserved from the old `else if` chain.
    #[test]
    fn a_press_on_the_pagers_own_next_does_not_page_the_catalog() {
        let mut app = Catalog::on_page("Pagination");
        press(&mut app, "pager/pages/pager/next");
        assert_eq!(app.current().row.component, "Pagination");
        press(&mut app, NEXT);
        assert_eq!(app.current().row.component, "Popover");
    }

    #[test]
    fn a_headless_pass_over_the_toggle_page_does_not_open_a_window() {
        let (_, host) = boot(Catalog::default());
        assert!(
            host.frame().is_some(),
            "a headless pass must still produce a petrified frame"
        );
    }

    /// `every_built_page_tree_is_accepted` above only proves a page's tree is
    /// structurally valid (`tree::validate`) — it never paints a pixel. A
    /// page whose interaction-state tokens do not resolve at rest (Accordion's
    /// item headers used to bind only `background@hover`, with no resting
    /// `background`; Modal's close button had the same defect) sailed through
    /// that gate and every other gate, and only surfaced live, as
    /// `gorgon-petra-egui::host::Host::pass`'s
    /// `report.is_complete()` `debug_assert!` firing the first time an
    /// operator opened the page. This test runs the real paint pass over
    /// every built page and names every one that leaves a placement
    /// undrawn-but-declared — the gate that should have caught the bug this
    /// test guards against.
    ///
    /// `catch_unwind` is required, not merely convenient: in a debug build
    /// `Host::pass` panics via that same `debug_assert!` before
    /// `Host::report()` is ever populated for the offending pass, so the
    /// panic message is the only way to read that pass's counts. A release
    /// build compiles the `debug_assert!` out, so the `Ok` arm below checks
    /// `PaintReport::is_complete` directly — either way a silent placement
    /// fails this test and names its page.
    #[test]
    fn every_built_page_paints_with_nothing_silent() {
        let mut offenders: Vec<String> = Vec::new();
        for index in 0..Catalog::default().roster.len() {
            let app = Catalog {
                page: index,
                ..Catalog::default()
            };
            if !app.current().is_built() {
                continue;
            }
            let component = app.current().row.component.to_string();
            let (ctx, mut host) = construct(app);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                step(&ctx, &mut host, RawInput::default());
            }));
            match outcome {
                Ok(()) => {
                    let report = host
                        .report()
                        .expect("a completed pass without a panic records a report");
                    if !report.is_complete() {
                        offenders.push(format!(
                            "{index} {component}: {} drawn + {} clipped + {} empty + \
                             {} silent of {} placement(s), desynced={}",
                            report.drawn,
                            report.skipped_clipped,
                            report.empty,
                            report.silent,
                            report.placements,
                            report.desynced,
                        ));
                    }
                }
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                        .unwrap_or_else(|| "<non-string panic payload>".to_owned());
                    offenders.push(format!("{index} {component}: {msg}"));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "these catalog pages paint at least one silent placement:\n{}",
            offenders.join("\n")
        );
    }

    /// Rasterize every catalog page on the GPU and assert it is not blank.
    ///
    /// Everything else in this file, and every frame-level test the component
    /// audit added, reads the *frame record*: rects, tokens, semantics. None
    /// of it looks at a pixel. A page whose record is perfect and whose
    /// painter draws one flat rectangle passes all of them. This test is the
    /// one that cannot: it runs the real pass, hands the tessellated output to
    /// a real `wgpu` device through
    /// [`gorgon_petra_testkit::snapshot::Snapshotter`], and reads the PNG back.
    ///
    /// The assertion is deliberately weak and therefore honest: a page must
    /// contain more than one distinct colour. That catches a blank page, a
    /// page painted entirely in its own background, and a page whose content
    /// resolved to the ground it sits on. It does **not** catch bad spacing,
    /// wrong alignment, or an ugly layout, and it is not meant to.
    ///
    /// Set `PETRA_SHOT_DIR` to also write each page's PNG there, one file per
    /// row, for a human or an agent to look at.
    #[test]
    fn every_built_page_rasterizes_to_more_than_one_colour() {
        let dir = std::env::var_os("PETRA_SHOT_DIR").map(std::path::PathBuf::from);
        if let Some(dir) = &dir {
            std::fs::create_dir_all(dir).expect("shot dir");
        }
        let mut shooter = gorgon_petra_testkit::snapshot::Snapshotter::new();
        let mut flat: Vec<String> = Vec::new();

        for index in 0..Catalog::default().roster.len() {
            let app = Catalog {
                page: index,
                ..Catalog::default()
            };
            if !app.current().is_built() {
                continue;
            }
            let row = app.current().row;
            let name = row.component.to_owned();
            let number = row.number;

            let ctx = headless();
            // Two device pixels per point. The catalog is read by people
            // looking for defects a few pixels across — a snapped mark, a
            // missing hairline, two cells touching — and a 1x page has to be
            // magnified to see any of them, which is a resample and a
            // resample is where a one-pixel difference goes to die. It also
            // matches the IBM Carbon reference app under `ignored/carbon-ref/`,
            // which captures at device pixel ratio 2, so a Petra shot and a
            // Carbon shot of the same component are the same size and can be
            // put side by side without touching either.
            ctx.set_pixels_per_point(2.0);
            // The presenter the window would open with: the catalog's own
            // theme, which `PETRA_GALLERY_THEME` names, so one variable
            // photographs every page in any of the four themes.
            let presenter = Presenter::new(theme_of(app.theme));
            let mut host = Host::new(&ctx, app, presenter);
            // Two passes: the first registers the font atlas. A fresh `Host`
            // defaults keyboard focus to the first focusable placement, row
            // 1 in the index, whatever `page` actually is; `seat_index_focus`
            // corrects that for pages 1-30 (still inside the sidebar's own
            // fold). Pages 31-42's rows are past it, and `seat_index_focus`
            // deliberately does nothing there rather than risk a focused
            // placement going invisible under a scroll it did not settle —
            // see that function's doc and this audit's report. The second
            // pass is the one photographed; reduced motion makes it snap
            // rather than fly to wherever focus landed, since a static shot
            // cannot show a settled position for a bar still mid-flight.
            step(&ctx, &mut host, RawInput::default());
            seat_index_focus(&mut host);
            host.set_reduced_motion(true);
            let output = ctx.run_ui(sized(RawInput::default()), |_| host.pass(&ctx));
            let shot = shooter
                .capture(
                    &ctx,
                    &output,
                    host.frame()
                        .unwrap_or_else(|| panic!("{name}: the pass produced no frame")),
                    None,
                )
                .unwrap_or_else(|err| panic!("{name}: capture refused: {err:?}"));
            output.drop_without_applying_deltas();

            let image = image::load_from_memory(&shot.png)
                .unwrap_or_else(|err| panic!("{name}: shot is not a PNG: {err}"))
                .to_rgba8();
            let mut seen: std::collections::HashSet<[u8; 4]> = std::collections::HashSet::new();
            for px in image.pixels() {
                seen.insert(px.0);
                if seen.len() > 1 {
                    break;
                }
            }
            if seen.len() < 2 {
                flat.push(format!("row {number} {name}"));
            }

            if let Some(dir) = &dir {
                let slug = name.to_lowercase().replace(' ', "-");
                std::fs::write(dir.join(format!("{number:02}-{slug}.png")), &shot.png)
                    .expect("write shot");
            }
        }

        assert!(
            flat.is_empty(),
            "these pages rasterized to a single flat colour, so whatever their \
             frame record says, nothing reached the screen:\n{}",
            flat.join("\n")
        );
    }
}
