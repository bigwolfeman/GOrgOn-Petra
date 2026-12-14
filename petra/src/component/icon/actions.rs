//! Action marks: the glyphs a command row hangs at its leading edge (new,
//! move, trash, undo, collapse).
//!
//! Each follows its Carbon namesake's outline in the 32-unit viewBox at the
//! 2-unit band, scaled by `s`, the way the file marks do: axis-aligned bands
//! are snapped bars, diagonal ones convex quads, curved ones strokes down
//! the band's centreline. Carbon's 1- and 2-unit corner radii are dropped.

use super::files::BAND;
use super::signs::arc;
use super::{filled_quad, pt, snapped_bar};
use crate::draw::{ColorRef, Command, Paint};

/// Carbon's `+` badge in the lower right corner of `document--add` and
/// `folder--add`: a 10-unit cross centred on (25, 25).
fn add_badge(paint: &Paint, s: f32) -> [Command; 2] {
    [
        snapped_bar(24.0, 20.0, 26.0, 30.0, s, paint.clone()),
        snapped_bar(20.0, 24.0, 30.0, 26.0, s, paint.clone()),
    ]
}

/// Bars `(x0, y0, x1, y1)` in the 32 box, as snapped commands.
fn bars(spans: &[(f32, f32, f32, f32)], s: f32, paint: &Paint) -> Vec<Command> {
    spans
        .iter()
        .map(|&(x0, y0, x1, y1)| snapped_bar(x0, y0, x1, y1, s, paint.clone()))
        .collect()
}

/// `IconMark::DocumentAdd`: Carbon `document--add`. The document's sheet
/// with its right side and bottom cut short where the badge sits.
pub(super) fn document_add(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = bars(
        &[
            // Left, top, the right side down to the badge, the bottom up to it.
            (6.0, 2.0, 8.0, 30.0),
            (8.0, 2.0, 18.0, 4.0),
            (24.0, 10.0, 26.0, 16.0),
            (8.0, 28.0, 16.0, 30.0),
            // The fold: its left side and its lower edge.
            (16.0, 4.0, 18.0, 12.0),
            (18.0, 10.0, 24.0, 12.0),
        ],
        s,
        &paint,
    );
    out.push(filled_quad(
        [pt(18.0, 2.0), pt(26.0, 10.0), pt(23.6, 10.0), pt(18.0, 4.4)],
        s,
        paint.clone(),
    ));
    out.extend(add_badge(&paint, s));
    out
}

/// `IconMark::FolderAdd`: Carbon `folder--add`. Petra's folder with its
/// right side and bottom cut short where the badge sits.
pub(super) fn folder_add(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = bars(
        &[
            (2.0, 4.0, 4.0, 28.0),
            (4.0, 4.0, 11.17, 6.0),
            (15.17, 8.0, 30.0, 10.0),
            (28.0, 10.0, 30.0, 18.0),
            (4.0, 26.0, 16.0, 28.0),
        ],
        s,
        &paint,
    );
    out.push(filled_quad(
        [
            pt(11.17, 4.0),
            pt(16.0, 8.0),
            pt(15.17, 10.0),
            pt(11.17, 6.0),
        ],
        s,
        paint.clone(),
    ));
    out.extend(add_badge(&paint, s));
    out
}

/// `IconMark::FolderMoveTo`: Carbon `folder--move-to`. A folder from 4 to
/// 28 holding a right-pointing arrow.
pub(super) fn folder_move_to(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = bars(
        &[
            // The folder: left, top-left, top-right, right, bottom.
            (4.0, 4.0, 6.0, 28.0),
            (6.0, 4.0, 11.59, 6.0),
            (15.59, 8.0, 28.0, 10.0),
            (26.0, 10.0, 28.0, 28.0),
            (6.0, 26.0, 26.0, 28.0),
            // The arrow's stem.
            (10.0, 17.0, 17.6, 19.0),
        ],
        s,
        &paint,
    );
    // The tab's slope.
    out.push(filled_quad(
        [
            pt(11.59, 4.0),
            pt(16.41, 8.0),
            pt(15.59, 10.0),
            pt(11.59, 6.0),
        ],
        s,
        paint.clone(),
    ));
    // The head: two wings meeting at the tip (21, 18). Two quads because a
    // filled path must be convex.
    out.push(filled_quad(
        [
            pt(16.0, 13.0),
            pt(21.0, 18.0),
            pt(18.17, 18.0),
            pt(14.59, 14.41),
        ],
        s,
        paint.clone(),
    ));
    out.push(filled_quad(
        [
            pt(18.17, 18.0),
            pt(21.0, 18.0),
            pt(16.0, 23.0),
            pt(14.59, 21.59),
        ],
        s,
        paint,
    ));
    out
}

