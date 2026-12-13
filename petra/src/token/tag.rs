//! The tag colour family: Carbon's ten tag hues, four tones each.
//!
//! Carbon v11 ships a component token set for Tag (`@carbon/themes`,
//! `tokens/themes/<theme>/tag.tokens.json`, read 2026-12-13): for each hue a
//! `tag-background-*`, a `tag-color-*` (the label ink), a `tag-hover-*` and a
//! `tag-border-*` (the operational tag's outline). The names here are Carbon's
//! own, so a reader can grep either code base for the other.
//!
//! The values are Carbon's palette steps (`@carbon/colors`,
//! `tokens/colors.tokens.json`, read the same day):
//!
//! | | White, Gray 10 | Gray 90, Gray 100 |
//! |---|---|---|
//! | background | step 20 | step 70 |
//! | ink | step 70 (the greys: 100) | step 20 (the greys: 10) |
//! | hover | step `20Hover` | step `70Hover`, walked (below) |
//! | border | step 40 | step 50 |
//!
//! # The label is the meaning, not the hue
//!
//! Ten hues at one palette step cannot stay apart for a red-green
//! colour-blind reader, and Carbon does not try: its tags carry their meaning
//! in the label text, and the hue groups tags a sighted reader already read.
//! Under this crate's deuteranope and protanope simulation
//! (`measure::separation`) the closest pair of tag backgrounds is less than
//! a tenth of the 30 ΔE\*ab status floor apart in both polarities: the same
//! colour. (A first estimate outside the crate put Purple and Blue at 0.9
//! for a deuteranope in the light themes, and Gray and Warm gray at 0.4 for
//! a protanope in the dark ones.)
//! `tag_hues_collapse_for_a_dichromat_so_the_label_carries_it`
//! pins that, so nobody later mistakes the hue for a channel; the tag
//! constructor refuses a blank label for the same reason.
//!
//! What this module does guarantee is that the label can always be read: the
//! ink clears 4.5:1 on the resting fill and on the hover fill, in all four
//! themes.
//!
//! # The one departure: the dark hover
//!
//! In Gray 90 and Gray 100 Carbon's `70Hover` fill is lighter than the resting
//! `70` and the label ink is a light step, so hovering lowers the label's
//! contrast. For Magenta, Blue, Cyan and Green it lands under 4.5:1 (Blue:
//! 4.35:1). [`hover_clearing`] walks such a fill back toward its resting tone,
//! one twentieth at a time, until the label clears 4.5:1 again. Three
//! twentieths at most; the hover still reads as a hover. Carbon's own fill is
//! kept wherever it already clears.

use std::collections::BTreeMap;

use crate::token::ThemeMode;
use crate::token::measure::contrast;
use crate::token::name::TokenName;
use crate::token::theme::ThemeId;
use crate::token::value::{ColorValue, TokenKind, TokenValue};
use crate::token::vocabulary::{DesignToken, Vocabulary};

/// Carbon's ten tag hues, in `_tag.scss` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TagHue {
    /// `red`.
    Red,
    /// `magenta`.
    Magenta,
    /// `purple`.
    Purple,
    /// `blue`.
    Blue,
    /// `cyan`.
    Cyan,
    /// `teal`.
    Teal,
    /// `green`.
    Green,
    /// `gray`.
    Gray,
    /// `cool-gray`.
    CoolGray,
    /// `warm-gray`.
    WarmGray,
}

impl TagHue {
    /// Every hue, in `_tag.scss` order.
    pub const ALL: [TagHue; 10] = [
        TagHue::Red,
        TagHue::Magenta,
        TagHue::Purple,
        TagHue::Blue,
        TagHue::Cyan,
        TagHue::Teal,
        TagHue::Green,
        TagHue::Gray,
        TagHue::CoolGray,
        TagHue::WarmGray,
    ];

    /// Carbon's name for the hue, as its token names spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            TagHue::Red => "red",
            TagHue::Magenta => "magenta",
            TagHue::Purple => "purple",
            TagHue::Blue => "blue",
            TagHue::Cyan => "cyan",
            TagHue::Teal => "teal",
            TagHue::Green => "green",
            TagHue::Gray => "gray",
            TagHue::CoolGray => "cool-gray",
            TagHue::WarmGray => "warm-gray",
        }
    }

    /// `tag-background-<hue>`: the pill's resting fill.
    #[must_use]
    pub const fn background(self) -> &'static str {
        self.names()[0]
    }

    /// `tag-color-<hue>`: the label and the dismiss glyph.
    #[must_use]
    pub const fn ink(self) -> &'static str {
        self.names()[1]
    }

    /// `tag-hover-<hue>`: the fill under the pointer.
    #[must_use]
    pub const fn hover(self) -> &'static str {
        self.names()[2]
    }

    /// `tag-border-<hue>`: the operational tag's outline.
    #[must_use]
    pub const fn border(self) -> &'static str {
        self.names()[3]
    }

    /// The four token names this hue declares, spelled once each as
    /// literals: a component binds a name it is handed from here and never
    /// assembles one (gate C1-8).
    const fn names(self) -> &'static [&'static str; 4] {
        &TAG_NAMES[self as usize]
    }

    /// The Carbon palette ramp this hue reads its steps from.
    const fn ramp(self) -> &'static Ramp {
        match self {
            TagHue::Red => &RED,
            TagHue::Magenta => &MAGENTA,
            TagHue::Purple => &PURPLE,
            TagHue::Blue => &BLUE,
            TagHue::Cyan => &CYAN,
            TagHue::Teal => &TEAL,
            TagHue::Green => &GREEN,
            TagHue::Gray => &GRAY,
            TagHue::CoolGray => &COOL_GRAY,
            TagHue::WarmGray => &WARM_GRAY,
        }
    }
}

