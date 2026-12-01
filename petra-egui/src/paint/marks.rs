//! A text's marks ([`gorgon_petra::tree::TextMark`]): bands behind the
//! glyphs, and frames, under-lines and carets over them.
//!
//! Every rectangle comes from the galley about to be painted, the same one
//! the selection band and the caret bar are measured on, so a mark and the
//! letters it marks cannot be measured differently. Each under-line shape is
//! its own shape (zigzag, dashes, dots, a rule), so two marks that mean
//! different things never differ by hue alone (U-05).

use egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind};
use gorgon_petra::frame::TextMarkPaint;
use gorgon_petra::tree::MarkShape;

use super::{PaintEnv, PaintReport, device_snapped_width, resolve_or_record};

/// The zigzag's half period: the distance from a crest to the next trough.
const SQUIGGLE_STEP: f32 = 2.0;
/// The zigzag's height from trough to crest.
const SQUIGGLE_DEPTH: f32 = 2.0;
/// A dash and the gap after it.
const DASH: (f32, f32) = (3.0, 2.0);
/// A dot's pitch: one dot every this many units.
const DOT_PITCH: f32 = 3.0;
/// How far above the row's bottom edge an under-line's lowest point sits.
const UNDER_LIFT: f32 = 1.0;

/// Paint the bands of `marks` behind the glyphs. Returns the shapes painted.
pub(super) fn paint_behind(
    painter: &Painter,
    marks: &[TextMarkPaint],
    galley: &egui::Galley,
    at: Pos2,
    env: &PaintEnv<'_>,
    report: &mut PaintReport,
) -> usize {
    let mut shapes = 0;
    let unit = device_snapped_width(1.0, env.scale);
    for mark in marks.iter().filter(|m| m.shape == MarkShape::Guide) {
        let Some(color) = resolve_or_record(env.colors, &mark.token, report) else {
            continue;
        };
        let stand = crate::text::caret_rect(galley, mark.range.start).translate(at.to_vec2());
        painter.rect_filled(
            Rect::from_min_size(stand.min, egui::vec2(unit, stand.height())),
            0.0,
            color,
        );
        shapes += 1;
    }
    for mark in marks.iter().filter(|m| m.shape == MarkShape::Band) {
        let Some(color) = resolve_or_record(env.colors, &mark.token, report) else {
            continue;
        };
        for band in crate::text::selection_rects(galley, &mark.range) {
            painter.rect_filled(band.translate(at.to_vec2()), 0.0, color);
            shapes += 1;
        }
    }
    shapes
}

/// Paint every mark but the bands over the glyphs, carets last so nothing
/// covers one. `limit` is the text's own rect: a caret at the far end stays
/// inside it. Returns the shapes painted.
pub(super) fn paint_over(
    painter: &Painter,
    marks: &[TextMarkPaint],
    galley: &egui::Galley,
    at: Pos2,
    limit: Rect,
    env: &PaintEnv<'_>,
    report: &mut PaintReport,
) -> usize {
    let unit = device_snapped_width(1.0, env.scale);
    let mut shapes = 0;
    let order = [
        MarkShape::Dots,
        MarkShape::Arrow,
        MarkShape::Frame,
        MarkShape::Rule,
        MarkShape::Dotted,
        MarkShape::Dashed,
        MarkShape::Squiggle,
        MarkShape::Caret,
    ];
    for shape in order {
        for mark in marks.iter().filter(|m| m.shape == shape) {
            let Some(color) = resolve_or_record(env.colors, &mark.token, report) else {
                continue;
            };
            if shape == MarkShape::Caret {
                let stand =
                    crate::text::caret_rect(galley, mark.range.start).translate(at.to_vec2());
                let bar = Rect::from_min_size(
                    egui::pos2(stand.min.x.min(limit.max.x - unit), stand.min.y),
                    egui::vec2(unit, stand.height()),
                );
                painter.rect_filled(bar, 0.0, color);
                shapes += 1;
                continue;
            }
            if shape == MarkShape::Dots {
                let text = galley.text();
                let mut at_byte = mark.range.start;
                for c in
                    text[mark.range.start.min(text.len())..mark.range.end.min(text.len())].chars()
                {
                    let next = at_byte + c.len_utf8();
                    for cell in crate::text::glyph_rects(galley, &(at_byte..next)) {
                        let r = cell.translate(at.to_vec2());
                        let d = (unit * 1.5).max(1.0);
                        painter.rect_filled(
                            Rect::from_center_size(r.center(), egui::vec2(d, d)),
                            0.0,
                            color,
                        );
                        shapes += 1;
                    }
                    at_byte = next;
                }
                continue;
            }
            for glyphs in crate::text::glyph_rects(galley, &mark.range) {
                let r = glyphs.translate(at.to_vec2());
                shapes += under(painter, shape, r, unit, color);
            }
        }
    }
    shapes
}

