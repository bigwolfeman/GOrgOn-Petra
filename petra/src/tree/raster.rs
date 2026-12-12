//! An indexed-colour picture a `canvas` draws scaled into its rect.
//!
//! A [`Raster`] is a grid of cells, each a byte that names a palette entry,
//! and a palette of theme tokens. Cell `0` is transparent; cell `n` paints
//! `palette[n - 1]`. The painter resolves the palette against the frame's
//! theme, builds one texture, and draws it with nearest-neighbour sampling,
//! so a picture of any size is one draw, not one command per mark: an
//! editor's minimap of a 100,000-line file is one raster, where a
//! [`crate::draw::DrawList`] would pass its 4,096-command bound after a
//! few thousand lines.
//!
//! **Why a node payload and not a seventh draw command.** The draw list is
//! closed at six commands, and growing it is a `drawlist-v2` change that
//! moves both frame-digest domains (`contracts/draw-list.md` §1,
//! `contracts/frame-identity.md`), so every digest anyone recorded would
//! change. A payload beside the canvas's list reaches the digest the way
//! the caret bar and the custom key did: appended, and written only when
//! present, so every frame without a raster keeps its digest.
//!
//! **Digest-visible, not hosted.** The cells are hashed once, at
//! construction ([`Raster::digest`]), together with the size and the palette
//! names. Two rasters that paint differently never share a digest, and a
//! frame that holds one is not blind the way a decoded image is.
//!
//! **Tokens, not colours.** The palette names theme tokens, so a theme
//! switch repaints the same raster in new colours without the producer
//! rebuilding it, and a red-green colour-blind theme reaches it like every
//! other ink.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::token::TokenName;

/// The most cells on one side of a raster: within every GPU texture limit
/// this project runs on.
pub const MAX_RASTER_SIDE: u32 = 4096;

/// The most palette entries: one byte per cell, with `0` transparent.
pub const MAX_RASTER_PALETTE: usize = 255;

/// Why a [`Raster`] was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RasterError {
    /// A side is zero or past [`MAX_RASTER_SIDE`].
    Size {
        /// Cells across.
        width: u32,
        /// Cells down.
        height: u32,
    },
    /// The cell count is not `width * height`.
    Cells {
        /// Cells given.
        found: usize,
        /// `width * height`.
        expected: usize,
    },
    /// More palette entries than [`MAX_RASTER_PALETTE`].
    Palette {
        /// Entries given.
        found: usize,
    },
    /// A cell names a palette entry that does not exist.
    Index {
        /// The first such cell, row-major.
        at: usize,
        /// Its value.
        value: u8,
    },
}

impl std::fmt::Display for RasterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size { width, height } => write!(
                f,
                "a raster of {width}x{height} cells: each side must be 1 to {MAX_RASTER_SIDE}"
            ),
            Self::Cells { found, expected } => {
                write!(
                    f,
                    "a raster with {found} cells where its size needs {expected}"
                )
            }
            Self::Palette { found } => write!(
                f,
                "a raster palette of {found} entries: the most is {MAX_RASTER_PALETTE}"
            ),
            Self::Index { at, value } => write!(
                f,
                "raster cell {at} names palette entry {value}, past the palette's end"
            ),
        }
    }
}

impl std::error::Error for RasterError {}

/// An indexed-colour picture. See the module docs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(into = "RasterWire")]
pub struct Raster {
    width: u32,
    height: u32,
    palette: Vec<TokenName>,
    cells: Arc<[u8]>,
    digest: u64,
}

impl Raster {
    /// Check and take a picture `width` by `height` cells, row-major.
    ///
    /// # Errors
    /// [`RasterError`]: a side out of range, the wrong cell count, too many
    /// palette entries, or a cell past the palette. Checked in that order,
    /// so a malformed raster always names the same first problem.
    pub fn new(
        width: u32,
        height: u32,
        palette: Vec<TokenName>,
        cells: Arc<[u8]>,
    ) -> Result<Self, RasterError> {
        if width == 0 || height == 0 || width > MAX_RASTER_SIDE || height > MAX_RASTER_SIDE {
            return Err(RasterError::Size { width, height });
        }
        let expected = width as usize * height as usize;
        if cells.len() != expected {
            return Err(RasterError::Cells {
                found: cells.len(),
                expected,
            });
        }
        if palette.len() > MAX_RASTER_PALETTE {
            return Err(RasterError::Palette {
                found: palette.len(),
            });
        }
        let top = palette.len();
        if let Some(at) = cells.iter().position(|&c| usize::from(c) > top) {
            return Err(RasterError::Index {
                at,
                value: cells[at],
            });
        }
        let digest = digest_of(width, height, &palette, &cells);
        Ok(Self {
            width,
            height,
            palette,
            cells,
            digest,
        })
    }