/// Every hue's four names, in [`TagHue::ALL`] order: background, ink, hover,
/// border.
const TAG_NAMES: [[&str; 4]; 10] = [
    [
        "tag-background-red",
        "tag-color-red",
        "tag-hover-red",
        "tag-border-red",
    ],
    [
        "tag-background-magenta",
        "tag-color-magenta",
        "tag-hover-magenta",
        "tag-border-magenta",
    ],
    [
        "tag-background-purple",
        "tag-color-purple",
        "tag-hover-purple",
        "tag-border-purple",
    ],
    [
        "tag-background-blue",
        "tag-color-blue",
        "tag-hover-blue",
        "tag-border-blue",
    ],
    [
        "tag-background-cyan",
        "tag-color-cyan",
        "tag-hover-cyan",
        "tag-border-cyan",
    ],
    [
        "tag-background-teal",
        "tag-color-teal",
        "tag-hover-teal",
        "tag-border-teal",
    ],
    [
        "tag-background-green",
        "tag-color-green",
        "tag-hover-green",
        "tag-border-green",
    ],
    [
        "tag-background-gray",
        "tag-color-gray",
        "tag-hover-gray",
        "tag-border-gray",
    ],
    [
        "tag-background-cool-gray",
        "tag-color-cool-gray",
        "tag-hover-cool-gray",
        "tag-border-cool-gray",
    ],
    [
        "tag-background-warm-gray",
        "tag-color-warm-gray",
        "tag-hover-warm-gray",
        "tag-border-warm-gray",
    ],
];

/// The palette steps one hue's tag tones read. Hex, as `@carbon/colors`
/// prints them.
struct Ramp {
    s10: u32,
    s20: u32,
    s20_hover: u32,
    s40: u32,
    s50: u32,
    s70: u32,
    s70_hover: u32,
    s100: u32,
    /// The three greys take their light ink from step 100 and their dark ink
    /// from step 10; every chromatic hue takes 70 and 20.
    grey: bool,
}

const RED: Ramp = Ramp {
    s10: 0xfff1f1,
    s20: 0xffd7d9,
    s20_hover: 0xffc2c5,
    s40: 0xff8389,
    s50: 0xfa4d56,
    s70: 0xa2191f,
    s70_hover: 0xc21e25,
    s100: 0x2d0709,
    grey: false,
};
const MAGENTA: Ramp = Ramp {
    s10: 0xfff0f7,
    s20: 0xffd6e8,
    s20_hover: 0xffbdda,
    s40: 0xff7eb6,
    s50: 0xee5396,
    s70: 0x9f1853,
    s70_hover: 0xbf1d63,
    s100: 0x2a0a18,
    grey: false,
};
const PURPLE: Ramp = Ramp {
    s10: 0xf6f2ff,
    s20: 0xe8daff,
    s20_hover: 0xdcc7ff,
    s40: 0xbe95ff,
    s50: 0xa56eff,
    s70: 0x6929c4,
    s70_hover: 0x7c3dd6,
    s100: 0x1c0f30,
    grey: false,
};
const BLUE: Ramp = Ramp {
    s10: 0xedf5ff,
    s20: 0xd0e2ff,
    s20_hover: 0xb8d3ff,
    s40: 0x78a9ff,
    s50: 0x4589ff,
    s70: 0x0043ce,
    s70_hover: 0x0053ff,
    s100: 0x001141,
    grey: false,
};
const CYAN: Ramp = Ramp {
    s10: 0xe5f6ff,
    s20: 0xbae6ff,
    s20_hover: 0x99daff,
    s40: 0x33b1ff,
    s50: 0x1192e8,
    s70: 0x00539a,
    s70_hover: 0x0066bd,
    s100: 0x061727,
    grey: false,
};
const TEAL: Ramp = Ramp {
    s10: 0xd9fbfb,
    s20: 0x9ef0f0,
    s20_hover: 0x57e5e5,
    s40: 0x08bdba,
    s50: 0x009d9a,
    s70: 0x005d5d,
    s70_hover: 0x007070,
    s100: 0x081a1c,
    grey: false,
};
const GREEN: Ramp = Ramp {
    s10: 0xdefbe6,
    s20: 0xa7f0ba,
    s20_hover: 0x74e792,
    s40: 0x42be65,
    s50: 0x24a148,
    s70: 0x0e6027,
    s70_hover: 0x11742f,
    s100: 0x071908,
    grey: false,
};
const GRAY: Ramp = Ramp {
    s10: 0xf4f4f4,
    s20: 0xe0e0e0,
    s20_hover: 0xd1d1d1,
    s40: 0xa8a8a8,
    s50: 0x8d8d8d,
    s70: 0x525252,
    s70_hover: 0x636363,
    s100: 0x161616,
    grey: true,
};
const COOL_GRAY: Ramp = Ramp {
    s10: 0xf2f4f8,
    s20: 0xdde1e6,
    s20_hover: 0xcdd3da,
    s40: 0xa2a9b0,
    s50: 0x878d96,
    s70: 0x4d5358,
    s70_hover: 0x5d646a,
    s100: 0x121619,
    grey: true,
};
const WARM_GRAY: Ramp = Ramp {
    s10: 0xf7f3f2,
    s20: 0xe5e0df,
    s20_hover: 0xd8d0cf,
    s40: 0xada8a8,
    s50: 0x8f8b8b,
    s70: 0x565151,
    s70_hover: 0x696363,
    s100: 0x171414,
    grey: true,
};