/// `IconMark::TrashCan`: Carbon `trash-can`. Handle, lid, an open-topped
/// body and two slats.
pub(super) fn trash_can(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    bars(
        &[
            // Handle and lid.
            (12.0, 2.0, 20.0, 4.0),
            (4.0, 6.0, 28.0, 8.0),
            // Body: left, right, bottom.
            (6.0, 8.0, 8.0, 30.0),
            (24.0, 8.0, 26.0, 30.0),
            (8.0, 28.0, 24.0, 30.0),
            // Slats.
            (12.0, 12.0, 14.0, 24.0),
            (18.0, 12.0, 20.0, 24.0),
        ],
        s,
        &paint,
    )
}

/// `IconMark::Undo`: Carbon `undo`. A left-pointing head on a stem that
/// turns down a half circle (centre (20, 18), centreline radius 7) and
/// comes back as the bottom bar.
pub(super) fn undo(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color.clone());
    let mut out = bars(
        &[
            // The stem from the head's notch to the turn, and the bottom bar.
            (6.8, 10.0, 20.0, 12.0),
            (12.0, 24.0, 20.0, 26.0),
        ],
        s,
        &paint,
    );
    // The head: the tip at (4, 11), wings to (10, 5) and (10, 17), split at
    // the tip's row so each half is convex.
    out.push(filled_quad(
        [
            pt(4.0, 11.0),
            pt(10.0, 5.0),
            pt(11.41, 6.41),
            pt(6.82, 11.0),
        ],
        s,
        paint.clone(),
    ));
    out.push(filled_quad(
        [
            pt(4.0, 11.0),
            pt(6.82, 11.0),
            pt(11.41, 15.59),
            pt(10.0, 17.0),
        ],
        s,
        paint,
    ));
    // Top of the circle, clockwise through its right side, to the bottom.
    out.push(arc(
        pt(20.0, 18.0),
        8.0 - BAND / 2.0,
        270.0,
        180.0,
        s,
        color,
    ));
    out
}

/// `IconMark::CollapseAll`: Carbon `collapse-all`. A box with two
/// receding corner brackets behind it: a stack folded into one.
pub(super) fn collapse_all(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    bars(
        &[
            // The back bracket: top and right.
            (13.0, 5.0, 30.0, 7.0),
            (28.0, 7.0, 30.0, 15.0),
            // The middle bracket.
            (8.0, 10.0, 25.0, 12.0),
            (23.0, 12.0, 25.0, 20.0),
            // The front box: top, bottom, left, right.
            (2.0, 15.0, 20.0, 17.0),
            (2.0, 25.0, 20.0, 27.0),
            (2.0, 17.0, 4.0, 25.0),
            (18.0, 17.0, 20.0, 25.0),
        ],
        s,
        &paint,
    )
}

/// The outlined source box and the bent arrow the two replace marks
/// share: a box at the top left, an arrow leaving its right side and
/// turning down to point at the bottom right.
fn replace_source(s: f32, paint: &Paint) -> Vec<Command> {
    let mut out = bars(
        &[
            // The source box: top, bottom, left, right.
            (3.0, 3.0, 15.0, 5.0),
            (3.0, 13.0, 15.0, 15.0),
            (3.0, 5.0, 5.0, 13.0),
            (13.0, 5.0, 15.0, 13.0),
            // The arrow: out to the right, then down.
            (15.0, 8.0, 24.0, 10.0),
            (22.0, 10.0, 24.0, 14.0),
        ],
        s,
        paint,
    );
    // The head, pointing down: a trapezoid narrowing to a 1-unit tip at
    // y = 19, convex as drawn.
    out.push(filled_quad(
        [
            pt(18.5, 14.0),
            pt(27.5, 14.0),
            pt(23.5, 19.0),
            pt(22.5, 19.0),
        ],
        s,
        paint.clone(),
    ));
    out
}