    /// Cells across.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Cells down.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The palette: cell `n` paints entry `n - 1`.
    #[must_use]
    pub fn palette(&self) -> &[TokenName] {
        &self.palette
    }

    /// The cells, row-major; `0` is transparent.
    #[must_use]
    pub fn cells(&self) -> &[u8] {
        &self.cells
    }

    /// A 64-bit hash of the whole picture: size, palette names and cells.
    /// Computed once, at construction, so a frame digest and a texture
    /// cache read it without hashing the cells again.
    #[must_use]
    pub fn digest(&self) -> u64 {
        self.digest
    }
}

fn digest_of(width: u32, height: u32, palette: &[TokenName], cells: &[u8]) -> u64 {
    let mut h = blake3::Hasher::new();
    h.update(b"petra-raster-v1");
    h.update(&width.to_le_bytes());
    h.update(&height.to_le_bytes());
    h.update(&(palette.len() as u64).to_le_bytes());
    for token in palette {
        // Length-prefixed, so `ab`,`c` and `a`,`bc` are two palettes.
        h.update(&(token.as_str().len() as u64).to_le_bytes());
        h.update(token.as_str().as_bytes());
    }
    h.update(cells);
    let bytes = h.finalize();
    let mut out = [0_u8; 8];
    out.copy_from_slice(&bytes.as_bytes()[..8]);
    u64::from_le_bytes(out)
}

/// The wire shape, so `serde` cannot build a [`Raster`] past
/// [`Raster::new`]'s checks.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RasterWire {
    width: u32,
    height: u32,
    palette: Vec<TokenName>,
    cells: Vec<u8>,
}

impl From<Raster> for RasterWire {
    fn from(r: Raster) -> Self {
        Self {
            width: r.width,
            height: r.height,
            palette: r.palette,
            cells: r.cells.to_vec(),
        }
    }
}

impl<'de> Deserialize<'de> for Raster {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let wire = RasterWire::deserialize(de)?;
        Self::new(wire.width, wire.height, wire.palette, wire.cells.into())
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::{Raster, RasterError};

    fn tok(s: &str) -> crate::token::TokenName {
        crate::token::TokenName::new(s).expect("token")
    }

    #[test]
    fn a_raster_is_checked_at_construction() {
        let ok = Raster::new(2, 2, vec![tok("text.primary")], vec![0, 1, 1, 0].into());
        assert!(ok.is_ok());
        assert_eq!(
            Raster::new(0, 2, vec![], vec![].into()),
            Err(RasterError::Size {
                width: 0,
                height: 2
            })
        );
        assert_eq!(
            Raster::new(2, 2, vec![], vec![0; 3].into()),
            Err(RasterError::Cells {
                found: 3,
                expected: 4
            })
        );
        assert_eq!(
            Raster::new(2, 1, vec![tok("text.primary")], vec![0, 2].into()),
            Err(RasterError::Index { at: 1, value: 2 })
        );
    }

    #[test]
    fn the_digest_moves_with_every_part_of_the_picture() {
        let base = || Raster::new(2, 1, vec![tok("text.primary")], vec![0, 1].into());
        let a = base().expect("raster").digest();
        assert_eq!(a, base().expect("raster").digest());
        let cell = Raster::new(2, 1, vec![tok("text.primary")], vec![1, 1].into());
        let ink = Raster::new(2, 1, vec![tok("text.muted")], vec![0, 1].into());
        let shape = Raster::new(1, 2, vec![tok("text.primary")], vec![0, 1].into());
        for other in [cell, ink, shape] {
            assert_ne!(a, other.expect("raster").digest());
        }
    }

    #[test]
    fn the_wire_round_trips_and_refuses_a_bad_raster() {
        let r = Raster::new(2, 1, vec![tok("text.primary")], vec![0, 1].into()).expect("raster");
        let json = serde_json::to_string(&r).expect("json");
        let back: Raster = serde_json::from_str(&json).expect("back");
        assert_eq!(back, r);
        let bad = r#"{"width":2,"height":1,"palette":[],"cells":[0,1]}"#;
        assert!(serde_json::from_str::<Raster>(bad).is_err());
    }
}
