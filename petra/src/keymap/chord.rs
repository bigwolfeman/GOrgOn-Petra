//! [`Chord`]: one [`KeyCode`] plus the [`Modifiers`] in force, with a
//! canonical text form.
//!
//! The text form is what an operator's configuration file and a plugin's
//! Lua both write (spec 010 FR-001), so [`fmt::Display`] and
//! [`std::str::FromStr`] are the two directions of one contract: rendering a
//! parsed chord must reproduce the exact bytes a well-formed input carried,
//! and a malformed string is refused with a reason rather than silently
//! defaulted.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::input::{KeyCode, Modifiers};

/// One key press together with the modifiers held at the moment it fired.
///
/// `Chord { key: KeyCode::Char('k'), modifiers: ctrl }` is the physical
/// event "control and k, together". A [`crate::keymap::binding::Binding`]'s
/// trigger is a non-empty sequence of these (spec 010 FR-002), so a chord is
/// the unit a trigger is built from, not the trigger itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    /// The key that was pressed.
    pub key: KeyCode,
    /// The modifiers held at the same time.
    pub modifiers: Modifiers,
}

impl Chord {
    /// A chord with no modifiers held.
    #[must_use]
    pub fn bare(key: KeyCode) -> Self {
        Self {
            key,
            modifiers: Modifiers::NONE,
        }
    }

    /// The reserved chord an operator uses to leave a raw claim
    /// (spec 010 FR-021a). `shift-esc`: shift is the only modifier a person
    /// holds without meaning to, so the reserved chord pairs it with a key
    /// nobody presses by accident.
    #[must_use]
    pub fn reserved_escape() -> Self {
        Self {
            key: KeyCode::Escape,
            modifiers: Modifiers::shift(),
        }
    }
}

/// Why a chord's text form failed to parse.
///
/// Carries the offending text and a human-readable reason, so a refusal
/// names what was wrong rather than leaving the caller to diff strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChordParseError {
    /// The text that failed to parse.
    pub input: String,
    /// Why it was refused.
    pub reason: String,
}

impl fmt::Display for ChordParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "malformed chord {:?}: {}", self.input, self.reason)
    }
}

impl std::error::Error for ChordParseError {}

impl ChordParseError {
    fn new(input: &str, reason: impl Into<String>) -> Self {
        Self {
            input: input.to_owned(),
            reason: reason.into(),
        }
    }
}

/// The canonical modifier prefixes, in the fixed order [`fmt::Display`]
/// renders them: control, then shift, then alt, then meta. A config file's
/// bytes must be stable, so this order is not "however the caller built the
/// struct" — it is fixed once, here, and nowhere else.
type ModifierPrefix = (&'static str, fn(Modifiers) -> bool);

const MODIFIER_PREFIXES: [ModifierPrefix; 4] = [
    ("ctrl-", |m| m.ctrl),
    ("shift-", |m| m.shift),
    ("alt-", |m| m.alt),
    ("meta-", |m| m.meta),
];

/// The canonical text for a named (non-character, non-function) key.
///
/// `Escape` renders as `esc`, the short form spec 010 FR-021a's reserved
/// chord `shift-esc` is written with; every other named key renders as its
/// own Rust identifier, matching the `alt-Left` example in the spec's
/// Definitions section.
fn named_key_text(key: KeyCode) -> Option<&'static str> {
    Some(match key {
        KeyCode::Tab => "Tab",
        KeyCode::Enter => "Enter",
        KeyCode::Escape => "esc",
        KeyCode::Space => "Space",
        KeyCode::Backspace => "Backspace",
        KeyCode::Delete => "Delete",
        KeyCode::Up => "Up",
        KeyCode::Down => "Down",
        KeyCode::Left => "Left",
        KeyCode::Right => "Right",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::PageUp => "PageUp",
        KeyCode::PageDown => "PageDown",
        KeyCode::Function(_) | KeyCode::Char(_) => return None,
    })
}