/// The floor the label keeps on every fill it sits on: WCAG 1.4.3 body text.
pub const TAG_LABEL_FLOOR: f32 = 4.5;

/// How many equal steps [`hover_clearing`] may take from Carbon's hover fill
/// back to the resting fill.
const HOVER_WALK_STEPS: u8 = 20;

fn rgb(hex: u32) -> [u8; 3] {
    let [_, r, g, b] = hex.to_be_bytes();
    [r, g, b]
}

fn opaque(c: [u8; 3]) -> ColorValue {
    ColorValue::from_srgb8(c[0], c[1], c[2], 0xff)
}

fn mix(from: [u8; 3], to: [u8; 3], step: u8) -> [u8; 3] {
    let t = f32::from(step) / f32::from(HOVER_WALK_STEPS);
    std::array::from_fn(|i| {
        let v = f32::from(from[i]) * (1.0 - t) + f32::from(to[i]) * t;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let level = v.round().clamp(0.0, 255.0) as u8;
        level
    })
}

/// Carbon's `hover` fill if `ink` clears [`TAG_LABEL_FLOOR`] on it, or the
/// first step on the way back to `rest` that does. `rest` itself always
/// clears (the gate below proves it), so the walk ends.
fn hover_clearing(hover: [u8; 3], rest: [u8; 3], ink: [u8; 3]) -> [u8; 3] {
    (0..=HOVER_WALK_STEPS)
        .map(|step| mix(hover, rest, step))
        .find(|fill| contrast(opaque(ink), opaque(*fill)) >= TAG_LABEL_FLOOR)
        .unwrap_or(rest)
}

/// The four tones of `hue` under `mode`, in [`TagHue::names`] order:
/// background, ink, hover, border.
#[must_use]
pub fn tag_tones(hue: TagHue, mode: ThemeMode) -> [[u8; 3]; 4] {
    let ramp = hue.ramp();
    match mode {
        ThemeMode::Light => {
            let ink = if ramp.grey { ramp.s100 } else { ramp.s70 };
            [
                rgb(ramp.s20),
                rgb(ink),
                hover_clearing(rgb(ramp.s20_hover), rgb(ramp.s20), rgb(ink)),
                rgb(ramp.s40),
            ]
        }
        ThemeMode::Dark => {
            let ink = if ramp.grey { ramp.s10 } else { ramp.s20 };
            [
                rgb(ramp.s70),
                rgb(ink),
                hover_clearing(rgb(ramp.s70_hover), rgb(ramp.s70), rgb(ink)),
                rgb(ramp.s50),
            ]
        }
    }
}

fn name(n: &str) -> TokenName {
    TokenName::new(n).unwrap_or_else(|err| panic!("tag name {n:?} must be well-formed: {err}"))
}

/// Declare the forty tag names.
pub(crate) fn declare(vocab: &mut Vocabulary) {
    for hue in TagHue::ALL {
        for token in hue.names() {
            vocab.declare(DesignToken::new(name(token), TokenKind::Color));
        }
    }
}