/// `IconMark::Replace`: an editor's replace. The outlined source box at the
/// top left, a bent arrow, and one filled box at the bottom right: this
/// becomes that.
pub(super) fn replace(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = replace_source(s, &paint);
    out.extend(bars(&[(16.0, 20.0, 30.0, 30.0)], s, &paint));
    out
}

/// `IconMark::ReplaceAll`: an editor's replace all. As
/// [`replace`], with two filled boxes at the bottom right: every match.
pub(super) fn replace_all(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = replace_source(s, &paint);
    out.extend(bars(
        &[(13.0, 20.0, 21.0, 30.0), (23.0, 20.0, 31.0, 30.0)],
        s,
        &paint,
    ));
    out
}

/// `IconMark::Selection`: an editor's find in selection. Three lines of
/// text, the last one short, with a corner bracket at the top left and the
/// bottom right: a search held to the lines between them.
pub(super) fn selection(s: f32, color: ColorRef) -> Vec<Command> {
    bars(
        &[
            // The top-left bracket.
            (3.0, 4.0, 11.0, 6.0),
            (3.0, 6.0, 5.0, 12.0),
            // The lines.
            (9.0, 10.0, 25.0, 12.0),
            (9.0, 15.0, 25.0, 17.0),
            (9.0, 20.0, 19.0, 22.0),
            // The bottom-right bracket.
            (27.0, 20.0, 29.0, 26.0),
            (21.0, 26.0, 29.0, 28.0),
        ],
        s,
        &Paint::filled(color),
    )
}

/// `IconMark::Stop`: Carbon `stop--filled-alt`. One filled square: stop
/// what is running.
pub(super) fn stop(s: f32, color: ColorRef) -> Vec<Command> {
    bars(&[(8.0, 8.0, 24.0, 24.0)], s, &Paint::filled(color))
}

/// A window frame in the 32 box: the 2-unit band round (2, 4) to (30, 28).
fn window_frame(s: f32, paint: &Paint) -> Vec<Command> {
    bars(
        &[
            (2.0, 4.0, 30.0, 6.0),
            (2.0, 26.0, 30.0, 28.0),
            (2.0, 6.0, 4.0, 26.0),
            (28.0, 6.0, 30.0, 26.0),
        ],
        s,
        paint,
    )
}

/// `IconMark::Terminal`: Carbon `terminal`. The window frame, a `>` prompt
/// of two 45 degree bands meeting at (13, 15), and a cursor bar after it.
pub(super) fn terminal(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = window_frame(s, &paint);
    // Each arm is the 2-unit band about its centreline: the corners sit
    // 0.71 off the line, square to it.
    out.push(filled_quad(
        [
            pt(7.29, 10.71),
            pt(8.71, 9.29),
            pt(13.71, 14.29),
            pt(12.29, 15.71),
        ],
        s,
        paint.clone(),
    ));
    out.push(filled_quad(
        [
            pt(12.29, 14.29),
            pt(13.71, 15.71),
            pt(8.71, 20.71),
            pt(7.29, 19.29),
        ],
        s,
        paint.clone(),
    ));
    out.extend(bars(&[(16.0, 19.0, 24.0, 21.0)], s, &paint));
    out
}

/// `IconMark::SplitScreen`: Carbon `split-screen`. The window frame cut in
/// two halves by an upright bar.
pub(super) fn split_screen(s: f32, color: ColorRef) -> Vec<Command> {
    let paint = Paint::filled(color);
    let mut out = window_frame(s, &paint);
    out.extend(bars(&[(15.0, 6.0, 17.0, 26.0)], s, &paint));
    out
}