/// One row's worth of a non-band, non-caret mark over glyph box `r`.
fn under(painter: &Painter, shape: MarkShape, r: Rect, unit: f32, color: Color32) -> usize {
    let bottom = r.max.y - UNDER_LIFT;
    match shape {
        MarkShape::Frame => {
            painter.rect_stroke(r, 0.0, Stroke::new(unit, color), StrokeKind::Inside);
            1
        }
        MarkShape::Rule => {
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(r.min.x, bottom - unit),
                    egui::pos2(r.max.x, bottom),
                ),
                0.0,
                color,
            );
            1
        }
        MarkShape::Dotted => {
            let mut x = r.min.x;
            let mut n = 0;
            while x + unit <= r.max.x + 0.01 {
                painter.rect_filled(
                    Rect::from_min_size(egui::pos2(x, bottom - unit), egui::vec2(unit, unit)),
                    0.0,
                    color,
                );
                x += DOT_PITCH;
                n += 1;
            }
            n
        }
        MarkShape::Dashed => {
            let mut x = r.min.x;
            let mut n = 0;
            while x < r.max.x {
                let end = (x + DASH.0).min(r.max.x);
                painter.rect_filled(
                    Rect::from_min_max(egui::pos2(x, bottom - unit), egui::pos2(end, bottom)),
                    0.0,
                    color,
                );
                x += DASH.0 + DASH.1;
                n += 1;
            }
            n
        }
        MarkShape::Squiggle => {
            let low = bottom - unit / 2.0;
            let high = low - SQUIGGLE_DEPTH;
            let mut points = Vec::with_capacity(((r.width() / SQUIGGLE_STEP) as usize) + 2);
            let mut x = r.min.x;
            let mut crest = false;
            while x < r.max.x {
                points.push(egui::pos2(x, if crest { high } else { low }));
                x += SQUIGGLE_STEP;
                crest = !crest;
            }
            points.push(egui::pos2(r.max.x, if crest { high } else { low }));
            painter.add(egui::Shape::line(points, Stroke::new(unit, color)));
            1
        }
        MarkShape::Dots => {
            // One dot per glyph: the glyph box of each char in the run.
            0
        }
        MarkShape::Arrow => {
            let y = r.center().y;
            let w = r.width();
            if w <= 0.0 {
                return 0;
            }
            let x0 = r.min.x + w * 0.2;
            let x1 = r.max.x - w * 0.15;
            let head = (r.height() * 0.15).min(w * 0.3);
            painter.line_segment(
                [egui::pos2(x0, y), egui::pos2(x1, y)],
                Stroke::new(unit, color),
            );
            painter.line_segment(
                [egui::pos2(x1 - head, y - head), egui::pos2(x1, y)],
                Stroke::new(unit, color),
            );
            painter.line_segment(
                [egui::pos2(x1 - head, y + head), egui::pos2(x1, y)],
                Stroke::new(unit, color),
            );
            3
        }
        MarkShape::Band | MarkShape::Caret | MarkShape::Guide => 0,
    }
}
