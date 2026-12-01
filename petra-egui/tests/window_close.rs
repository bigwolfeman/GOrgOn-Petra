//! The window's close request reaches the application, which may hold the
//! window open, and the application can close the window itself.
//!
//! The close button raises `egui::ViewportEvent::Close` in the root
//! viewport's input. An application that answers `false` to
//! [`App::close_requested`] gets `ViewportCommand::CancelClose` sent on the
//! same pass, and one that answers `true` to [`App::close_request`] gets
//! `ViewportCommand::Close`. [`App::paste_request`] sends
//! `ViewportCommand::RequestPaste` the same way.

use egui::{RawInput, ViewportCommand, ViewportEvent, ViewportId, ViewportInfo};
use gorgon_petra::frame::PetrifiedFrame;
use gorgon_petra::input::{InputEvent, Route};
use gorgon_petra::layout::{ChangeSet, RowSource};
use gorgon_petra::token::Presenter;
use gorgon_petra::tree::{NodeKind, ViewNode};
use gorgon_petra_egui::host::{App, Host};
use gorgon_petra_egui::testing::{construct_in, headless};

#[derive(Default)]
struct Guarded {
    /// Whether a close is allowed now.
    allow: bool,
    /// Close requests heard.
    asked: usize,
    /// The application wants the window closed on the next pass.
    quit: bool,
    /// The application wants the clipboard pasted.
    paste: bool,
}

impl RowSource for Guarded {
    fn rows(
        &mut self,
        _source: &str,
        _range: std::ops::Range<usize>,
    ) -> Vec<std::sync::Arc<ViewNode>> {
        Vec::new()
    }
}

impl App for Guarded {
    fn view(&mut self) -> ViewNode {
        ViewNode::new(NodeKind::Stack, "root")
    }

    fn handle(&mut self, _event: &InputEvent, _route: &Route, _frame: Option<&PetrifiedFrame>) {}

    fn take_changes(&mut self) -> ChangeSet {
        ChangeSet::in_tree()
    }

    fn close_requested(&mut self) -> bool {
        self.asked += 1;
        self.allow
    }

    fn close_request(&mut self) -> bool {
        std::mem::take(&mut self.quit)
    }

    fn paste_request(&mut self) -> bool {
        std::mem::take(&mut self.paste)
    }
}

/// One pass over `input`, answering the commands the root viewport got.
fn commands(
    ctx: &egui::Context,
    host: &mut Host<Guarded>,
    input: RawInput,
) -> Vec<ViewportCommand> {
    let out = ctx.run_ui(input, |_| host.pass(ctx));
    let commands = out
        .viewport_output
        .get(&ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default();
    out.drop_without_applying_deltas();
    commands
}

fn close_pressed() -> RawInput {
    let mut input = RawInput::default();
    input.viewports.insert(
        ViewportId::ROOT,
        ViewportInfo {
            events: vec![ViewportEvent::Close],
            ..ViewportInfo::default()
        },
    );
    input
}

#[test]
fn a_refused_close_is_cancelled_and_an_allowed_one_is_not() {
    let (ctx, mut host) = construct_in(
        headless(),
        Guarded::default(),
        Presenter::new(gorgon_petra::token::dark()),
    );
    let quiet = commands(&ctx, &mut host, RawInput::default());
    assert!(!quiet.contains(&ViewportCommand::CancelClose));
    assert_eq!(host.app().asked, 0, "no request, no question");

    let refused = commands(&ctx, &mut host, close_pressed());
    assert_eq!(host.app().asked, 1);
    assert!(
        refused.contains(&ViewportCommand::CancelClose),
        "the host holds the window open: {refused:?}"
    );

    host.app_mut().allow = true;
    let allowed = commands(&ctx, &mut host, close_pressed());
    assert_eq!(host.app().asked, 2);
    assert!(
        !allowed.contains(&ViewportCommand::CancelClose),
        "{allowed:?}"
    );
}

#[test]
fn the_application_closes_its_own_window() {
    let (ctx, mut host) = construct_in(
        headless(),
        Guarded::default(),
        Presenter::new(gorgon_petra::token::dark()),
    );
    let _ = commands(&ctx, &mut host, RawInput::default());
    host.app_mut().quit = true;
    let sent = commands(&ctx, &mut host, RawInput::default());
    assert!(sent.contains(&ViewportCommand::Close), "{sent:?}");
    let after = commands(&ctx, &mut host, RawInput::default());
    assert!(
        !after.contains(&ViewportCommand::Close),
        "taken and cleared"
    );
}

#[test]
fn a_paste_request_asks_the_window_for_the_clipboard_once() {
    let (ctx, mut host) = construct_in(
        headless(),
        Guarded::default(),
        Presenter::new(gorgon_petra::token::dark()),
    );
    let quiet = commands(&ctx, &mut host, RawInput::default());
    assert!(!quiet.contains(&ViewportCommand::RequestPaste));
    host.app_mut().paste = true;
    let sent = commands(&ctx, &mut host, RawInput::default());
    assert!(sent.contains(&ViewportCommand::RequestPaste), "{sent:?}");
    let after = commands(&ctx, &mut host, RawInput::default());
    assert!(!after.contains(&ViewportCommand::RequestPaste));
}
