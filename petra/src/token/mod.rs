//! Design tokens, themes, and immutable theme snapshots.
//!
//! Feature code references token *names*; a theme resolves names to values,
//! and exactly one immutable snapshot is in force for any one frame (FR-013,
//! FR-014, FR-016). The status subset pairs every colour with a shape or text
//! channel, so no state is conveyed by colour alone (FR-015); [`focus`] is the
//! same rule applied to keyboard focus, which is a status too.

use serde::{Deserialize, Serialize};

pub mod chrome;
/// The red-green colour-blindness simulation lane, shared by the token
/// gates here and the component gates in `crate::component`. Test-only.
#[cfg(test)]
pub(crate) mod colourblind;
pub mod focus;
pub mod name;
pub mod presenter;
pub mod rule;
pub mod selection;
pub mod shipped;
pub mod slot;
pub mod snapshot;
pub mod state;
pub mod status;
pub mod syntax;
pub mod tag;
pub mod theme;
pub mod value;
pub mod vocabulary;

pub use focus::FocusRing;
pub mod measure;
pub use name::{TokenName, TokenNameError};
pub use presenter::Presenter;
pub use selection::ThemeSelection;
pub use shipped::{
    BORDER_SUBTLE_TOKENS, CornerRole, CornerTokens, FIELD_TOKENS, Joined, LAYER_STATE_TOKENS,
    LAYER_TOKENS, SHADOW_GEOMETRY, ShadowGeometry, corner_for, corners_for, dark, gray10, gray90,
    gray100, light, shipped, standard_vocabulary, white,
};
pub use slot::{SlotSchema, SlotSpec, standard_slots};
pub use snapshot::ThemeSnapshot;
pub use state::{
    DerivedState, InteractionRank, STATE_SEPARATOR, base_slot, resolve_slot, resolve_state,
};
pub use status::{StatusShape, StatusToken, StatusTokenError};
pub use syntax::{SYNTAX_CLASSES, syntax_token};
pub use tag::{TagHue, tag_tones};
pub use theme::{Theme, ThemeError, ThemeId, ThemeMismatch, ThemeUnusable};
pub use value::{
    BorderStyle, ColorValue, MotionEasing, MotionValue, ShapeValue, Silhouette, SpringValue,
    TokenKind, TokenValue, TypographyFamily, TypographyValue, TypographyWeight,
};
pub use vocabulary::{DesignToken, Vocabulary};

/// Resolved light or dark mode. A digest input: the same tree under two modes
/// is two frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Light mode.
    Light,
    /// Dark mode.
    #[default]
    Dark,
}

impl ThemeMode {
    /// The mode's wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ThemeMode;

    #[test]
    fn mode_names_are_stable() {
        assert_eq!(ThemeMode::Light.as_str(), "light");
        assert_eq!(ThemeMode::Dark.as_str(), "dark");
    }
}