/// The key text a candidate string names, matched against the canonical
/// vocabulary — never a fallback guess.
fn parse_key_text(text: &str) -> Result<KeyCode, String> {
    match text {
        "Tab" => return Ok(KeyCode::Tab),
        "Enter" => return Ok(KeyCode::Enter),
        "esc" => return Ok(KeyCode::Escape),
        "Space" => return Ok(KeyCode::Space),
        "Backspace" => return Ok(KeyCode::Backspace),
        "Delete" => return Ok(KeyCode::Delete),
        "Up" => return Ok(KeyCode::Up),
        "Down" => return Ok(KeyCode::Down),
        "Left" => return Ok(KeyCode::Left),
        "Right" => return Ok(KeyCode::Right),
        "Home" => return Ok(KeyCode::Home),
        "End" => return Ok(KeyCode::End),
        "PageUp" => return Ok(KeyCode::PageUp),
        "PageDown" => return Ok(KeyCode::PageDown),
        _ => {}
    }
    if let Some(digits) = text.strip_prefix('f')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        let n: u32 = digits
            .parse()
            .map_err(|_| format!("{digits:?} is not a valid function key number"))?;
        return match u8::try_from(n) {
            Ok(n) if (1..=24).contains(&n) => Ok(KeyCode::Function(n)),
            _ => Err(format!("function key {n} is out of range 1-24")),
        };
    }
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => {
            if c.is_ascii_uppercase() {
                Err(format!(
                    "{c:?} must be written lower-case; use shift-{} for an uppercase letter",
                    c.to_ascii_lowercase()
                ))
            } else {
                Ok(KeyCode::Char(c))
            }
        }
        _ => Err(format!("{text:?} does not name a key")),
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (prefix, held) in MODIFIER_PREFIXES {
            if held(self.modifiers) {
                f.write_str(prefix)?;
            }
        }
        match self.key {
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::Function(n) => write!(f, "f{n}"),
            named => f.write_str(named_key_text(named).expect("every named key has text")),
        }
    }
}

/// The words a person reads for each modifier, in the canonical order.
const MODIFIER_WORDS: [(&str, fn(Modifiers) -> bool); 4] = [
    ("Ctrl", |m| m.ctrl),
    ("Shift", |m| m.shift),
    ("Alt", |m| m.alt),
    ("Meta", |m| m.meta),
];

impl Chord {
    /// The words a person reads for this chord, modifiers first in the
    /// canonical order, then the key: `["Ctrl", "Shift", "Z"]`.
    ///
    /// This is the display form, and only that. [`fmt::Display`] stays the
    /// parse form a configuration file writes (`ctrl-shift-z`); a menu, a
    /// palette row, a key cap or a tooltip shows these words instead, as the
    /// reference editors do. A one-character key is upper case, a function
    /// key is `F10`, and a named key reads as a person names it (`Enter`,
    /// `Escape`, `PgUp`).
    #[must_use]
    pub fn display_words(&self) -> Vec<String> {
        let mut words: Vec<String> = MODIFIER_WORDS
            .into_iter()
            .filter(|(_, held)| held(self.modifiers))
            .map(|(word, _)| word.to_owned())
            .collect();
        words.push(match self.key {
            KeyCode::Char(c) => c.to_uppercase().collect(),
            KeyCode::Function(n) => format!("F{n}"),
            KeyCode::Escape => "Escape".to_owned(),
            KeyCode::PageUp => "PgUp".to_owned(),
            KeyCode::PageDown => "PgDn".to_owned(),
            named => named_key_text(named)
                .expect("every named key has text")
                .to_owned(),
        });
        words
    }

    /// [`Self::display_words`] joined with `+`: `Ctrl+Shift+Z`, `Alt+F`,
    /// `F10`. The one chord text every surface shows.
    #[must_use]
    pub fn display_label(&self) -> String {
        self.display_words().join("+")
    }

    /// A sequence of chords as a person reads it: each
    /// [`Self::display_label`], joined by a space (`Ctrl+K Ctrl+S`).
    #[must_use]
    pub fn display_sequence(chords: &[Chord]) -> String {
        chords
            .iter()
            .map(Chord::display_label)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl FromStr for Chord {
    type Err = ChordParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(ChordParseError::new(s, "empty chord text"));
        }
        let mut rest = s;
        let mut modifiers = Modifiers::NONE;
        loop {
            let mut matched = false;
            for (prefix, held) in MODIFIER_PREFIXES {
                if let Some(after) = rest.strip_prefix(prefix) {
                    if after.is_empty() {
                        return Err(ChordParseError::new(
                            s,
                            format!("{prefix:?} has no key after it"),
                        ));
                    }
                    if held(modifiers) {
                        return Err(ChordParseError::new(
                            s,
                            format!("modifier {prefix:?} repeated"),
                        ));
                    }
                    match prefix {
                        "ctrl-" => modifiers.ctrl = true,
                        "shift-" => modifiers.shift = true,
                        "alt-" => modifiers.alt = true,
                        "meta-" => modifiers.meta = true,
                        _ => unreachable!("MODIFIER_PREFIXES is exhaustive"),
                    }
                    rest = after;
                    matched = true;
                    break;
                }
            }
            if !matched {
                break;
            }
        }
        let key = parse_key_text(rest).map_err(|reason| ChordParseError::new(s, reason))?;
        Ok(Chord { key, modifiers })
    }
}

