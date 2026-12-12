//! The minimap: the code at one cell per character, as one
//! [`Raster`](crate::tree::Raster) in a lane beside the rows.
//!
//! ```text
//!   rows ─────────────────┐ minimap ┐ overview
//!   fn main() {           │▆▆ ▆▆▆▆  │ ▌
//!       let x = 1;        │  ▆▆▆ ▆ ▆│
//!   }                     │▆        │   <- the slider band: the rows on screen
//! ```
//!
//! Each visual row is [`ROW_CELLS`] cells tall: the ink on the first, a clear
//! one under it, so lines read as lines. Each character is one cell across;
//! whitespace is clear. A file taller than the lane scrolls the minimap in
//! proportion to the view, as VS Code's does ([`window`]), so its top and
//! bottom meet the file's at once. The rows on screen are the slider: a band
//! in the slider ink behind the characters, drawn into the raster's clear
//! cells, so the picture stays one texture.
//!
//! The lane is a picture of the window it shows, never of the whole file, so
//! its size is the lane's: a 100,000-line file costs what a 500-line one
//! does.

use std::ops::Range;
use std::sync::Arc;

use crate::token::TokenName;
use crate::tree::Raster;

/// The minimap lane's width, in logical pixels: one per cell.
pub const MINIMAP_WIDTH: f32 = 90.0;

/// The columns the minimap shows; a longer line is cut.
pub const MINIMAP_COLUMNS: u32 = 90;

/// Cells per visual row: the ink and a clear cell under it.
pub const ROW_CELLS: u32 = 2;

/// The plain text's ink: a cell with no run of its own.
pub const MINIMAP_INK: &str = "text.muted";

/// The slider band behind the rows on screen.
pub const SLIDER_INK: &str = "layer-hover";

/// Palette index of [`MINIMAP_INK`].
const INK: u8 = 1;
/// Palette index of [`SLIDER_INK`].
const SLIDER: u8 = 2;
/// The first palette index a caller's own inks take.
const FIRST_OWN: u8 = 3;

/// Which visual rows the minimap shows, and where the slider is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Window {
    /// The first visual row the minimap shows.
    pub first: usize,
    /// How many rows it shows (no more than the lane holds).
    pub rows: usize,
    /// The slider's rows, relative to `first`.
    pub slider: (usize, usize),
}

/// The minimap's window over `total` visual rows, with `shown` rows on
/// screen from `top`, in a lane `capacity` rows tall.
///
/// A file that fits shows from its first row. A taller one scrolls in
/// proportion: at the view's top the minimap is at its top, at the view's
/// bottom at its bottom.
#[must_use]
pub fn window(total: usize, shown: usize, top: usize, capacity: usize) -> Window {
    let shown = shown.max(1);
    let first = if total <= capacity {
        0
    } else {
        let room = total - capacity;
        let travel = total.saturating_sub(shown).max(1);
        (top.min(travel) * room + travel / 2) / travel
    };
    let rows = total.saturating_sub(first).min(capacity);
    let slider_top = top.saturating_sub(first).min(rows);
    let slider_end = (top + shown).saturating_sub(first).min(rows);
    Window {
        first,
        rows,
        slider: (slider_top, slider_end),
    }
}

/// The top visual row that puts the slider's top at `slider_row` rows into
/// the lane, for a drag. The inverse of [`window`]'s slider placement.
#[must_use]
pub fn top_for_slider(slider_row: f32, total: usize, shown: usize, capacity: usize) -> usize {
    let shown = shown.max(1);
    let travel = total.saturating_sub(shown);
    if travel == 0 {
        return 0;
    }
    let row = slider_row.max(0.0);
    let top = if total <= capacity {
        row
    } else {
        // In the proportional case the slider moves (capacity - shown) /
        // travel rows per row of scroll.
        let span = capacity.saturating_sub(shown).max(1) as f32;
        row * travel as f32 / span
    };
    (top.round() as usize).min(travel)
}

/// One visual row's text and colour runs. A run is a byte range of `text`
/// and an index into the caller's inks (`inks` in [`raster`]).
#[derive(Clone, Debug, Default)]
pub struct MinimapRow<'a> {
    /// The text the row draws.
    pub text: &'a str,
    /// Coloured byte ranges, sorted and not overlapping.
    pub runs: &'a [(Range<usize>, u8)],
}

