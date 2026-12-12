//! Paint a [`Raster`]: resolve its palette, upload one texture, draw it
//! scaled into the canvas rect with nearest-neighbour sampling.
//!
//! Textures are cached in the egui context by the raster's digest and the
//! resolved colours, so a raster that did not change between frames costs a
//! hash lookup, and a theme switch builds a new texture from the same cells.
//! An entry no frame has drawn for [`KEEP_PASSES`] passes is dropped, which
//! frees its texture.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use egui::{Color32, ColorImage, Context, Painter, Rect, TextureHandle, TextureOptions};
use gorgon_petra::tree::Raster;

/// How long an unused texture stays cached, in passes.
pub const KEEP_PASSES: u64 = 2;

#[derive(Default)]
struct Cache {
    entries: HashMap<u64, (TextureHandle, u64)>,
}

/// The cache lives in the context's temporary data under one id. The value
/// is an `Arc<Mutex<_>>` because egui's data map needs `Clone + Send + Sync`
/// and a texture handle must not be cloned per entry per frame.
type Shared = Arc<Mutex<Cache>>;

fn cache(ctx: &Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Shared>(egui::Id::new("petra-raster-cache"))
            .clone()
    })
}

/// Draw `raster` into `rect`. `resolve` names each palette token's colour,
/// `None` for a token the theme lacks; such cells draw nothing and the
/// token is returned so the caller can report it.
pub fn paint_raster(
    painter: &Painter,
    raster: &Raster,
    rect: Rect,
    mut resolve: impl FnMut(&str) -> Option<Color32>,
) -> Vec<String> {
    let mut missing = Vec::new();
    let colours: Vec<Color32> = raster
        .palette()
        .iter()
        .map(|token| {
            resolve(token.as_str()).unwrap_or_else(|| {
                missing.push(token.as_str().to_owned());
                Color32::TRANSPARENT
            })
        })
        .collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    raster.digest().hash(&mut h);
    for c in &colours {
        c.to_array().hash(&mut h);
    }
    let key = h.finish();

    let ctx = painter.ctx();
    let pass = ctx.cumulative_pass_nr();
    let shared = cache(ctx);
    let id = {
        let mut cache = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache
            .entries
            .retain(|_, (_, used)| pass.saturating_sub(*used) <= KEEP_PASSES);
        if let Some((handle, used)) = cache.entries.get_mut(&key) {
            *used = pass;
            handle.id()
        } else {
            let image = image_of(raster, &colours);
            let handle = ctx.load_texture("petra-raster", image, TextureOptions::NEAREST);
            let id = handle.id();
            cache.entries.insert(key, (handle, pass));
            id
        }
    };
    painter.image(
        id,
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    missing
}

/// The texels: cell `0` transparent, cell `n` the `n - 1`th colour.
fn image_of(raster: &Raster, colours: &[Color32]) -> ColorImage {
    let mut lut = [Color32::TRANSPARENT; 256];
    for (i, c) in colours.iter().enumerate() {
        lut[i + 1] = *c;
    }
    let pixels = raster
        .cells()
        .iter()
        .map(|&c| lut[usize::from(c)])
        .collect();
    ColorImage::new([raster.width() as usize, raster.height() as usize], pixels)
}

#[cfg(test)]
mod tests {
    use super::image_of;
    use egui::Color32;
    use gorgon_petra::token::TokenName;
    use gorgon_petra::tree::Raster;

    #[test]
    fn cells_map_through_the_palette_and_zero_is_clear() {
        let raster = Raster::new(
            3,
            1,
            vec![
                TokenName::new("text.primary").expect("token"),
                TokenName::new("text.secondary").expect("token"),
            ],
            vec![0, 1, 2].into(),
        )
        .expect("raster");
        let image = image_of(&raster, &[Color32::RED, Color32::BLUE]);
        assert_eq!(image.size, [3, 1]);
        assert_eq!(
            image.pixels,
            vec![Color32::TRANSPARENT, Color32::RED, Color32::BLUE]
        );
    }
}