impl Serialize for Chord {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let text = String::deserialize(de)?;
        Self::from_str(&text).map_err(|err| serde::de::Error::custom(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    /// The display form is title-case words joined by `+`, whatever the
    /// parse form says.
    #[test]
    fn the_display_label_reads_as_the_reference_editors_write_it() {
        let label = |text: &str| {
            text.parse::<super::Chord>()
                .expect("parses")
                .display_label()
        };
        assert_eq!(label("ctrl-z"), "Ctrl+Z");
        assert_eq!(label("ctrl-shift-z"), "Ctrl+Shift+Z");
        assert_eq!(label("alt-f"), "Alt+F");
        assert_eq!(label("alt-Enter"), "Alt+Enter");
        assert_eq!(label("shift-esc"), "Shift+Escape");
        assert_eq!(label("f10"), "F10");
        assert_eq!(label("shift-alt-Up"), "Shift+Alt+Up");
        assert_eq!(label("ctrl-PageDown"), "Ctrl+PgDn");
        assert_eq!(label("ctrl-/"), "Ctrl+/");
        assert_eq!(label("meta-Tab"), "Meta+Tab");
        let chords: Vec<super::Chord> = ["ctrl-k", "ctrl-s"]
            .iter()
            .map(|t| t.parse().expect("parses"))
            .collect();
        assert_eq!(super::Chord::display_sequence(&chords), "Ctrl+K Ctrl+S");
    }

    use super::*;

    fn ctrl() -> Modifiers {
        Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        }
    }

    fn alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Modifiers::NONE
        }
    }

    #[test]
    fn ctrl_k_round_trips() {
        let chord = Chord {
            key: KeyCode::Char('k'),
            modifiers: ctrl(),
        };
        assert_eq!(chord.to_string(), "ctrl-k");
        assert_eq!("ctrl-k".parse::<Chord>().unwrap(), chord);
    }

    #[test]
    fn ctrl_shift_p_round_trips() {
        let chord = Chord {
            key: KeyCode::Char('p'),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::NONE
            },
        };
        assert_eq!(chord.to_string(), "ctrl-shift-p");
        assert_eq!("ctrl-shift-p".parse::<Chord>().unwrap(), chord);
    }

    #[test]
    fn alt_left_round_trips() {
        let chord = Chord {
            key: KeyCode::Left,
            modifiers: alt(),
        };
        assert_eq!(chord.to_string(), "alt-Left");
        assert_eq!("alt-Left".parse::<Chord>().unwrap(), chord);
    }

    #[test]
    fn f5_round_trips() {
        let chord = Chord::bare(KeyCode::Function(5));
        assert_eq!(chord.to_string(), "f5");
        assert_eq!("f5".parse::<Chord>().unwrap(), chord);
    }

    #[test]
    fn shift_esc_round_trips() {
        let chord = Chord::reserved_escape();
        assert_eq!(chord.to_string(), "shift-esc");
        assert_eq!("shift-esc".parse::<Chord>().unwrap(), chord);
        assert_eq!(
            chord,
            Chord {
                key: KeyCode::Escape,
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::NONE
                },
            }
        );
    }

    #[test]
    fn modifier_order_is_canonical_regardless_of_construction() {
        // Display always emits ctrl, shift, alt, meta — the struct fields
        // carry no order of their own, so this is the only place an order
        // could leak in and it must not.
        let chord = Chord {
            key: KeyCode::Char('x'),
            modifiers: Modifiers {
                meta: true,
                alt: true,
                shift: true,
                ctrl: true,
            },
        };
        assert_eq!(chord.to_string(), "ctrl-shift-alt-meta-x");
    }

    #[test]
    fn a_malformed_chord_is_refused_with_a_reason() {
        let err = "".parse::<Chord>().unwrap_err();
        assert!(err.reason.contains("empty"));

        let err = "ctrl-".parse::<Chord>().unwrap_err();
        assert!(err.reason.contains("no key"));

        let err = "ctrl-ctrl-k".parse::<Chord>().unwrap_err();
        assert!(err.reason.contains("repeated"));

        let err = "f99".parse::<Chord>().unwrap_err();
        assert!(err.reason.contains("out of range"));

        let err = "banana".parse::<Chord>().unwrap_err();
        assert!(err.reason.contains("does not name a key"));

        let err = "ctrl-K".parse::<Chord>().unwrap_err();
        assert!(err.reason.contains("lower-case"));
    }

    /// T006's boundary pair: `Function(u8)` refuses `f0` and `f25` on parse.
    /// The range is 1..=24 — the same rule `petra-testkit`'s `parse_key`
    /// names (`petra/petra-testkit/src/wire.rs`: "`f0` and `f25` name no
    /// key"), so the chord text form and the wire form agree on where a
    /// function key stops being one. Both halves, because a range rule that
    /// refused `f1` and `f24` too would pass the refusals alone.
    #[test]
    fn f0_and_f25_are_refused_at_the_function_key_boundaries() {
        for text in ["f0", "f25"] {
            let err = text.parse::<Chord>().unwrap_err();
            assert!(
                err.reason.contains("out of range"),
                "{text:?} must be refused out of range, got {:?}",
                err.reason
            );
        }
        assert_eq!(
            "f1".parse::<Chord>().unwrap(),
            Chord::bare(KeyCode::Function(1))
        );
        assert_eq!(
            "f24".parse::<Chord>().unwrap(),
            Chord::bare(KeyCode::Function(24))
        );
    }

    #[test]
    fn escape_alone_parses_as_esc_not_escape() {
        assert_eq!(
            "esc".parse::<Chord>().unwrap(),
            Chord::bare(KeyCode::Escape)
        );
        assert!("Escape".parse::<Chord>().is_err());
    }

    #[test]
    fn a_literal_hyphen_key_round_trips() {
        // Char('-') is a real key on real keyboards; the parser must not
        // confuse the modifier separator with the key text.
        let chord = Chord {
            key: KeyCode::Char('-'),
            modifiers: ctrl(),
        };
        assert_eq!(chord.to_string(), "ctrl--");
        assert_eq!("ctrl--".parse::<Chord>().unwrap(), chord);
    }

    #[test]
    fn json_round_trip_uses_the_text_form() {
        let chord = Chord::reserved_escape();
        let json = serde_json::to_string(&chord).unwrap();
        assert_eq!(json, "\"shift-esc\"");
        let back: Chord = serde_json::from_str(&json).unwrap();
        assert_eq!(back, chord);
    }

    #[test]
    fn json_deserialize_refuses_malformed_text() {
        let err = serde_json::from_str::<Chord>("\"banana\"").unwrap_err();
        assert!(err.to_string().contains("does not name a key"));
    }

    /// Every named (non-character, non-function) key, the fourteen
    /// [`named_key_text`] renders. One list for the exhaustive cross below
    /// and the property strategy, so a fifteenth named key cannot be added
    /// to one home and forgotten in the other.
    const NAMED_KEYS: [KeyCode; 14] = [
        KeyCode::Tab,
        KeyCode::Enter,
        KeyCode::Escape,
        KeyCode::Space,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ];

    /// T006's cross for the named keys, exhaustive where the proptest below
    /// is statistical: fourteen keys times all sixteen modifier
    /// combinations, every one asserted to round-trip. Deterministic, so
    /// "the named keys are crossed with all sixteen combinations" is a fact
    /// about this test and not about a seed.
    #[test]
    fn every_named_key_round_trips_under_every_modifier_combination() {
        for key in NAMED_KEYS {
            for bits in 0u8..16 {
                let modifiers = Modifiers {
                    shift: bits & 1 != 0,
                    ctrl: bits & 2 != 0,
                    alt: bits & 4 != 0,
                    meta: bits & 8 != 0,
                };
                let chord = Chord { key, modifiers };
                let text = chord.to_string();
                let parsed: Chord = text
                    .parse()
                    .unwrap_or_else(|err| panic!("{text:?} must parse: {err}"));
                assert_eq!(parsed, chord, "{text:?} round-tripped to a different chord");
                assert_eq!(parsed.to_string(), text);
            }
        }
    }

    /// Any [`KeyCode`] variant: one of the fourteen named keys, a function
    /// key in the representable 1..=24, or a lower-case character.
    fn any_key_code() -> impl proptest::strategy::Strategy<Value = KeyCode> {
        use proptest::strategy::Strategy as _;
        proptest::prop_oneof![
            proptest::sample::select(NAMED_KEYS.to_vec()),
            (1u8..=24u8).prop_map(KeyCode::Function),
            proptest::char::range('a', 'z').prop_map(KeyCode::Char),
        ]
    }

    use proptest::prop_assert_eq;

    proptest::proptest! {
        /// T006's property test: every `KeyCode` variant crossed with the
        /// sixteen modifier combinations. Folded from the two narrower
        /// properties (`Char(a–z)` and `Function(1–24)` separately) that
        /// preceded it — this is each of them plus the named keys, one
        /// claim in one home.
        #[test]
        fn display_from_str_round_trips_for_any_key_code(
            key in any_key_code(),
            ctrl in proptest::bool::ANY,
            shift in proptest::bool::ANY,
            alt in proptest::bool::ANY,
            meta in proptest::bool::ANY,
        ) {
            let chord = Chord {
                key,
                modifiers: Modifiers { shift, ctrl, alt, meta },
            };
            let text = chord.to_string();
            let parsed: Chord = text.parse().expect("canonical text must parse");
            prop_assert_eq!(parsed, chord);
            prop_assert_eq!(parsed.to_string(), text);
        }
    }
}