/// The minimap's picture: `rows` (the window's rows, in order) in a raster
/// [`MINIMAP_COLUMNS`] wide and `capacity` rows tall, with the slider band
/// over `window.slider`. `inks` are the caller's run colours; a run index
/// past them draws in [`MINIMAP_INK`]. A tab advances to the next multiple
/// of `tab` cells. `None` when the lane holds no row.
#[must_use]
pub fn raster(
    rows: &[MinimapRow<'_>],
    slider: (usize, usize),
    capacity: usize,
    inks: &[TokenName],
    tab: u32,
) -> Option<Arc<Raster>> {
    let height = u32::try_from(capacity).ok()?.checked_mul(ROW_CELLS)?;
    if height == 0 {
        return None;
    }
    let height = height.min(crate::tree::MAX_RASTER_SIDE);
    let width = MINIMAP_COLUMNS;
    let own = inks.len().min(usize::from(u8::MAX - FIRST_OWN) + 1);
    let mut palette = Vec::with_capacity(own + 2);
    palette.push(TokenName::new(MINIMAP_INK).ok()?);
    palette.push(TokenName::new(SLIDER_INK).ok()?);
    palette.extend(inks.iter().take(own).cloned());
    let w = width as usize;
    let mut cells = vec![0_u8; w * height as usize];
    let tab = tab.max(1) as usize;
    let max_rows = height as usize / ROW_CELLS as usize;
    for (r, row) in rows.iter().take(max_rows).enumerate() {
        let y = r * ROW_CELLS as usize;
        let line = &mut cells[y * w..(y + 1) * w];
        let mut col = 0_usize;
        let mut run = 0_usize;
        for (at, ch) in row.text.char_indices() {
            if col >= w {
                break;
            }
            if ch == '\t' {
                col = (col / tab + 1) * tab;
                continue;
            }
            if ch.is_whitespace() {
                col += 1;
                continue;
            }
            while run < row.runs.len() && row.runs[run].0.end <= at {
                run += 1;
            }
            let ink = match row.runs.get(run) {
                Some((range, k)) if range.start <= at && usize::from(*k) < own => FIRST_OWN + *k,
                _ => INK,
            };
            line[col] = ink;
            col += 1;
        }
    }
    // The slider band, in the clear cells of its rows.
    let (from, to) = slider;
    let band = from * ROW_CELLS as usize..(to * ROW_CELLS as usize).min(height as usize);
    for y in band {
        for cell in &mut cells[y * w..(y + 1) * w] {
            if *cell == 0 {
                *cell = SLIDER;
            }
        }
    }
    Raster::new(width, height, palette, cells.into())
        .ok()
        .map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::{MINIMAP_COLUMNS, MinimapRow, ROW_CELLS, Window, raster, top_for_slider, window};
    use crate::token::TokenName;

    #[test]
    fn a_short_file_shows_from_its_top() {
        assert_eq!(
            window(50, 20, 10, 300),
            Window {
                first: 0,
                rows: 50,
                slider: (10, 30)
            }
        );
    }

    #[test]
    fn a_tall_file_scrolls_in_proportion_and_meets_both_ends() {
        let (total, shown, cap) = (10_000, 40, 400);
        assert_eq!(window(total, shown, 0, cap).first, 0);
        let end = window(total, shown, total - shown, cap);
        assert_eq!(end.first, total - cap);
        assert_eq!(end.slider, (cap - shown, cap));
        let middle = window(total, shown, (total - shown) / 2, cap);
        assert!(middle.slider.0 > cap / 2 - shown && middle.slider.0 < cap / 2);
    }

    #[test]
    fn a_slider_drag_inverts_the_window() {
        let (total, shown, cap) = (10_000, 40, 400);
        for top in [0, 1234, 5000, total - shown] {
            let w = window(total, shown, top, cap);
            let back = top_for_slider(w.slider.0 as f32, total, shown, cap);
            let per_row = (total - shown) / (cap - shown) + 1;
            assert!(back.abs_diff(top) <= per_row, "{top} -> {back}");
        }
        assert_eq!(top_for_slider(5.0, 50, 20, 300), 5);
    }

    #[test]
    fn characters_are_cells_and_runs_pick_the_ink() {
        let inks = [TokenName::new("syntax.keyword").expect("token")];
        let runs = [(0..2, 0_u8)];
        let rows = [
            MinimapRow {
                text: "fn x",
                runs: &runs,
            },
            MinimapRow {
                text: "\tz",
                runs: &[],
            },
        ];
        let r = raster(&rows, (1, 2), 4, &inks, 4).expect("raster");
        let w = MINIMAP_COLUMNS as usize;
        assert_eq!(r.height(), 4 * ROW_CELLS);
        let cells = r.cells();
        // Row 0: keyword, keyword, clear, plain.
        assert_eq!(&cells[..4], &[3, 3, 0, 1]);
        // The cell under a row is clear.
        assert_eq!(cells[w], 0);
        // Row 1 is the slider: its clear cells take the slider ink, and the
        // tab moved `z` to column 4.
        let y = 2 * w;
        assert_eq!(&cells[y..y + 5], &[2, 2, 2, 2, 1]);
        assert_eq!(cells[y + w], 2);
        // Past the slider, clear again.
        assert_eq!(cells[4 * w], 0);
    }
}