/// Assign the forty tag tones of `id`. White and Gray 10 share the light
/// steps and Gray 90 and Gray 100 the dark ones, as Carbon's token files do.
pub(crate) fn insert(values: &mut BTreeMap<TokenName, TokenValue>, id: ThemeId) {
    for hue in TagHue::ALL {
        for (token, tone) in hue.names().iter().zip(tag_tones(hue, id.mode())) {
            values.insert(name(token), TokenValue::Color(opaque(tone)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::measure::{MIN_STATUS_SEPARATION, VISIONS, separation};
    use crate::token::shipped::shipped;

    fn colour(theme: &crate::token::Theme, token: &str) -> ColorValue {
        match theme.value(&name(token)) {
            Some(TokenValue::Color(c)) => *c,
            other => panic!("{token} is not a colour: {other:?}"),
        }
    }

    /// Carbon's own steps land where its token files put them: background
    /// 20 / 70, ink 70 / 20 (greys 100 / 10), border 40 / 50, hover
    /// `20Hover` in the light themes.
    #[test]
    fn every_theme_assigns_carbons_steps() {
        for id in ThemeId::ALL {
            let theme = shipped(id);
            for hue in TagHue::ALL {
                let ramp = hue.ramp();
                let (bg, ink, border) = match id.mode() {
                    ThemeMode::Light => (
                        ramp.s20,
                        if ramp.grey { ramp.s100 } else { ramp.s70 },
                        ramp.s40,
                    ),
                    ThemeMode::Dark => (
                        ramp.s70,
                        if ramp.grey { ramp.s10 } else { ramp.s20 },
                        ramp.s50,
                    ),
                };
                assert_eq!(colour(&theme, hue.background()), opaque(rgb(bg)));
                assert_eq!(colour(&theme, hue.ink()), opaque(rgb(ink)));
                assert_eq!(colour(&theme, hue.border()), opaque(rgb(border)));
                if id.mode() == ThemeMode::Light {
                    assert_eq!(
                        colour(&theme, hue.hover()),
                        opaque(rgb(ramp.s20_hover)),
                        "{} {}: the light hover is Carbon's, unwalked",
                        id.as_str(),
                        hue.as_str()
                    );
                }
            }
        }
    }

    /// The label is the tag's meaning, so it is readable on every fill it
    /// sits on: resting and hovered, every hue, every theme.
    #[test]
    fn the_label_clears_the_body_floor_at_rest_and_under_the_pointer() {
        for id in ThemeId::ALL {
            let theme = shipped(id);
            for hue in TagHue::ALL {
                let ink = colour(&theme, hue.ink());
                for fill in [hue.background(), hue.hover()] {
                    let ratio = contrast(ink, colour(&theme, fill));
                    assert!(
                        ratio >= TAG_LABEL_FLOOR,
                        "{} {} on {fill} is {ratio:.2}:1",
                        id.as_str(),
                        hue.ink()
                    );
                }
            }
        }
    }

    /// The departure is as small as it says: a dark hover is Carbon's own
    /// fill or at most three twentieths of the way back to rest, and it still
    /// differs from the resting fill, so the hover remains visible.
    #[test]
    fn the_dark_hover_walk_is_small_and_still_a_hover() {
        for hue in TagHue::ALL {
            let ramp = hue.ramp();
            let [rest, _, hover, _] = tag_tones(hue, ThemeMode::Dark);
            let walked = (0..=HOVER_WALK_STEPS)
                .position(|step| mix(rgb(ramp.s70_hover), rgb(ramp.s70), step) == hover)
                .expect("the hover is a point on the walk");
            assert!(walked <= 3, "{} walked {walked} steps", hue.as_str());
            assert_ne!(
                hover,
                rest,
                "{}: the hover vanished into rest",
                hue.as_str()
            );
        }
        // Blue is the case the walk exists for: Carbon's fill is 4.35:1.
        let blue = BLUE;
        assert!(contrast(opaque(rgb(blue.s20)), opaque(rgb(blue.s70_hover))) < TAG_LABEL_FLOOR);
    }

    /// Why a tag's label is mandatory: at one palette step, the ten hues are
    /// not ten colours to a red-green colour-blind reader. If this ever stops
    /// holding, the hues changed, and the constructor's rule still stands.
    #[test]
    fn tag_hues_collapse_for_a_dichromat_so_the_label_carries_it() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let mut closest = f32::INFINITY;
            for (i, a) in TagHue::ALL.iter().enumerate() {
                for b in &TagHue::ALL[i + 1..] {
                    let fa = opaque(tag_tones(*a, mode)[0]);
                    let fb = opaque(tag_tones(*b, mode)[0]);
                    for (_, matrix) in VISIONS {
                        closest = closest.min(separation(fa, fb, matrix));
                    }
                }
            }
            assert!(
                closest < MIN_STATUS_SEPARATION / 10.0,
                "{mode:?}: the closest tag pair is ΔE*ab {closest:.1} apart"
            );
        }
    }
}
