//! Frame identity: the canonical serialization and its BLAKE3 digest.
//!
//! `contracts/frame-identity.md` is binding here. The digest covers placements
//! and paint state, never pixels and never anything that varies between two
//! runs of the same inputs — no clock, no timing, no address, no iteration
//! order of a hash map.

use crate::draw::{Affine, ColorRef, Command, Corners, DrawList, Paint, PathVerb, Stroke, Width};
use crate::frame::placement::{
    CaretPaint, PaintContent, PaintState, Placement, PlacementSemantics, TextPaint,
};
use crate::frame::rounding::round_rect;
use crate::frame::viewport::Viewport;
use crate::geom::Scale;

/// Domain separation for the frame as a whole. A digest computed under a
/// different prefix can never collide with one computed under this prefix, so
/// the version bump that a serialization change requires cannot be forgotten
/// quietly.
///
/// [`crate::frame::placement::PaintContent::insertion`], a field's caret
/// bar, moves no prefix. It is written at the very end of the payload
/// stream and only when there is one, the rule the underline flag follows,
/// so every payload without a bar keeps the digest it had.
///
/// `v10` covers [`crate::frame::placement::PaintContent::selection`], the
/// stretch of a text node's own string the operator has selected. It rides
/// the *payload* stream after the draw list, so [`PAINT_DOMAIN`] moves to
/// `v6` and the frame prefix moves with it. It is a picture-deciding payload:
/// a highlight is a filled rectangle behind glyphs, and while a drag grows
/// one the string, the style, the colour runs and the token map are all
/// unchanged — so nothing else in the stream could tell the frames apart.
/// The consequence is the same one `v6` had for hover: a drag across a code
/// block is a **mutating** gesture, and two frames differing only in which
/// words are lit no longer share a digest.
///
/// `v9` covers [`crate::frame::placement::TextPaint::runs`], the colour runs
/// a text node lays over its own string (`Props::runs`). It rides the
/// *payload* stream inside `TextPaint`, so [`PAINT_DOMAIN`] moves to `v5` and
/// the frame prefix moves with it. The same sentence in two inks is two
/// pictures, and nothing else in the stream can tell them apart: the string,
/// the style, the wrap and the cap are all identical, and the node's own
/// `foreground` binding is the ink of the *uncoloured* remainder. The run
/// count is written even when it is zero, because a field that appeared only
/// sometimes would let an empty list and a single zero-length run hash alike.
///
/// `v8` covers [`crate::frame::placement::PaintContent::canvas`], the draw
/// list a `canvas` node executes (`contracts/draw-list.md` §4). Like the caret
/// it rides the *payload* stream, so [`PAINT_DOMAIN`] moves to `v4` and the
/// frame prefix moves with it. It is the largest thing the payload stream has
/// ever carried and the one with the strongest reason to be there: a canvas is
/// worth having over a registered custom painter precisely because its picture
/// is *in* the digest rather than named by it, and a digest blind to a
/// command would hand that guarantee back.
///
/// `v7` covers [`crate::frame::placement::CaretPaint`], the caret an anchored
/// surface draws back at the node it is anchored to. It reaches the frame
/// through the *payload* stream rather than the leaf one, so [`PAINT_DOMAIN`]
/// moves with it — the first time it has moved since `v2` — and the frame
/// prefix moves because the frame prefix moves on any change below it. It is
/// a picture-deciding payload and not bookkeeping: the fallback ladder can
/// put the same popover above or below the same button depending on the
/// window, and those are two different pictures. A digest blind to the side
/// would let a screenshot consumer accept the wrong one.
///
/// `v6` covers the five interaction-state flags
/// [`PlacementSemantics::hovered`], [`PlacementSemantics::active`],
/// [`PlacementSemantics::captured`], [`PlacementSemantics::read_only`] and
/// [`PlacementSemantics::skeleton`], appended to the leaf stream after
/// `focused` in that order (`contracts/interaction-state.md` §3). Each one
/// picks a different token family for the same slot, so each one decides the
/// picture the same way `focused` does. The consequence worth stating out
/// loud: `Action::Hover` becomes a **mutating** action, and two frames
/// differing only in which node the pointer is over no longer share a digest.
/// That is the design, not a cost of it — a screenshot consumer holding
/// `(seq, digest)` would otherwise accept an image with the wrong control lit.
/// No other field moved, and [`NODE_DOMAIN`] is unchanged: the leaf framing is
/// the same, only its field list grew.
///
/// `v5` covers [`PaintState::overflowed`]. `layout::text::place` used to fold
/// "an ellipsis policy fired" and "the box was too small" into the single
/// `truncated` bit; splitting them adds a bit to the leaf stream. It is a
/// picture-deciding bit and not merely bookkeeping: an overflowing run is now
/// clipped to its own rect, so two frames that differ in it differ in what
/// reaches the screen. No other field moved.
///
/// `v4` restructures the digest from one flat BLAKE3 stream over every
/// placement into a Merkle tree over the placement tree — see [`NODE_DOMAIN`]
/// and [`SUBTREE_DOMAIN`]. The flat form hashed a pre-order *flattening* of
/// the tree, so two differently-shaped trees that flattened to the same
/// sequence of fields shared one digest; nothing in this crate has ever been
/// shown able to produce such a pair (see
/// `the_merkle_form_is_at_least_as_strict_as_the_flat_form_would_have_been`
/// in this module's tests), but the Merkle form hashes the *shape*, closing
/// the gap regardless. It also gives an unchanged subtree a hash that does
/// not depend on re-walking it, which is what a reuse pass needs
/// (`.agents/notes/implemented/architecture/2026-08-22-petra-incremental-frames.md`).
/// No per-placement field moved: the leaf stream below is byte-for-byte what
/// `v3`'s shared stream wrote per placement, just framed differently.
///
/// `v3` covered [`PlacementSemantics::focused`]: `gorgon-petra-egui` paints a
/// focus ring, so two frames differing only in which node holds keyboard focus
/// are two different pictures, and a screenshot consumer verifying
/// `(seq, digest)` would otherwise accept the wrong image. `v2` covered the
/// paint payload — token bindings, typography, wrap policy, line cap, image
/// source, custom painter name — through [`PaintState::paint_hash`]. `v1`
/// covered only the text content hash, the truncation flag, and the theme
/// revision, so two frames that bound the same node's `background` to two
/// different colours shared one digest.
pub const DOMAIN: &[u8] = b"gorgon-petra-frame-v10";

/// Domain separation for one placement's leaf hash.
///
/// Every placement hashes alone under this prefix — the exact field stream
/// the flat `v3` digest used to append to one shared buffer — and the result
/// feeds [`combine_subtree_hash`] as that placement's own contribution. A
/// leaf's hash is a function of that one placement only, never of its
/// position in the tree or of any sibling; position and shape are what
/// [`SUBTREE_DOMAIN`] adds on top.
pub const NODE_DOMAIN: &[u8] = b"gorgon-petra-node-v1";

/// Domain separation for a subtree hash.
///
/// [`combine_subtree_hash`] is the one function that reads this prefix, and
/// it is used for every subtree in a frame — the full walk in [`digest`] and,
/// later, the incremental path both call it, so there is exactly one
/// definition of what combining a node with its children means.
pub const SUBTREE_DOMAIN: &[u8] = b"gorgon-petra-subtree-v1";

/// Domain separation for the nested paint-payload hash.
///
/// A separate prefix rather than none: [`hash_paint_content`] is a public
/// function whose output stands alone in [`PaintState::paint_hash`], and a
/// consumer reimplementing it needs to know its stream is not the frame
/// stream.
///
/// The two prefixes version two streams, and they are **not** locked to one
/// number. [`DOMAIN`] versions the frame's identity as a whole, so it moves
/// whenever either stream changes — a paint-stream change moves every frame
/// digest through [`PaintState::paint_hash`] and must be announced. This one
/// versions only the payload stream, so it stays put while that stream is
/// unchanged: `v3` of the frame stream added a field to the *placement*, and
/// `v4` changed only the *framing* around placements, from a flat stream to a
/// Merkle tree — the payload stream itself was untouched by either, and the
/// prefix stayed at `v2` through both. Bumping it alongside either would have
/// restated every paint hash under a version whose definition never moved,
/// which is exactly the false signal a second implementation reads these
/// prefixes to avoid.
///
/// `v3` was the first move it earned: the payload stream itself gained a
/// member, [`crate::frame::placement::PaintContent::caret`], appended after
/// the token map. Frame `v7` moved with it, because the frame prefix moves on
/// any change below it.
///
/// `v4` is the second, and it is the draw list
/// ([`crate::frame::placement::PaintContent::canvas`]), appended after the
/// caret under its own nested prefix [`DRAWLIST_DOMAIN`]. Frame `v8` moves
/// with it for the same reason.
///
/// `v6` is the selected byte range
/// ([`crate::frame::placement::PaintContent::selection`]), appended after the
/// draw list. Frame `v10` moves with it. (`v5` was
/// [`crate::frame::placement::TextPaint::runs`], inside the text payload
/// rather than appended to this one.)
pub const PAINT_DOMAIN: &[u8] = b"gorgon-petra-paint-v6";

/// Domain separation for the nested draw-list hash.
///
/// Its own prefix rather than a run of fields appended to the payload stream,
/// for the reason [`PAINT_DOMAIN`] has one: the command vocabulary is versioned
/// on its own axis (`crate::draw::VERSION`), and a second implementation
/// reproducing a canvas's contribution needs to know which stream it is
/// reproducing. A seventh command or a new field on an existing one moves this
/// to `v2` — and, per `contracts/frame-identity.md`'s "Changing the stream",
/// moves [`PAINT_DOMAIN`] and [`DOMAIN`] with it, because the payload stream
/// is then a different stream.
pub const DRAWLIST_DOMAIN: &[u8] = b"gorgon-petra-drawlist-v1";

/// A frame's content fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameDigest([u8; 32]);

impl FrameDigest {
    /// The raw bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lower-case hex, the wire form.
    #[must_use]
    pub fn hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for byte in self.0 {
            out.push(char::from_digit(u32::from(byte >> 4), 16).expect("nibble"));
            out.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("nibble"));
        }
        out
    }
}

impl std::fmt::Display for FrameDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.hex())
    }
}

/// A float as a canonical shortest round-trip decimal string.
///
/// Cross-target digest equality (SC-004) needs one printed form for one value.
/// Rust's `Display` for `f32` already emits the shortest string that parses
/// back to the same bits, on every target; the two cases it does not settle
/// are handled here: negative zero prints as `0`, and a non-finite value —
/// which a sane measurement never produces — prints as `0` rather than
/// poisoning a frame's identity with `NaN`.
#[must_use]
pub fn canonical_decimal(value: f32) -> String {
    Decimal::of(value).as_str().to_owned()
}

/// [`canonical_decimal`]'s text, on the stack.
///
/// The digest prints one decimal per float, and a draw list carries up to
/// [`crate::draw::MAX_DRAW_PATH_SEGMENTS`] points of them. A `String` per
/// float was most of `hash_draw_list`'s cost (`contracts/draw-list.md` §5),
/// so the canonical writer formats into this buffer instead. The text is
/// byte for byte what [`canonical_decimal`] returns, so no digest moves.
struct Decimal {
    buf: [u8; Self::CAP],
    len: usize,
}

impl Decimal {
    /// Longer than any `f32` `Display` prints: the longest, the smallest
    /// subnormal with its sign, is 48 bytes.
    const CAP: usize = 64;

    fn of(value: f32) -> Self {
        let mut out = Self {
            buf: [0; Self::CAP],
            len: 0,
        };
        if !value.is_finite() || value == 0.0 {
            out.push(b'0');
        } else if value.fract() == 0.0 && value.abs() < 16_777_216.0 {
            // Integral and exact: `Display` prints the bare integer, which a
            // digit loop produces without the float formatter.
            #[allow(clippy::cast_possible_truncation)]
            let int = value as i32;
            if int < 0 {
                out.push(b'-');
            }
            let mut digits = [0u8; 8];
            let mut n = int.unsigned_abs();
            let mut at = digits.len();
            loop {
                at -= 1;
                #[allow(clippy::cast_possible_truncation)]
                let digit = (n % 10) as u8;
                digits[at] = b'0' + digit;
                n /= 10;
                if n == 0 {
                    break;
                }
            }
            for &d in &digits[at..] {
                out.push(d);
            }
        } else {
            use std::fmt::Write as _;
            write!(out, "{value}").expect("an f32 prints in under 64 bytes");
        }
        out
    }

    fn push(&mut self, byte: u8) {
        self.buf[self.len] = byte;
        self.len += 1;
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).expect("decimal text is ASCII")
    }
}

impl std::fmt::Write for Decimal {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        if end > Self::CAP {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// A 64-bit content hash of a text run, for the digest's paint-state field.
#[must_use]
pub fn hash_text(text: &str) -> u64 {
    truncate64(&blake3::hash(text.as_bytes()))
}

/// The leading 64 bits of a BLAKE3 hash, little-endian.
///
/// Truncation is deliberate and the reason it is safe is written down in
/// `contracts/frame-identity.md`: the digest is not a MAC. These 64 bits are
/// an input to a 256-bit frame digest that detects drift and nondeterminism,
/// not an adversary.
fn truncate64(hash: &blake3::Hash) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&hash.as_bytes()[..8]);
    u64::from_le_bytes(bytes)
}

/// A 64-bit hash of everything a node draws beyond its rect.
///
/// This is what [`PaintState::paint_hash`] carries, and it is the only route
/// by which a token binding, a typography token, a wrap policy, a line cap, an
/// image source, or a custom painter name reaches the frame digest — none of
/// them live on [`Placement`].
///
/// A node that draws nothing of its own hashes to **zero**, the same value a
/// fresh [`PaintState`] carries. The dispatcher attaches only non-empty
/// payloads (`crate::layout::place`), so without this rule an explicitly empty
/// payload and an absent one would be two different frames while drawing the
/// same picture.
#[must_use]
pub fn hash_paint_content(content: &PaintContent) -> u64 {
    if content.is_empty() {
        return 0;
    }
    // No rest pattern, on purpose: a new field on `PaintContent` stops
    // compiling here until someone decides whether it changes the picture.
    let PaintContent {
        text,
        image,
        custom,
        custom_key,
        tokens,
        caret,
        canvas,
        raster,
        selection,
        insertion,
        // Dropped, and the only field here that is: the Markdown a picture
        // stands for reaches the clipboard, never a pixel. Two frames
        // differing in it are the same picture, which is exactly what a frame
        // digest promises to say (`contracts/frame-identity.md` §2). Hashing
        // it would put a clipboard concern into frame identity and move
        // `DOMAIN` for a change no screenshot can show.
        markdown: _,
    } = content;

    let mut w = Canonical::new();
    w.bytes(PAINT_DOMAIN);
    match text {
        Some(TextPaint {
            text,
            style,
            scale,
            wrap,
            max_lines,
            runs,
            marks,
        }) => {
            w.bool(true);
            w.text(text);
            w.opt_text(style.as_deref());
            w.text(wrap.as_str());
            w.opt_u64(max_lines.map(|n| n as u64));
            // Colour runs decide the picture — the same string in two inks is
            // two pictures — so they go in the stream, length first, the way
            // `tokens` does below. Written unconditionally, including the
            // zero for the ordinary uncoloured run, because a field that
            // appears only sometimes makes the stream ambiguous: an empty
            // list and a single run of length zero would hash alike.
            w.u64(runs.len() as u64);
            for run in runs {
                w.u64(run.len as u64);
                w.opt_text(run.foreground.as_deref());
            }
            // An underline is a picture change, so it hashes. Written only
            // for a list that has one, after the runs, so every frame drawn
            // before the field existed keeps its digest; the run count above
            // already fixes where this list ends, and a frame with no
            // underline writes nothing here.
            if runs.iter().any(|run| run.underline) {
                w.text("underline");
                for run in runs {
                    w.bool(run.underline);
                }
            }
            // A strike is a picture change on the same terms.
            if runs.iter().any(|run| run.strike) {
                w.text("strike");
                for run in runs {
                    w.bool(run.strike);
                }
            }
            // A band behind a run and a run's weight are picture changes the
            // same way, written on the same terms: only for a list that has
            // one, after everything before them, so every frame without a
            // band or a weight keeps its digest. The band was missing from
            // the stream until the weight joined it, so two frames differing
            // only in a search hit's band hashed alike.
            if runs.iter().any(|run| run.background.is_some()) {
                w.text("background");
                for run in runs {
                    w.opt_text(run.background.as_deref());
                }
            }
            if runs.iter().any(|run| run.weight.is_some()) {
                w.text("weight");
                for run in runs {
                    w.opt_text(run.weight.map(crate::token::TypographyWeight::as_str));
                }
            }
            // The slant last, on the same terms: a list with no italic run
            // keeps the digest it had before the field existed.
            if runs.iter().any(|run| run.italic) {
                w.text("italic");
                for run in runs {
                    w.bool(run.italic);
                }
            }
            // Inline code after the slant, on the same terms.
            if runs.iter().any(|run| run.code) {
                w.text("code");
                for run in runs {
                    w.bool(run.code);
                }
            }
            // A text scale is a picture change (the same run at twice the
            // size), written on the same terms again: only when it is not
            // one, after everything before it, so every frame drawn at the
            // theme's own size keeps its digest.
            if *scale != Scale::ONE {
                w.text("text-scale");
                w.decimal(scale.factor());
            }
            // Marks around the glyphs (bands, frames, under-lines, carets)
            // are picture changes on the same terms: written only for a
            // text that has one, last, so every frame without a mark keeps
            // its digest. The shape goes in by wire name, not discriminant.
            if !marks.is_empty() {
                w.text("text-marks");
                w.u64(marks.len() as u64);
                for mark in marks {
                    w.u64(mark.range.start as u64);
                    w.u64(mark.range.end as u64);
                    w.text(mark.shape.as_str());
                    w.text(&mark.token);
                }
            }
        }
        None => w.bool(false),
    }
    w.opt_text(image.as_deref());
    w.opt_text(custom.as_deref());
    // `BTreeMap` iterates in key order on every target, which is what makes
    // this stream reproducible; a `HashMap` here would be a nondeterminism
    // bug that only some runs would show.
    w.u64(tokens.len() as u64);
    for (slot, token) in tokens {
        w.text(slot);
        w.text(token);
    }
    // The caret is a shape the engine draws, and a flip moves it from one
    // side of a popover to the other — two different pictures, so two
    // different digests (`contracts/anchored-placement.md` §5). The side goes
    // in by name rather than by discriminant, so reordering `Edge` can never
    // silently rewrite a published digest, and the geometry goes in as
    // canonical decimals, the same rule every other float in these streams
    // follows.
    match caret {
        Some(CaretPaint {
            side,
            tip_x,
            tip_y,
            w: base,
            h: depth,
        }) => {
            w.bool(true);
            w.text(side.as_str());
            w.decimal(*tip_x);
            w.decimal(*tip_y);
            w.decimal(*base);
            w.decimal(*depth);
        }
        None => w.bool(false),
    }
    // Appended after the caret, as one nested `u64` rather than as a run of
    // fields spliced into this stream: the command vocabulary versions on its
    // own axis, and `hash_draw_list` is where that version lives
    // (`contracts/draw-list.md` §4).
    match canvas {
        Some(list) => {
            w.bool(true);
            w.u64(hash_draw_list(list));
        }
        None => w.bool(false),
    }
    // The selected run, last, appended after the draw list. A highlight is a
    // filled rectangle behind glyphs, and nothing else in this stream can
    // tell one frame from the next while it grows: the string, the style, the
    // runs and the token map are all identical from the first character of a
    // drag to the last. A digest blind to it would let a screenshot consumer
    // holding `(seq, digest)` accept a picture with the wrong words lit.
    //
    // Two `u64`s behind a bool rather than a pair of `opt_u64`s, so the
    // absent case — which is every placement but one — costs one byte.
    match selection {
        Some(range) => {
            w.bool(true);
            w.u64(range.start as u64);
            w.u64(range.end as u64);
        }
        None => w.bool(false),
    }
    // A field's caret bar, last of all and written only when there is one,
    // so every frame drawn before the bar existed keeps its digest. Nothing
    // follows it in the stream, so the marker cannot be confused with the
    // start of another field.
    if let Some(at) = insertion {
        w.text("insertion");
        w.u64(*at as u64);
    }
    // A custom node's instance key, after the caret bar and only when there
    // is one, for the same reason: every frame drawn before the field existed
    // keeps its digest. Both markers are length-prefixed text, so a stream
    // with one cannot read as a stream with the other.
    if let Some(key) = custom_key {
        w.text("custom_key");
        w.text(key);
    }
    // A canvas's raster, last, and only when there is one, for the same
    // reason again. Its digest covers the size, the palette's token names
    // and every cell (`crate::tree::Raster::digest`), so the picture is in
    // the frame's identity, not only its presence.
    if let Some(raster) = raster {
        w.text("raster");
        w.u64(raster.digest());
    }
    truncate64(&blake3::hash(&w.finish()))
}

/// A 64-bit hash of a canvas's whole picture.
///
/// The stream is a command count and then every command's wire name and every
/// field in declaration order, floats as [`canonical_decimal`] — the same
/// primitive `opacity` has always used, so a canvas float and a placement
/// float are printed by one rule on every target.
///
/// Two things this deliberately does **not** do (`contracts/draw-list.md` §4):
///
/// * **No device rounding.** A canvas's interior is tessellated at sub-pixel
///   precision, so rounding a control point here would hash a picture nothing
///   draws. Only the canvas's own placement rect rounds, and it rounds in
///   [`leaf_bytes`] with every other placement rect.
/// * **No quantization.** A one-ulp change from an author is a change, and it
///   digests as one. Snapping floats to a grid to damp authoring churn would
///   buy a quieter digest by making it lie about small moves.
///
/// Commands and verbs go in **by name**, never by discriminant, so reordering
/// `crate::draw::Command` can never silently rewrite a published digest.
#[must_use]
pub fn hash_draw_list(list: &DrawList) -> u64 {
    let mut w = Canonical::new();
    w.bytes(DRAWLIST_DOMAIN);
    w.text(crate::draw::VERSION);
    w.u64(list.len() as u64);
    for command in list.commands() {
        w.text(command.as_str());
        match command {
            Command::Push {
                transform,
                clip,
                opacity,
            } => {
                match transform {
                    Some(Affine { tx, ty, sx, sy }) => {
                        w.bool(true);
                        for v in [tx, ty, sx, sy] {
                            w.decimal(*v);
                        }
                    }
                    None => w.bool(false),
                }
                match clip {
                    Some(rect) => {
                        w.bool(true);
                        hash_logical_rect(&mut w, *rect);
                    }
                    None => w.bool(false),
                }
                match opacity {
                    Some(v) => {
                        w.bool(true);
                        w.decimal(*v);
                    }
                    None => w.bool(false),
                }
            }
            Command::Pop => {}
            Command::Rect {
                rect,
                radius:
                    Corners {
                        top_left,
                        top_right,
                        bottom_right,
                        bottom_left,
                    },
                snap,
                paint,
            } => {
                hash_logical_rect(&mut w, *rect);
                for v in [top_left, top_right, bottom_right, bottom_left] {
                    w.decimal(*v);
                }
                w.bool(*snap);
                hash_paint(&mut w, paint);
            }
            Command::Ellipse {
                center,
                radii,
                paint,
            } => {
                w.decimal(center.x);
                w.decimal(center.y);
                w.decimal(radii.w);
                w.decimal(radii.h);
                hash_paint(&mut w, paint);
            }
            Command::Path {
                verbs,
                closed,
                paint,
            } => {
                w.u64(verbs.len() as u64);
                for verb in verbs {
                    w.text(verb.as_str());
                    // Every point the verb carries, control points included:
                    // a cubic whose handles moved is a different curve and
                    // therefore a different picture.
                    match verb {
                        PathVerb::MoveTo(p) | PathVerb::LineTo(p) => {
                            w.decimal(p.x);
                            w.decimal(p.y);
                        }
                        PathVerb::QuadTo { ctrl, to } => {
                            for p in [ctrl, to] {
                                w.decimal(p.x);
                                w.decimal(p.y);
                            }
                        }
                        PathVerb::CubicTo { c1, c2, to } => {
                            for p in [c1, c2, to] {
                                w.decimal(p.x);
                                w.decimal(p.y);
                            }
                        }
                        PathVerb::Close => {}
                    }
                }
                w.bool(*closed);
                hash_paint(&mut w, paint);
            }
            Command::Sprite {
                asset,
                dst,
                src,
                fit,
                tint,
            } => {
                // Owner and name separately, each length-prefixed: `a/bc` and
                // `ab/c` are two different assets and must not concatenate to
                // one stream.
                w.text(&asset.owner);
                w.text(&asset.name);
                hash_logical_rect(&mut w, *dst);
                match src {
                    Some(rect) => {
                        w.bool(true);
                        hash_logical_rect(&mut w, *rect);
                    }
                    None => w.bool(false),
                }
                w.text(fit.as_str());
                hash_color(&mut w, tint.as_ref());
            }
        }
    }
    truncate64(&blake3::hash(&w.finish()))
}

/// A canvas-local rect, four canonical decimals, unrounded.
fn hash_logical_rect(w: &mut Canonical, rect: crate::geom::Rect) {
    for v in [rect.x, rect.y, rect.w, rect.h] {
        w.decimal(v);
    }
}

/// One command's fill and stroke.
fn hash_paint(w: &mut Canonical, paint: &Paint) {
    hash_color(w, paint.fill.as_ref());
    match &paint.stroke {
        Some(Stroke { width, color }) => {
            w.bool(true);
            let (kind, value) = match width {
                Width::Logical(v) => ("logical", v),
                Width::Device(v) => ("device", v),
            };
            w.text(kind);
            w.decimal(*value);
            hash_color(w, Some(color));
        }
        None => w.bool(false),
    }
}

/// One optional colour, tagged by kind name rather than by discriminant.
fn hash_color(w: &mut Canonical, color: Option<&ColorRef>) {
    match color {
        Some(ColorRef::Token(name)) => {
            w.bool(true);
            w.text("token");
            w.text(name);
        }
        Some(ColorRef::Rgba(channels)) => {
            w.bool(true);
            w.text("rgba");
            w.bytes(channels);
        }
        None => w.bool(false),
    }
}

/// One placement's own byte stream — the leaf input to [`leaf_hash`].
///
/// Every field is length-prefixed, so no value can impersonate a field
/// boundary. A node id contains `/` and a label can contain anything at all;
/// a separator-delimited form would let one label forge a whole placement.
///
/// This is byte-for-byte what the flat `v3` digest wrote per placement into
/// its one shared stream — the field list, the ordering, the length
/// prefixes, the device rounding, and the shortest-round-trip decimals are
/// unchanged. Only the framing moved: each placement now hashes alone, under
/// its own [`NODE_DOMAIN`] prefix, instead of appending to a stream shared
/// with every other placement in the frame.
fn leaf_bytes(scale: Scale, p: &Placement) -> Vec<u8> {
    let mut w = Canonical::new();
    w.bytes(NODE_DOMAIN);

    // Destructured with no rest pattern, on purpose: a new field on
    // `Placement` or on `PaintState` stops compiling here until someone
    // decides whether it belongs in the frame's identity. The two fields
    // held out are named rather than swept up by `..`, so holding them out
    // stays a decision rather than an oversight — see
    // `contracts/frame-identity.md`, "Not covered".
    let Placement {
        id,
        kind,
        rect,
        z,
        clip,
        opacity,
        paint:
            PaintState {
                content_hash,
                truncated,
                overflowed,
                token_revision,
                paint_hash,
            },
        // Destructured with no rest pattern for the same reason as the two
        // structs above. `focused` is the one member that decides a picture:
        // `gorgon-petra-egui` paints a focus ring from it, so two frames that
        // differ only in which node is focused are two different pictures.
        // The rest is accessibility payload no shipped painter reads, and the
        // semantic tree carries its own `frame_seq` binding
        // (`contracts/semantic-tree.md`). A renderer that styles from
        // `disabled` or `selected` makes one of those a defect, and the fix
        // is the shape of this one: hash it and bump `DOMAIN`.
        semantics:
            PlacementSemantics {
                focused,
                hovered,
                active,
                captured,
                read_only,
                skeleton,
                role: _,
                label: _,
                value: _,
                disabled: _,
                selected: _,
                expanded: _,
                stale: _,
                // Where a row sits in its hierarchy is accessibility
                // payload, the same class as `expanded`: no painter reads
                // it. A flat `tree_rows` row paints its depth through its
                // own `lead` spacer, which the rects and the hash already
                // see, so two frames with one picture and different
                // `level` numbers are the same frame.
                level: _,
                pos_in_set: _,
                set_size: _,
                ambient: _,
                actions: _,
                total_count: _,
                row_source: _,
                first_row: _,
                cross_axis: _,
                // These two decide what the focus indicator looks like
                // and which rect it is drawn on. Both are held out the way
                // `role` is: `role` decided the same figure before either
                // field existed and was never hashed either, so the hole is
                // unchanged and `DOMAIN` does not move. Closing it means
                // hashing them and bumping `DOMAIN`, which is a contract
                // change owed separately
                // (`contracts/frame-identity.md`, "Not covered").
                focus_figure: _,
                focus_shown_on: _,
                focus_run: _,
                focus_quiet_on_press: _,
                owns_its_text: _,
                // The digest question, answered explicitly rather than by
                // accident (`contracts/frame-identity.md`, "The rest of the
                // semantic payload"). `behaviour` says what an *event* on
                // this node means and when it fires; it has no painter that
                // reads it and it changes no rect, no clip, no token
                // binding and no glyph. Two frames whose only difference is
                // which `Intent`/`Phase` a node declares are the SAME
                // PICTURE, so it is held out on the same terms as `role`:
                // a future router that somehow painted from it would make
                // this a defect, and the fix is the shape of this one —
                // hash it and bump `DOMAIN`.
                //
                // `raw_claim` gets the identical analysis: it decides
                // whether a *keyboard event* skips the binding table, which
                // is a routing-time fact with no rect, no clip and no ink
                // of its own. It is held out for the same reason and by the
                // same argument, not merely because it arrived alongside
                // `behaviour`.
                behaviour: _,
                raw_claim: _,
                // Spec 010 FR-009's field on the tree, the same analysis
                // again: which keystrokes a resolver's trie will match
                // against this node is a routing-time fact, not a paint
                // one. Two frames whose only difference is which
                // `Binding`s a node carries — a plugin's fiber unloaded and
                // retracted its bindings, say, with every rect, clip, token
                // binding and glyph left exactly as they were — are the
                // SAME PICTURE, so `bindings` is held out on the same terms
                // as `behaviour` and `raw_claim`: a future reader that
                // somehow painted from it would make this a defect, and the
                // fix is the shape of this one — hash it and bump `DOMAIN`.
                bindings: _,
                // Engagement reveal's routing half. Concealment reaches the
                // picture through `opacity`, which it drives to zero and
                // which is hashed above; this flag only says hit testing
                // passes through the node. Same argument as `behaviour`.
                concealed: _,
                // Where a link run's words landed, relative to the rect. The
                // rect is hashed, and the words, the style and the width
                // that decide the lines are hashed on the text's own
                // placement, so these follow from the stream; they decide
                // what the pointer hits and paint nothing.
                fragments: _,
            },
        // Rewritable, not merely redundant: a subtree a reuse pass copies
        // from the previous frame is rebased onto its new position, and
        // `parent` is the field that rebasing rewrites
        // (`.agents/notes/implemented/architecture/2026-08-22-petra-incremental-frames.md`,
        // "Placements copy; `parent` rebases"). It was already excluded from
        // the digest before that was true — redundant with `id`, which is
        // the full key path — and it stays excluded now that it is also
        // load-bearing for a different reason: hashing it would make a
        // legitimately-copied subtree's leaf hash change for no picture
        // reason at all.
        parent: _,
    } = p;

    w.text(id);
    w.text(kind.as_str());
    let rect = round_rect(*rect, scale);
    w.i32(rect.x);
    w.i32(rect.y);
    w.i32(rect.w);
    w.i32(rect.h);
    w.i32(*z);
    let clip = round_rect(*clip, scale);
    w.i32(clip.x);
    w.i32(clip.y);
    w.i32(clip.w);
    w.i32(clip.h);
    w.decimal(*opacity);
    w.u64(*content_hash);
    w.bool(*truncated);
    w.bool(*overflowed);
    w.u64(*token_revision);
    w.u64(*paint_hash);
    w.bool(*focused);
    // Appended after `focused`, in exactly this order
    // (`contracts/interaction-state.md` §3). Order is part of the
    // serialization: swapping two of these produces a different digest for the
    // same frame, which is why the contract fixes it rather than leaving it to
    // whatever order the struct happens to declare.
    w.bool(*hovered);
    w.bool(*active);
    w.bool(*captured);
    w.bool(*read_only);
    w.bool(*skeleton);
    w.finish()
}

/// One placement's leaf hash: `blake3(NODE_DOMAIN || leaf_bytes(scale, p))`.
///
/// A function of that one placement alone — never of where it sits in the
/// tree or what its siblings are. [`combine_subtree_hash`] is what folds
/// position and shape in on top.
#[must_use]
pub fn leaf_hash(scale: Scale, p: &Placement) -> [u8; 32] {
    *blake3::hash(&leaf_bytes(scale, p)).as_bytes()
}

/// Combine one node's leaf hash with its children's subtree hashes into that
/// node's own subtree hash.
///
/// `children` is direct children only, each already reduced to its own
/// subtree hash by a prior call to this same function, in left-to-right
/// (tree pre-order) order — a swap of two children's order is a different
/// tree and must produce a different hash.
///
/// This is the ONE place the Merkle combination rule is defined. [`digest`]
/// calls it for every subtree in a full walk; [`crate::frame::petrify_with_memo`]'s
/// incremental placement path calls it again for exactly the subtrees that
/// changed, and reuses everything else's hash as already computed. Two
/// definitions of "how a node combines with its children" is how the two
/// paths would quietly stop agreeing; there being only one function makes
/// that impossible.
#[must_use]
pub fn combine_subtree_hash(leaf: [u8; 32], children: &[[u8; 32]]) -> [u8; 32] {
    let mut w = Canonical::new();
    w.bytes(SUBTREE_DOMAIN);
    w.bytes(&leaf);
    w.u64(children.len() as u64);
    for child in children {
        w.bytes(child);
    }
    *blake3::hash(&w.finish()).as_bytes()
}

/// The subtree hash a frame with zero placements digests against.
///
/// There is no leaf to combine, but the digest must still be a deterministic
/// function of the (empty) input: this is [`combine_subtree_hash`]'s rule
/// applied to "no leaf, no children" — [`SUBTREE_DOMAIN`] and a child count
/// of zero, nothing else — rather than a special-cased constant unrelated to
/// the rule every other subtree hash follows.
#[must_use]
pub fn empty_root_hash() -> [u8; 32] {
    let mut w = Canonical::new();
    w.bytes(SUBTREE_DOMAIN);
    w.u64(0);
    *blake3::hash(&w.finish()).as_bytes()
}

/// Every placement's subtree hash, indexed alongside `placements`.
///
/// `placements` must be in tree pre-order with `Placement::parent` set, which
/// is what every `PlacementSink` implementation guarantees
/// (`crate::frame::placement::PlacementSink`). Children are read from
/// `parent` rather than from a separately-passed `subtree_len`: the two are
/// checked against each other once, in
/// `crate::frame::placement::PlacementList::into_parts`, and this function
/// only needs one of them to walk the tree.
///
/// Processes placements from the last index to the first: `parent` always
/// names an earlier index than its child (pre-order), so by the time a node
/// is reached every one of its children has already been reduced to a hash.
///
/// # Panics
///
/// If any placement names a `parent` that is not a strictly earlier index —
/// self-referencing, pointing forward, or out of range. A well-formed
/// pre-order placement list can never do this; a placement list that does is
/// a caller bug, and the two are told apart here rather than left to surface
/// later as an out-of-bounds panic with no context.
#[must_use]
pub fn subtree_hashes(scale: Scale, placements: &[Placement]) -> Vec<[u8; 32]> {
    subtree_hashes_with(scale, placements, &[])
}

/// The same walk, but taking the hashes of subtrees carried over unchanged
/// from a previous frame instead of recomputing them.
///
/// `known[i]`, when `Some`, is the subtree hash for placement `i`, already
/// computed by the frame this subtree came from. The walk then skips both the
/// leaf hash and the fold for that whole subtree, which is what makes the
/// digest cost scale with the change rather than with the tree.
///
/// `known` may be shorter than `placements`, or empty: a missing entry means
/// "not known", so a full walk passes `&[]`.
///
/// # Correctness
/// A known hash is trusted, not checked, and that is the point — checking it
/// would mean recomputing it. It is only ever `Some` for a subtree that
/// [`crate::frame::placement::PlacementSink::reuse_subtree`] copied
/// wholesale, and the copy is byte-identical in every hashed field, so the
/// hash it came with is the hash this walk would have produced *if the copy
/// really is byte-identical*.
///
/// Behind `debug_assertions`,
/// [`crate::layout::reuse::ReuseState::verify_declaration`] is what checks
/// that claim rather than assuming it — but only the half of it that `Arc`
/// identity can see: a node the host rebuilt without declaring the change.
/// It cannot see a `collection` whose rows changed behind an unchanged tree;
/// that half is the host obligation this crate's incremental-frames note
/// states directly, not something checkable by walking `Arc`s.
///
/// # Panics
///
/// Delegates to [`try_subtree_hashes_with`] and panics on its error, with the
/// same message [`MalformedParentChain`] displays. See that function's
/// `# Errors` section for exactly when.
#[must_use]
pub fn subtree_hashes_with(
    scale: Scale,
    placements: &[Placement],
    known: &[Option<[u8; 32]>],
) -> Vec<[u8; 32]> {
    match try_subtree_hashes_with(scale, placements, known) {
        Ok(hashes) => hashes,
        Err(err) => panic!("{err}"),
    }
}

/// Why [`try_subtree_hashes`] or [`try_subtree_hashes_with`] refused a
/// placement list.
///
/// [`Placement`] is a public struct with public fields and no sealed
/// constructor (the same root cause tracked for `FocusTree` in finding F3),
/// so a caller assembling one outside `PlacementSink` cannot be relied on to
/// keep `parent` a strictly earlier index. [`subtree_hashes`] and
/// [`subtree_hashes_with`] keep asserting for every caller inside this
/// crate, where the invariant is a `PlacementSink` guarantee and a violation
/// is this crate's own bug; this type is what a caller that cannot make that
/// guarantee gets back instead of a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MalformedParentChain {
    /// Index of the placement whose `parent` does not name a strictly
    /// earlier index.
    pub child_index: usize,
    /// That placement's id.
    pub child_id: String,
    /// The `parent` value it named.
    pub parent_index: usize,
}

impl std::fmt::Display for MalformedParentChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "placement {} ({}) names parent {}, which must be a strictly \
             earlier index in a pre-order placement list",
            self.child_index, self.child_id, self.parent_index
        )
    }
}

impl std::error::Error for MalformedParentChain {}

/// The non-panicking half of [`subtree_hashes`].
///
/// # Errors
///
/// If any placement names a `parent` that is not a strictly earlier index —
/// self-referencing, pointing forward, or out of range.
pub fn try_subtree_hashes(
    scale: Scale,
    placements: &[Placement],
) -> Result<Vec<[u8; 32]>, MalformedParentChain> {
    try_subtree_hashes_with(scale, placements, &[])
}

/// The non-panicking half of [`subtree_hashes_with`]: the same walk, the
/// same reuse of `known` hashes, but a caller that cannot guarantee
/// `placements` is a well-formed pre-order list gets a named [`Result::Err`]
/// instead of a panic.
///
/// # Errors
///
/// If any placement names a `parent` that is not a strictly earlier index —
/// self-referencing, pointing forward, or out of range. A well-formed
/// pre-order placement list can never do this.
pub fn try_subtree_hashes_with(
    scale: Scale,
    placements: &[Placement],
    known: &[Option<[u8; 32]>],
) -> Result<Vec<[u8; 32]>, MalformedParentChain> {
    let n = placements.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (child_idx, p) in placements.iter().enumerate() {
        if let Some(parent_idx) = p.parent {
            if parent_idx >= child_idx {
                return Err(MalformedParentChain {
                    child_index: child_idx,
                    child_id: p.id.clone(),
                    parent_index: parent_idx,
                });
            }
            children[parent_idx].push(child_idx);
        }
    }
    let mut hashes = vec![[0u8; 32]; n];
    for i in (0..n).rev() {
        if let Some(known) = known.get(i).copied().flatten() {
            hashes[i] = known;
            continue;
        }
        let leaf = leaf_hash(scale, &placements[i]);
        let child_hashes: Vec<[u8; 32]> = children[i].iter().map(|&c| hashes[c]).collect();
        hashes[i] = combine_subtree_hash(leaf, &child_hashes);
    }
    Ok(hashes)
}

/// The frame's root subtree hash, given every placement's subtree hash.
///
/// The root is placement `0`: `petrify` places exactly one top-level node
/// (`crate::frame::petrify`), so every other placement is a descendant of it,
/// and it is always the first one pushed. A frame with no placements at all
/// has no index `0`, so it falls back to [`empty_root_hash`].
#[must_use]
pub fn root_hash_from(subtree_hashes: &[[u8; 32]]) -> [u8; 32] {
    subtree_hashes
        .first()
        .copied()
        .unwrap_or_else(empty_root_hash)
}

/// The frame stream: domain, viewport, then the root subtree hash.
///
/// The viewport fields are exactly what `v3`'s shared stream wrote first;
/// what follows them changed from every placement's fields, flattened, to
/// one 32-byte root hash that already summarizes the whole placement tree.
#[must_use]
pub fn frame_bytes(viewport: &Viewport, root_hash: [u8; 32]) -> Vec<u8> {
    let mut w = Canonical::new();
    w.bytes(DOMAIN);
    w.decimal(viewport.size.w);
    w.decimal(viewport.size.h);
    w.decimal(viewport.scale.factor());
    w.u64(viewport.theme_rev);
    w.text(viewport.theme_mode.as_str());
    w.bytes(&root_hash);
    w.finish()
}

/// The frame digest, given an already-computed root subtree hash.
///
/// Split out from [`digest`] so `crate::frame::petrify` can compute
/// [`subtree_hashes`] once, keep the full array for [`crate::frame::PetrifiedFrame`],
/// and derive the digest from the same root hash rather than recomputing the
/// whole Merkle tree a second time.
#[must_use]
pub fn digest_from_root(viewport: &Viewport, root_hash: [u8; 32]) -> FrameDigest {
    FrameDigest(*blake3::hash(&frame_bytes(viewport, root_hash)).as_bytes())
}

/// The digest of one petrified frame.
#[must_use]
pub fn digest(viewport: &Viewport, placements: &[Placement]) -> FrameDigest {
    let hashes = subtree_hashes(viewport.scale, placements);
    digest_from_root(viewport, root_hash_from(&hashes))
}

struct Canonical {
    buf: Vec<u8>,
}

impl Canonical {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(1024),
        }
    }

    fn bytes(&mut self, value: &[u8]) {
        self.buf
            .extend_from_slice(&(value.len() as u64).to_le_bytes());
        self.buf.extend_from_slice(value);
    }

    fn text(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }

    /// A float as its [`canonical_decimal`] text, without allocating it.
    fn decimal(&mut self, value: f32) {
        self.text(Decimal::of(value).as_str());
    }

    /// An optional string as a presence flag followed by the value.
    ///
    /// The flag is what stops `None` and `Some("")` from being the same three
    /// bytes: an image node with no source and one whose source is the empty
    /// string are different declarations, and the painter treats them
    /// differently.
    fn opt_text(&mut self, value: Option<&str>) {
        match value {
            Some(v) => {
                self.bool(true);
                self.text(v);
            }
            None => self.bool(false),
        }
    }

    /// An optional integer as a presence flag followed by the value.
    fn opt_u64(&mut self, value: Option<u64>) {
        match value {
            Some(v) => {
                self.bool(true);
                self.u64(v);
            }
            None => self.bool(false),
        }
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.bytes(&value.to_le_bytes());
    }

    fn bool(&mut self, value: bool) {
        self.bytes(&[u8::from(value)]);
    }

    fn finish(self) -> Vec<u8> {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use std::sync::Arc;

    use super::{
        Canonical, canonical_decimal, combine_subtree_hash, digest, empty_root_hash, frame_bytes,
        hash_draw_list, hash_paint_content, hash_text, leaf_hash, root_hash_from, subtree_hashes,
        try_subtree_hashes,
    };
    use crate::draw::{
        Affine, AssetRef, ColorRef, Command, Corners, DrawList, Fit, Paint, PathVerb, Stroke, Width,
    };
    use crate::frame::placement::{
        CaretPaint, PaintContent, PaintState, Placement, PlacementSemantics, TextPaint,
        TextRunPaint,
    };
    use crate::frame::viewport::Viewport;
    use crate::geom::Point;
    use crate::geom::{Rect, Scale, Size};
    use crate::input::KeyCode;
    use crate::keymap::binding::{Binding, Owner};
    use crate::keymap::chord::Chord;
    use crate::keymap::command::CommandName;
    use crate::keymap::scope::Scope;
    use crate::token::ThemeMode;
    use crate::tree::{
        Behaviour, Edge, FocusFigure, FocusShownOn, Intent, Interaction, NodeKind, Phase, Role,
        TextWrap,
    };

    fn viewport() -> Viewport {
        Viewport {
            size: Size::new(1280.0, 800.0),
            scale: Scale::ONE,
            theme_rev: 7,
            theme_mode: ThemeMode::Dark,
        }
    }

    fn placement(id: &str, rect: Rect) -> Placement {
        Placement {
            id: id.into(),
            kind: NodeKind::Text,
            rect,
            z: 0,
            clip: Rect::new(0.0, 0.0, 1280.0, 800.0),
            opacity: 1.0,
            paint: PaintState {
                content_hash: hash_text("hello"),
                truncated: false,
                overflowed: false,
                token_revision: 7,
                paint_hash: 0,
            },
            semantics: PlacementSemantics::default(),
            parent: None,
        }
    }

    /// SC-004's core claim, at unit scale: same inputs, one digest, 100 times.
    #[test]
    fn identical_inputs_give_one_digest_a_hundred_times() {
        let vp = viewport();
        let mut title = placement("/root/title", Rect::new(8.0, 8.0, 200.0, 24.0));
        title.parent = Some(0);
        let ps = vec![
            placement("/root", Rect::new(0.0, 0.0, 1280.0, 800.0)),
            title,
        ];
        let first = digest(&vp, &ps);
        for _ in 0..100 {
            assert_eq!(digest(&vp, &ps), first);
        }
        assert_eq!(first.hex().len(), 64);
        assert!(first.hex().chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn a_moved_placement_changes_the_digest() {
        let vp = viewport();
        let a = vec![placement("/root", Rect::new(0.0, 0.0, 10.0, 10.0))];
        let b = vec![placement("/root", Rect::new(1.0, 0.0, 10.0, 10.0))];
        assert_ne!(digest(&vp, &a), digest(&vp, &b));
    }

    /// The digest question, held to a test rather than left to the doc
    /// comment alone. `behaviour` and `raw_claim` decide how an *event* is
    /// interpreted, never what the frame looks like, so two placements that
    /// differ only in them are the same picture and must share one digest —
    /// even though neither field carries its `Default`, which is what would
    /// make a hollow version of this test pass for the wrong reason.
    #[test]
    fn two_frames_differing_only_in_behaviour_have_one_digest() {
        let vp = viewport();
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);

        let mut plain = placement("/root", rect);
        plain.semantics.behaviour = None;
        plain.semantics.raw_claim = false;

        let mut with_behaviour = placement("/root", rect);
        with_behaviour.semantics.behaviour = Some(Behaviour {
            intent: Intent::Activate,
            phase: Phase::OnRelease,
        });
        with_behaviour.semantics.raw_claim = true;

        let mut different_behaviour = placement("/root", rect);
        different_behaviour.semantics.behaviour = Some(Behaviour {
            intent: Intent::Adjust,
            phase: Phase::OnChange,
        });
        different_behaviour.semantics.raw_claim = false;

        let d1 = digest(&vp, &[plain.clone()]);
        let d2 = digest(&vp, &[with_behaviour]);
        let d3 = digest(&vp, &[different_behaviour]);
        assert_eq!(d1, d2, "behaviour/raw_claim must not move the digest");
        assert_eq!(
            d2, d3,
            "two different Behaviour values must not move the digest either"
        );
    }

    /// The identical claim as the test above, for `bindings` (spec 010
    /// FR-009): a binding decides how a keystroke is interpreted, never
    /// what the frame looks like, so a node gaining or losing bindings is
    /// the same picture.
    #[test]
    fn two_frames_differing_only_in_bindings_have_one_digest() {
        let vp = viewport();
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let ctrl = |c: char| Chord {
            key: KeyCode::Char(c),
            modifiers: crate::input::Modifiers {
                ctrl: true,
                ..crate::input::Modifiers::NONE
            },
        };
        let binding = Binding::new(
            vec![ctrl('j')],
            CommandName::builtin("down"),
            Scope::Global,
            Owner::Operator,
        )
        .unwrap();

        let mut none = placement("/root", rect);
        none.semantics.bindings = Vec::new();

        let mut one = placement("/root", rect);
        one.semantics.bindings = vec![binding.clone()];

        let mut different = placement("/root", rect);
        different.semantics.bindings = vec![
            binding,
            Binding::new(
                vec![ctrl('k')],
                CommandName::builtin("up"),
                Scope::Global,
                Owner::Operator,
            )
            .unwrap(),
        ];

        let d1 = digest(&vp, &[none]);
        let d2 = digest(&vp, &[one]);
        let d3 = digest(&vp, &[different]);
        assert_eq!(d1, d2, "bindings must not move the digest");
        assert_eq!(
            d2, d3,
            "a different set of bindings must not move the digest either"
        );
    }

    /// A placement with every field set to something distinguishable, so a
    /// mutation of any one of them is a real change.
    ///
    /// Built with struct literals and no `..Default::default()`: a field added
    /// to `Placement`, `PaintState`, `PlacementSemantics`, `PaintContent`, or
    /// `TextPaint` stops this fixture compiling, which is the point. A table
    /// test that silently keeps passing while a new field goes unhashed is
    /// exactly the failure this whole change is about.
    fn rich_placement() -> Placement {
        Placement {
            id: "/root/panel".into(),
            kind: NodeKind::Text,
            rect: Rect::new(4.0, 6.0, 120.0, 20.0),
            z: 3,
            clip: Rect::new(0.0, 0.0, 300.0, 200.0),
            opacity: 0.75,
            paint: PaintState {
                content_hash: hash_text("Fibers"),
                truncated: false,
                overflowed: false,
                token_revision: 7,
                paint_hash: hash_paint_content(&rich_content()),
            },
            semantics: PlacementSemantics {
                role: Some(Role::Button),
                // Non-default, held out of the stream: the pinned vectors
                // below stay unchanged with it set.
                fragments: vec![crate::geom::Rect::new(0.0, 0.0, 4.0, 4.0)],
                label: Some("Fibers".into()),
                value: Some("3".into()),
                focused: true,
                // A deliberate mix rather than five copies of one value: an
                // ordering mistake in the leaf stream is invisible when every
                // flag in the fixture agrees, and the pinned vectors below
                // are what would have to catch it.
                hovered: true,
                active: false,
                captured: true,
                // Non-default, held out of the stream: the pinned vectors
                // below stay unchanged with it set.
                concealed: true,
                read_only: false,
                skeleton: true,
                disabled: false,
                selected: false,
                // Non-default on purpose, like the flags above: a fixture
                // that only ever carries the default cannot show that these
                // two are held out of the stream.
                focus_figure: FocusFigure::Sides,
                focus_shown_on: FocusShownOn::Well,
                focus_run: true,
                focus_quiet_on_press: true,
                owns_its_text: true,
                expanded: Some(true),
                stale: false,
                // Non-default, held out of the stream like `expanded`: the
                // pinned vectors below stay unchanged with these set.
                level: Some(2),
                pos_in_set: Some(3),
                set_size: Some(9),
                ambient: false,
                actions: vec![Interaction::Click],
                total_count: Some(9),
                row_source: Some("fibers".into()),
                first_row: Some(3),
                cross_axis: None,
                // Non-default on purpose, like the flags above: the pinned
                // vectors below prove these two are held out of the leaf
                // stream by staying unchanged with these set to something
                // other than their `Default`.
                behaviour: Some(Behaviour {
                    intent: Intent::Toggle,
                    phase: Phase::OnChange,
                }),
                raw_claim: true,
                // Non-empty on purpose, like the two above: the pinned
                // vectors below prove `bindings` is held out of the leaf
                // stream too, by staying unchanged with a real binding in
                // the fixture rather than the empty `Vec` its `Default`
                // would carry.
                bindings: vec![
                    Binding::new(
                        vec![Chord {
                            key: KeyCode::Char('k'),
                            modifiers: crate::input::Modifiers {
                                ctrl: true,
                                ..crate::input::Modifiers::NONE
                            },
                        }],
                        CommandName::builtin("save"),
                        Scope::Global,
                        Owner::Operator,
                    )
                    .unwrap(),
                ],
            },
            // Used as the sole placement in every fixture below, so it is
            // its own tree's root. `Some(0)` here — a self-referencing
            // parent — used to be harmless filler when `parent` was pure
            // metadata excluded from the digest; under the Merkle framing a
            // placement's `parent` decides which other placement's subtree
            // it joins, and self-reference would corrupt that placement's
            // own children list. `None` is the value that means "not
            // anyone's child" under the new rule too, so it stays the
            // correct choice for a solitary root either way.
            parent: None,
        }
    }

    fn a_raster(cells: &[u8], ink: &str) -> std::sync::Arc<crate::tree::Raster> {
        std::sync::Arc::new(
            crate::tree::Raster::new(
                2,
                2,
                vec![crate::token::TokenName::new(ink).expect("token")],
                cells.into(),
            )
            .expect("raster"),
        )
    }

    fn rich_content() -> PaintContent {
        let mut tokens = BTreeMap::new();
        tokens.insert("background".to_owned(), "surface.raised".to_owned());
        tokens.insert("foreground".to_owned(), "text.primary".to_owned());
        PaintContent {
            text: Some(TextPaint {
                text: "Fibers".into(),
                style: Some("heading".into()),
                scale: crate::geom::Scale::ONE,
                wrap: TextWrap::Ellipsis,
                max_lines: Some(2),
                runs: Vec::new(),
                marks: Vec::new(),
            }),
            image: Some("logo.png".into()),
            custom: Some("sparkline".into()),
            // `None`: a key is written only when present, so the pinned
            // vector below predates the field and must not move with it.
            custom_key: None,
            tokens,
            caret: None,
            canvas: None,
            raster: None,
            selection: None,
            insertion: None,
            markdown: None,
        }
    }

    /// The same sentence in two inks is two pictures, and only the runs say
    /// so.
    ///
    /// Everything else in a `TextPaint` is equal across these three: the
    /// string, the style, the wrap, the cap, and the node's own `foreground`
    /// binding — which is the ink of the *uncoloured* remainder and cannot
    /// speak for a stretch inside the line. A digest blind to the runs would
    /// hand a screenshot consumer holding `(seq, digest)` an image with the
    /// wrong half of the line lit.
    ///
    /// The zero-length-run case is here because it is the one the stream's
    /// framing exists for: without the unconditional count, an empty list and
    /// a single run of length zero would write the same bytes.
    #[test]
    fn two_inks_over_one_string_are_two_paint_hashes() {
        let with = |runs: Vec<TextRunPaint>| {
            let mut content = rich_content();
            if let Some(text) = content.text.as_mut() {
                text.runs = runs;
            }
            hash_paint_content(&content)
        };
        let run = |len: usize, fg: Option<&str>| TextRunPaint {
            underline: false,
            strike: false,
            background: None,
            len,
            foreground: fg.map(ToOwned::to_owned),
            weight: None,
            italic: false,
            code: false,
        };

        let plain = with(Vec::new());
        let keyword = with(vec![run(3, Some("accent.primary")), run(3, None)]);
        let string = with(vec![run(3, Some("support.error")), run(3, None)]);
        let split = with(vec![run(2, Some("accent.primary")), run(4, None)]);
        let empty_run = with(vec![run(0, None), run(6, None)]);
        let underlined = with(vec![
            TextRunPaint {
                underline: true,
                strike: false,
                background: None,
                ..run(3, Some("accent.primary"))
            },
            run(3, None),
        ]);

        for (a, b, what) in [
            (plain, keyword, "an uncoloured line and a coloured one"),
            (keyword, string, "two different inks over the same stretch"),
            (keyword, split, "the same ink over two different stretches"),
            (plain, empty_run, "no runs and one zero-length run"),
            (
                keyword,
                underlined,
                "the same ink with and without an underline",
            ),
        ] {
            assert_ne!(a, b, "{what} hash alike");
        }
    }

    /// A run's weight and a run's band are pictures, so each moves the paint
    /// hash; a list naming neither hashes as it did before either field was
    /// in the stream. Falsify by dropping the `weight` (or `background`)
    /// block from `hash_paint_content`: the pair hashes alike.
    #[test]
    fn a_runs_weight_and_band_each_move_the_paint_hash() {
        use crate::token::TypographyWeight;
        let with = |runs: Vec<TextRunPaint>| {
            let mut content = rich_content();
            if let Some(text) = content.text.as_mut() {
                text.runs = runs;
            }
            hash_paint_content(&content)
        };
        let run = |len: usize| TextRunPaint {
            len,
            foreground: None,
            underline: false,
            strike: false,
            background: None,
            weight: None,
            italic: false,
            code: false,
        };
        let plain = with(vec![run(3), run(3)]);
        let strong = with(vec![
            TextRunPaint {
                weight: Some(TypographyWeight::Medium),
                ..run(3)
            },
            run(3),
        ]);
        let bold = with(vec![
            TextRunPaint {
                weight: Some(TypographyWeight::Bold),
                ..run(3)
            },
            run(3),
        ]);
        let banded = with(vec![
            TextRunPaint {
                background: Some("layer-selected".to_owned()),
                ..run(3)
            },
            run(3),
        ]);
        assert_ne!(plain, strong, "a strong stretch is a different picture");
        assert_ne!(strong, bold, "two weights are two pictures");
        assert_ne!(plain, banded, "a band is a different picture");
        let struck = with(vec![
            TextRunPaint {
                strike: true,
                ..run(3)
            },
            run(3),
        ]);
        assert_ne!(plain, struck, "a strike is a different picture");
    }

    /// An italic run moves the paint hash. A list where no run is italic
    /// writes no `italic` block, so it hashes as it did before the field
    /// joined the stream: the pinned digests elsewhere in this suite hold
    /// that. Falsify by dropping the `italic` block from
    /// `hash_paint_content`: the first pair hashes alike.
    #[test]
    fn an_italic_run_moves_the_paint_hash_and_nothing_else_does() {
        let with = |runs: Vec<TextRunPaint>| {
            let mut content = rich_content();
            if let Some(text) = content.text.as_mut() {
                text.runs = runs;
            }
            hash_paint_content(&content)
        };
        let run = |len: usize, italic: bool| TextRunPaint {
            len,
            foreground: None,
            underline: false,
            strike: false,
            background: None,
            weight: None,
            italic,
            code: false,
        };
        let upright = with(vec![run(3, false), run(3, false)]);
        let italic = with(vec![run(3, true), run(3, false)]);
        let other = with(vec![run(3, false), run(3, true)]);
        assert_ne!(upright, italic, "an italic stretch is a different picture");
        assert_ne!(italic, other, "which stretch is italic matters");
    }

    /// An inline-code run moves the paint hash, on the italic's terms.
    /// Falsify by dropping the `code` block from `hash_paint_content`.
    #[test]
    fn a_code_run_moves_the_paint_hash() {
        let with = |runs: Vec<TextRunPaint>| {
            let mut content = rich_content();
            if let Some(text) = content.text.as_mut() {
                text.runs = runs;
            }
            hash_paint_content(&content)
        };
        let run = |len: usize, code: bool| TextRunPaint {
            len,
            foreground: None,
            underline: false,
            strike: false,
            background: None,
            weight: None,
            italic: false,
            code,
        };
        let prose = with(vec![run(3, false), run(3, false)]);
        let code = with(vec![run(3, true), run(3, false)]);
        let other = with(vec![run(3, false), run(3, true)]);
        assert_ne!(prose, code, "a code stretch is a different picture");
        assert_ne!(code, other, "which stretch is code matters");
    }

    /// A canvas whose numbers are all distinct and none of them round, so a
    /// field that silently swapped with a neighbour would still move the hash.
    ///
    /// One of each shape command plus a `Push`/`Pop` pair, because the stream
    /// writes a different field list per command and a fixture carrying only
    /// rects would leave four of the six untested.
    fn a_draw_list() -> Arc<DrawList> {
        Arc::new(
            DrawList::new(vec![
                Command::Push {
                    transform: Some(Affine {
                        tx: 1.5,
                        ty: 2.25,
                        sx: 0.75,
                        sy: 1.125,
                    }),
                    clip: Some(Rect::new(0.5, 1.5, 30.25, 40.75)),
                    opacity: Some(0.625),
                },
                Command::Rect {
                    rect: Rect::new(2.5, 3.5, 12.25, 6.75),
                    radius: Corners::all(1.5),
                    snap: true,
                    paint: Paint::filled(ColorRef::Token("surface.raised".into())),
                },
                Command::Ellipse {
                    center: Point::new(9.25, 4.75),
                    radii: Size::new(3.5, 2.25),
                    paint: Paint {
                        fill: Some(ColorRef::Rgba([17, 34, 51, 255])),
                        stroke: Some(Stroke {
                            width: Width::Device(1.5),
                            color: ColorRef::Token("border.subtle".into()),
                        }),
                    },
                },
                Command::Path {
                    verbs: vec![
                        PathVerb::MoveTo(Point::new(0.25, 0.75)),
                        PathVerb::CubicTo {
                            c1: Point::new(4.5, 0.25),
                            c2: Point::new(8.25, 3.5),
                            to: Point::new(9.75, 7.25),
                        },
                        PathVerb::Close,
                    ],
                    closed: true,
                    paint: Paint::stroked(Stroke {
                        width: Width::Logical(2.25),
                        color: ColorRef::Token("text.primary".into()),
                    }),
                },
                Command::Sprite {
                    asset: AssetRef::host("cat.png"),
                    dst: Rect::new(1.25, 2.75, 16.5, 9.25),
                    src: Some(Rect::new(0.5, 0.25, 8.75, 4.5)),
                    fit: Fit::Contain,
                    tint: Some(ColorRef::Rgba([255, 128, 64, 200])),
                },
                Command::Pop,
            ])
            .expect("the digest fixture is inside every bound"),
        )
    }

    /// A caret with no round number in it, so a field that silently swapped
    /// with another would still move the hash.
    fn a_caret() -> CaretPaint {
        CaretPaint {
            side: Edge::Bottom,
            tip_x: 40.5,
            tip_y: 60.25,
            w: 12.0,
            h: 6.0,
        }
    }

    /// The field-mutation table: change exactly one covered field, and the
    /// digest must move.
    ///
    /// Every entry is a claim `contracts/frame-identity.md` makes. The list is
    /// kept honest from two directions: [`rich_placement`] does not compile
    /// when a field appears, and `leaf_bytes` destructures `Placement` and
    /// `PaintState` with no rest pattern, so an unhashed new field does not
    /// compile either.
    #[test]
    fn every_covered_field_moves_the_digest() {
        let vp = viewport();
        let base = rich_placement();
        let baseline = digest(&vp, std::slice::from_ref(&base));

        type Mutate = fn(&mut Placement);
        let table: &[(&str, Mutate)] = &[
            ("id", |p| p.id = "/root/other".into()),
            ("kind", |p| p.kind = NodeKind::Input),
            ("rect.x", |p| p.rect.x += 1.0),
            ("rect.y", |p| p.rect.y += 1.0),
            ("rect.w", |p| p.rect.w += 1.0),
            ("rect.h", |p| p.rect.h += 1.0),
            ("z", |p| p.z += 1),
            ("clip.x", |p| p.clip.x += 1.0),
            ("clip.y", |p| p.clip.y += 1.0),
            ("clip.w", |p| p.clip.w += 1.0),
            ("clip.h", |p| p.clip.h += 1.0),
            ("opacity", |p| p.opacity = 0.5),
            ("paint.content_hash", |p| p.paint.content_hash ^= 1),
            ("paint.truncated", |p| {
                p.paint.truncated = !p.paint.truncated;
            }),
            ("paint.overflowed", |p| {
                p.paint.overflowed = !p.paint.overflowed;
            }),
            ("paint.token_revision", |p| p.paint.token_revision += 1),
            ("paint.paint_hash", |p| p.paint.paint_hash ^= 1),
            // The one semantic flag the digest covers, and the reason `v3`
            // exists: a focus ring is painted from it, so the two states are
            // two pictures. Its neighbours in `PlacementSemantics` are the
            // other half of this claim, in
            // `the_excluded_fields_are_excluded_on_purpose`.
            ("semantics.focused", |p| {
                p.semantics.focused = !p.semantics.focused;
            }),
            // The five interaction flags `v6` added. Each one sends the same
            // slot to a different token family, so each one is a different
            // picture — the same argument `focused` makes, five more times
            // (`contracts/interaction-state.md` §3). `active` and `captured`
            // are listed separately because they are separately reachable: a
            // button pressed and dragged off is `captured` and not `active`.
            ("semantics.hovered", |p| {
                p.semantics.hovered = !p.semantics.hovered;
            }),
            ("semantics.active", |p| {
                p.semantics.active = !p.semantics.active;
            }),
            ("semantics.captured", |p| {
                p.semantics.captured = !p.semantics.captured;
            }),
            ("semantics.read_only", |p| {
                p.semantics.read_only = !p.semantics.read_only;
            }),
            ("semantics.skeleton", |p| {
                p.semantics.skeleton = !p.semantics.skeleton;
            }),
        ];

        for (field, mutate) in table {
            let mut moved = base.clone();
            mutate(&mut moved);
            assert_ne!(moved, base, "{field}: the mutation changed nothing");
            assert_ne!(
                digest(&vp, &[moved]),
                baseline,
                "{field} decides the picture and the digest cannot see it"
            );
        }
    }

    /// The other half of the table: what the digest deliberately does not
    /// cover, so holding a field out stays a recorded decision rather than an
    /// oversight nobody notices.
    ///
    /// Both entries are listed under "Not covered" in
    /// `contracts/frame-identity.md`. The semantic payload is accessibility
    /// data no shipped painter reads — every member of it *except*
    /// [`PlacementSemantics::focused`] and the five interaction flags `v6`
    /// added, which decide which token family paints and are covered — and
    /// `parent` is redundant with `id`, which is the full key path.
    #[test]
    fn the_excluded_fields_are_excluded_on_purpose() {
        let vp = viewport();
        let base = rich_placement();
        let baseline = digest(&vp, std::slice::from_ref(&base));

        let mut resemanticked = base.clone();
        resemanticked.semantics.label = Some("Something else entirely".into());
        resemanticked.semantics.disabled = true;
        resemanticked.semantics.selected = true;
        resemanticked.semantics.expanded = Some(false);
        resemanticked.semantics.stale = true;
        // The three set-position members (spec 016, T039) are accessibility
        // payload the way `expanded` is: a flat row paints its depth through
        // its own `lead` spacer, which the rects already hash.
        resemanticked.semantics.level = Some(7);
        resemanticked.semantics.pos_in_set = Some(2);
        resemanticked.semantics.set_size = Some(5);
        resemanticked.semantics.ambient = true;
        resemanticked.semantics.value = Some("41".into());
        resemanticked.semantics.actions = vec![Interaction::Scroll];
        resemanticked.semantics.total_count = Some(4);
        resemanticked.semantics.role = Some(Role::Label);
        resemanticked.semantics.focus_figure = FocusFigure::BarUnder;
        resemanticked.semantics.focus_shown_on = FocusShownOn::OnHead;
        assert_ne!(resemanticked, base);
        assert_eq!(
            digest(&vp, &[resemanticked]),
            baseline,
            "every semantic member outside `focused` and the five interaction \
             flags is accessibility payload, not paint; see \
             contracts/frame-identity.md"
        );

        // `parent` is excluded from the *leaf* stream unconditionally — this
        // is what makes rebasing a copied subtree's `parent` safe
        // (`.agents/notes/implemented/architecture/2026-08-22-petra-incremental-frames.md`,
        // "Placements copy; `parent` rebases"). It is not the same claim as
        // "any parent value leaves the frame digest unchanged": under the
        // Merkle framing a placement's `parent` says which other subtree it
        // joins, so reparenting within a multi-node tree can move which
        // subtree hash it contributes to. `leaf_hash` is where the claim
        // this test title makes actually lives.
        let mut reparented = base.clone();
        reparented.parent = Some(41);
        assert_eq!(
            leaf_hash(vp.scale, &reparented),
            leaf_hash(vp.scale, &base),
            "parent must not be able to move a placement's own leaf hash"
        );
    }

    /// The paint-payload table: change exactly one field of `PaintContent` and
    /// the hash that carries it into the digest must move.
    #[test]
    fn every_paint_content_field_moves_the_paint_hash() {
        let base = rich_content();
        let baseline = hash_paint_content(&base);

        type Mutate = fn(&mut PaintContent);
        let table: &[(&str, Mutate)] = &[
            ("text.text", |c| {
                c.text.as_mut().unwrap().text = "Fibres".into();
            }),
            ("text.style", |c| {
                c.text.as_mut().unwrap().style = Some("small".into());
            }),
            ("text.style → none", |c| {
                c.text.as_mut().unwrap().style = None;
            }),
            ("text.wrap", |c| {
                c.text.as_mut().unwrap().wrap = TextWrap::Clip;
            }),
            ("text.max_lines", |c| {
                c.text.as_mut().unwrap().max_lines = Some(3);
            }),
            ("text.max_lines → none", |c| {
                c.text.as_mut().unwrap().max_lines = None;
            }),
            ("text → none", |c| c.text = None),
            ("image", |c| c.image = Some("other.png".into())),
            ("image → none", |c| c.image = None),
            ("custom", |c| c.custom = Some("gauge".into())),
            ("custom → none", |c| c.custom = None),
            // `rich_content` carries no key (its pinned vector predates the
            // field), so the one row is the absent-to-present move.
            ("custom_key", |c| c.custom_key = Some("sparkline:2".into())),
            ("tokens: rebound value", |c| {
                c.tokens.insert("background".into(), "status.down".into());
            }),
            ("tokens: added slot", |c| {
                c.tokens.insert("border".into(), "surface.raised".into());
            }),
            ("tokens: removed slot", |c| {
                c.tokens.remove("foreground");
            }),
            ("tokens: swapped slot names", |c| {
                let bg = c.tokens.remove("background").unwrap();
                let fg = c.tokens.remove("foreground").unwrap();
                c.tokens.insert("background".into(), fg);
                c.tokens.insert("foreground".into(), bg);
            }),
            // The caret, one row per field. `rich_content` carries none, so
            // the first row is "a caret appeared at all" — which is the flip
            // case the payload version exists for, since a surface that
            // cannot hold a caret on one side may hold one on the other.
            ("caret: appeared", |c| c.caret = Some(a_caret())),
            ("caret.side", |c| {
                c.caret = Some(CaretPaint {
                    side: Edge::Top,
                    ..a_caret()
                });
            }),
            ("caret.tip_x", |c| {
                c.caret = Some(CaretPaint {
                    tip_x: 41.0,
                    ..a_caret()
                });
            }),
            ("caret.tip_y", |c| {
                c.caret = Some(CaretPaint {
                    tip_y: 61.0,
                    ..a_caret()
                });
            }),
            ("caret.w", |c| {
                c.caret = Some(CaretPaint {
                    w: 13.0,
                    ..a_caret()
                });
            }),
            ("caret.h", |c| {
                c.caret = Some(CaretPaint {
                    h: 7.0,
                    ..a_caret()
                });
            }),
            // The draw list. `rich_content` carries none, so the first row is
            // "a canvas appeared at all"; the rest move one number inside it
            // and are the claim the whole `canvas` payload exists to make —
            // that a canvas's *picture* is in the digest, not its name.
            ("canvas: appeared", |c| c.canvas = Some(a_draw_list())),
            // The raster: its presence, one cell, and one palette name each
            // move the digest, so the picture is in the frame's identity.
            ("raster: appeared", |c| {
                c.raster = Some(a_raster(&[0, 1, 1, 0], "text.primary"))
            }),
            ("raster: one cell", |c| {
                c.raster = Some(a_raster(&[0, 1, 1, 1], "text.primary"))
            }),
            ("raster: one palette name", |c| {
                c.raster = Some(a_raster(&[0, 1, 1, 0], "text.secondary"));
            }),
            ("canvas: one moved rect edge", |c| {
                c.canvas = Some(mutate_canvas(|commands| {
                    if let Command::Rect { rect, .. } = &mut commands[1] {
                        rect.x += 0.03125;
                    }
                }));
            }),
            ("canvas: one moved bezier control point", |c| {
                c.canvas = Some(mutate_canvas(|commands| {
                    if let Command::Path { verbs, .. } = &mut commands[3]
                        && let PathVerb::CubicTo { c1, .. } = &mut verbs[1]
                    {
                        c1.y += 0.03125;
                    }
                }));
            }),
            ("canvas: a rebound colour token", |c| {
                c.canvas = Some(mutate_canvas(|commands| {
                    if let Command::Rect { paint, .. } = &mut commands[1] {
                        paint.fill = Some(ColorRef::Token("status.down".into()));
                    }
                }));
            }),
            ("canvas: snap flipped", |c| {
                c.canvas = Some(mutate_canvas(|commands| {
                    if let Command::Rect { snap, .. } = &mut commands[1] {
                        *snap = false;
                    }
                }));
            }),
            ("canvas: a different asset", |c| {
                c.canvas = Some(mutate_canvas(|commands| {
                    if let Command::Sprite { asset, .. } = &mut commands[4] {
                        *asset = AssetRef::host("dog.png");
                    }
                }));
            }),
            ("canvas: one command removed", |c| {
                c.canvas = Some(mutate_canvas(|commands| {
                    commands.remove(2);
                }));
            }),
        ];

        for (field, mutate) in table {
            let mut moved = base.clone();
            mutate(&mut moved);
            assert_ne!(moved, base, "{field}: the mutation changed nothing");
            assert_ne!(
                hash_paint_content(&moved),
                baseline,
                "{field} decides the picture and the paint hash cannot see it"
            );
        }
    }

    /// [`a_draw_list`] with one edit applied, rebuilt through
    /// [`DrawList::new`] so it is still a list that passed every bound.
    fn mutate_canvas(edit: impl FnOnce(&mut Vec<Command>)) -> Arc<DrawList> {
        let mut commands = a_draw_list().commands().to_vec();
        edit(&mut commands);
        Arc::new(DrawList::new(commands).expect("the mutation stays inside every bound"))
    }

    /// The draw-list stream carries its own prefix and its own version, so a
    /// canvas's contribution can never be confused with the payload stream it
    /// rides in.
    #[test]
    fn the_draw_list_stream_is_domain_separated_and_versioned() {
        let bytes = {
            let mut w = Canonical::new();
            w.bytes(super::DRAWLIST_DOMAIN);
            w.finish()
        };
        assert_eq!(
            &bytes[..8],
            &(super::DRAWLIST_DOMAIN.len() as u64).to_le_bytes()
        );
        assert_eq!(super::DRAWLIST_DOMAIN, b"gorgon-petra-drawlist-v1");
        assert_eq!(crate::draw::VERSION, "drawlist-v1");

        // A canvas payload and the bare list it carries are two different
        // hashes: the payload stream wraps it.
        let content = PaintContent {
            canvas: Some(a_draw_list()),
            ..PaintContent::default()
        };
        assert_ne!(hash_paint_content(&content), hash_draw_list(&a_draw_list()));
    }

    /// Command boundaries cannot be forged either. Two lists whose fields
    /// concatenate to the same text must still differ.
    #[test]
    fn draw_list_field_boundaries_cannot_be_forged() {
        let sprite = |owner: &str, name: &str| {
            DrawList::new(vec![Command::Sprite {
                asset: AssetRef::new(owner, name),
                dst: Rect::new(0.0, 0.0, 1.0, 1.0),
                src: None,
                fit: Fit::Fill,
                tint: None,
            }])
            .unwrap()
        };
        assert_ne!(
            hash_draw_list(&sprite("ab", "c")),
            hash_draw_list(&sprite("a", "bc"))
        );

        // Two `Pop`s and one `Pop` differ, which is the command *count*
        // reaching the stream.
        let pops = |n: usize| {
            let mut commands = vec![
                Command::Push {
                    transform: None,
                    clip: None,
                    opacity: None,
                };
                n
            ];
            commands.extend(std::iter::repeat_n(Command::Pop, n));
            DrawList::new(commands).unwrap()
        };
        assert_ne!(hash_draw_list(&pops(1)), hash_draw_list(&pops(2)));
    }

    /// The digest does **not** device-round a canvas coordinate, and does not
    /// quantize it either (`contracts/draw-list.md` §4).
    ///
    /// This is the opposite of the rule for a placement rect, on purpose: a
    /// placement is drawn on the device grid, and a canvas's interior is
    /// tessellated at sub-pixel precision. A digest that rounded here would
    /// claim two visibly different pictures were one.
    #[test]
    fn a_sub_pixel_move_inside_a_canvas_moves_the_digest() {
        let at = |x: f32| {
            DrawList::new(vec![Command::Rect {
                rect: Rect::new(x, 0.0, 10.0, 10.0),
                radius: Corners::SQUARE,
                snap: false,
                paint: Paint::filled(ColorRef::Token("surface.base".into())),
            }])
            .unwrap()
        };
        // A tenth of a logical unit at scale 1 rounds to the same device
        // pixel, which is exactly the move
        // `a_move_below_one_device_pixel_keeps_the_digest` says a *placement*
        // may make for free.
        assert_ne!(hash_draw_list(&at(0.0)), hash_draw_list(&at(0.1)));
        // One ulp, the strongest form of the claim.
        let ulp = f32::from_bits(1.0_f32.to_bits() + 1);
        assert_ne!(hash_draw_list(&at(1.0)), hash_draw_list(&at(ulp)));
    }

    /// A node that draws nothing of its own hashes to zero, which is what a
    /// fresh `PaintState` already carries.
    ///
    /// The dispatcher attaches only non-empty payloads, so without this rule
    /// an explicitly empty payload and an absent one would be two different
    /// frames drawing the same picture.
    #[test]
    fn an_empty_payload_hashes_to_the_value_a_bare_placement_carries() {
        assert_eq!(hash_paint_content(&PaintContent::default()), 0);
        assert_eq!(PaintState::default().paint_hash, 0);
        let mut nearly_empty = PaintContent::default();
        nearly_empty.tokens.insert("border".into(), "x".into());
        assert_ne!(hash_paint_content(&nearly_empty), 0);
    }

    /// A hash of a string is not a hash of a payload that contains it: the
    /// paint stream carries its own domain prefix, so the two can never be
    /// confused for one another.
    #[test]
    fn the_paint_stream_is_domain_separated_from_a_bare_text_hash() {
        let content = PaintContent {
            text: Some(TextPaint {
                text: "Fibers".into(),
                style: None,
                scale: crate::geom::Scale::ONE,
                wrap: TextWrap::Wrap,
                max_lines: None,
                runs: Vec::new(),
                marks: Vec::new(),
            }),
            image: None,
            custom: None,
            custom_key: None,
            tokens: BTreeMap::new(),
            caret: None,
            canvas: None,
            raster: None,
            selection: None,
            insertion: None,
            markdown: None,
        };
        assert_ne!(hash_paint_content(&content), hash_text("Fibers"));
    }

    /// Length prefixes and presence flags, at the payload level. Two payloads
    /// whose fields concatenate to the same text must still differ, and an
    /// absent string must differ from an empty one.
    #[test]
    fn payload_field_boundaries_cannot_be_forged() {
        let split = |image: &str, custom: &str| PaintContent {
            text: None,
            image: Some(image.to_owned()),
            custom: Some(custom.to_owned()),
            custom_key: None,
            tokens: BTreeMap::new(),
            caret: None,
            canvas: None,
            raster: None,
            selection: None,
            insertion: None,
            markdown: None,
        };
        assert_ne!(
            hash_paint_content(&split("ab", "c")),
            hash_paint_content(&split("a", "bc"))
        );

        let absent = PaintContent {
            text: None,
            image: None,
            custom: Some("x".into()),
            custom_key: None,
            tokens: BTreeMap::new(),
            caret: None,
            canvas: None,
            raster: None,
            selection: None,
            insertion: None,
            markdown: None,
        };
        let empty = PaintContent {
            image: Some(String::new()),
            ..absent.clone()
        };
        assert_ne!(hash_paint_content(&absent), hash_paint_content(&empty));

        let mut one = BTreeMap::new();
        one.insert("ab".to_owned(), "c".to_owned());
        let mut other = BTreeMap::new();
        other.insert("a".to_owned(), "bc".to_owned());
        let with = |tokens: BTreeMap<String, String>| PaintContent {
            text: None,
            image: None,
            custom: None,
            custom_key: None,
            tokens,
            caret: None,
            canvas: None,
            raster: None,
            selection: None,
            insertion: None,
            markdown: None,
        };
        assert_ne!(
            hash_paint_content(&with(one)),
            hash_paint_content(&with(other))
        );
    }

    #[test]
    fn truncation_and_token_revision_are_digest_inputs() {
        let vp = viewport();
        let base = placement("/root", Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut truncated = base.clone();
        truncated.paint.truncated = true;
        let mut retokened = base.clone();
        retokened.paint.token_revision = 8;
        assert_ne!(
            digest(&vp, std::slice::from_ref(&base)),
            digest(&vp, &[truncated])
        );
        assert_ne!(digest(&vp, &[base]), digest(&vp, &[retokened]));
    }

    /// A sub-device-pixel move that rounds to the same device rect is the same
    /// picture, so it is the same digest. The digest hashes placements as the
    /// renderer will draw them.
    #[test]
    fn a_move_below_one_device_pixel_keeps_the_digest() {
        let vp = viewport();
        let a = vec![placement("/root", Rect::new(0.0, 0.0, 10.0, 10.0))];
        let b = vec![placement("/root", Rect::new(0.1, 0.0, 10.0, 10.0))];
        assert_eq!(digest(&vp, &a), digest(&vp, &b));
    }

    /// Length prefixes exist so a label or an id cannot forge a field
    /// boundary. Two different trees that concatenate to the same text must
    /// still differ.
    fn parented_pair(root_id: &str, child_id: &str) -> Vec<Placement> {
        let mut child = placement(child_id, Rect::ZERO);
        child.parent = Some(0);
        vec![placement(root_id, Rect::ZERO), child]
    }

    #[test]
    fn field_boundaries_cannot_be_forged() {
        let vp = viewport();
        let a = parented_pair("/a", "/bc");
        let b = parented_pair("/ab", "/c");
        assert_ne!(digest(&vp, &a), digest(&vp, &b));
    }

    #[test]
    fn the_viewport_is_part_of_identity() {
        let ps = vec![placement("/root", Rect::new(0.0, 0.0, 10.0, 10.0))];
        let mut other = viewport();
        other.size = Size::new(1281.0, 800.0);
        assert_ne!(digest(&viewport(), &ps), digest(&other, &ps));

        let mut light = viewport();
        light.theme_mode = ThemeMode::Light;
        assert_ne!(digest(&viewport(), &ps), digest(&light, &ps));

        let mut scaled = viewport();
        scaled.scale = Scale::new(1.25).unwrap();
        assert_ne!(digest(&viewport(), &ps), digest(&scaled, &ps));
    }

    #[test]
    fn canonical_decimals_are_shortest_round_trip_and_sign_free_at_zero() {
        assert_eq!(canonical_decimal(0.0), "0");
        assert_eq!(canonical_decimal(-0.0), "0");
        assert_eq!(canonical_decimal(f32::NAN), "0");
        assert_eq!(canonical_decimal(f32::INFINITY), "0");
        assert_eq!(canonical_decimal(0.1), "0.1");
        assert_eq!(canonical_decimal(1.25), "1.25");
        assert_eq!(canonical_decimal(-3.5), "-3.5");
        for v in [0.1_f32, 1.0 / 3.0, 1e-7, 12345.678] {
            assert_eq!(canonical_decimal(v).parse::<f32>().unwrap(), v);
        }
    }

    /// The stack formatter prints exactly what `Display` prints, so moving
    /// the digest onto it moved no digest. Swept over integral values either
    /// side of the 2^24 exact-integer edge, fractions, subnormals and the
    /// extremes, at both signs.
    #[test]
    fn the_stack_decimal_is_the_display_decimal() {
        let mut values = vec![
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            f32::MAX,
            16_777_215.0,
            16_777_216.0,
            16_777_218.0,
            1e-45,
            0.5,
            1.0,
            10.0,
            1e7,
            1e20,
        ];
        let mut bits: u32 = 0x9E37_79B9;
        for _ in 0..20_000 {
            bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            values.push(f32::from_bits(bits));
        }
        values.extend((-2000..2000).map(|i| i as f32 * 0.25));
        for v in values {
            for v in [v, -v] {
                let want = if !v.is_finite() || v == 0.0 {
                    "0".to_owned()
                } else {
                    format!("{v}")
                };
                assert_eq!(canonical_decimal(v), want, "bits {:#010x}", v.to_bits());
            }
        }
    }

    #[test]
    fn text_hashes_are_stable_and_distinguish_content() {
        assert_eq!(hash_text("fiber"), hash_text("fiber"));
        assert_ne!(hash_text("fiber"), hash_text("fibre"));
        assert_eq!(hash_text(""), hash_text(""));
    }

    #[test]
    fn the_canonical_stream_starts_with_its_domain() {
        let bytes = frame_bytes(&viewport(), empty_root_hash());
        assert_eq!(&bytes[..8], &(super::DOMAIN.len() as u64).to_le_bytes());
        assert_eq!(&bytes[8..8 + super::DOMAIN.len()], super::DOMAIN);
    }

    /// Golden vectors: one frame, one hex string, pinned.
    ///
    /// This is what makes the claim in [`super::DOMAIN`]'s doc — "the version
    /// bump that a serialization change requires cannot be forgotten quietly"
    /// — true rather than aspirational. The compile-time destructuring catches
    /// a new *field*; nothing catches a reordered one, a renamed wrap policy,
    /// or a changed length-prefix width. This does.
    ///
    /// **If this test fails, you changed the serialization.** That is allowed.
    /// It costs three things, all of them required together: bump both domain
    /// prefixes, update `contracts/frame-identity.md`, and paste the new
    /// values below. It is not allowed to be the cheap edit.
    ///
    /// These are also the reference vectors for a second implementation. A
    /// wasm or non-Rust consumer that reproduces `contracts/frame-identity.md`
    /// correctly reproduces exactly these strings; SC-004 is that claim.
    #[test]
    fn the_canonical_stream_matches_its_pinned_vectors() {
        assert_eq!(
            super::DOMAIN,
            b"gorgon-petra-frame-v10",
            "the frame prefix moved without the vectors below moving with it"
        );
        assert_eq!(super::PAINT_DOMAIN, b"gorgon-petra-paint-v6");
        assert_eq!(super::DRAWLIST_DOMAIN, b"gorgon-petra-drawlist-v1");
        assert_eq!(super::NODE_DOMAIN, b"gorgon-petra-node-v1");
        assert_eq!(super::SUBTREE_DOMAIN, b"gorgon-petra-subtree-v1");

        // Moved by v10: `PaintContent::selection` joins the payload stream,
        // and the absent case writes a `false` byte, so every payload's hash
        // moves whether or not anything is selected in it.
        assert_eq!(
            hash_paint_content(&rich_content()),
            0x9697_637e_c258_3177,
            "the paint payload stream changed; see this test's doc comment"
        );

        let vp = viewport();
        assert_eq!(
            digest(&vp, &[]).hex(),
            "986676619cdd163c7fddc50d2947ce5e5d4d861bab3dc0ee08e30cddf69184da",
            "the empty-frame stream changed; see this test's doc comment"
        );
        assert_eq!(
            digest(&vp, &[rich_placement()]).hex(),
            "b0f21c1c5483182612b2d0a705c66ebe0305127e434dac7b6ffb63f7b1ed4072",
            "the placement stream changed; see this test's doc comment"
        );
    }

    /// The strengthening the Merkle framing buys over the flat `v3` form,
    /// proved rather than asserted.
    ///
    /// The flat digest hashed `placements.len()` followed by every
    /// placement's fields in pre-order — a flattening of the tree that
    /// dropped `parent` entirely. Two trees with the same fields in the same
    /// pre-order sequence but different parent structure therefore shared
    /// one flat digest. This reconstructs that old rule exactly (length
    /// prefix, then each placement's fields, with no reference to `parent`
    /// at all — literally the body `leaf_bytes` had before this change,
    /// minus its own domain separation, run once over the whole list) and
    /// shows two structurally different trees collide under it while the
    /// real Merkle [`digest`] tells them apart.
    ///
    /// Whether the *real* containers in this crate can ever produce two
    /// placement lists with identical fields in identical pre-order but
    /// different `parent` values is a separate question — nothing in
    /// `layout/` was found able to (see this module's doc comment on
    /// [`super::DOMAIN`]) — but the flat rule's blindness to shape is a
    /// property of the rule itself, demonstrable without needing a real
    /// container to produce the input.
    #[test]
    fn the_merkle_form_is_at_least_as_strict_as_the_flat_form_would_have_been() {
        fn flat_v3_style_digest(placements: &[Placement]) -> [u8; 32] {
            let mut w = Canonical::new();
            w.bytes(b"scratch-flat-v3-reconstruction");
            w.u64(placements.len() as u64);
            for p in placements {
                // The same field list `leaf_bytes` still writes, minus its
                // own domain prefix — this is a reconstruction of the old
                // rule, not a live one anything ships.
                w.text(&p.id);
                w.text(p.kind.as_str());
                w.i32(p.rect.x as i32);
                w.i32(p.rect.y as i32);
                w.i32(p.z);
                w.bool(p.semantics.focused);
            }
            *blake3::hash(&w.finish()).as_bytes()
        }

        let leaf = |id: &str, parent: Option<usize>| Placement {
            id: id.into(),
            kind: NodeKind::Text,
            rect: Rect::ZERO,
            z: 0,
            clip: Rect::ZERO,
            opacity: 1.0,
            paint: PaintState::default(),
            semantics: PlacementSemantics::default(),
            parent,
        };

        // Tree A: /root has two children, /a and /b, each a leaf.
        // Tree B: /root has one child /a, which itself has one child /b.
        // Same three ids, same fields, same pre-order sequence — only the
        // parent structure differs.
        let flat = |id: &str| leaf(id, None); // parent excluded from flat_v3_style_digest's stream anyway
        let wide = vec![
            Placement {
                parent: None,
                ..flat("/root")
            },
            Placement {
                parent: Some(0),
                ..flat("/root/a")
            },
            Placement {
                parent: Some(0),
                ..flat("/root/b")
            },
        ];
        let deep = vec![
            Placement {
                parent: None,
                ..flat("/root")
            },
            Placement {
                parent: Some(0),
                ..flat("/root/a")
            },
            Placement {
                parent: Some(1),
                ..flat("/root/b")
            },
        ];

        assert_eq!(
            flat_v3_style_digest(&wide),
            flat_v3_style_digest(&deep),
            "the flat rule ignores parent entirely, so same fields in the same \
             pre-order sequence must collide regardless of shape"
        );

        let vp = viewport();
        assert_ne!(
            digest(&vp, &wide),
            digest(&vp, &deep),
            "the Merkle digest hashes the shape and must tell these two trees apart"
        );
    }

    /// The one function that combines a node with its children is used for
    /// the full walk and is exposed for the incremental path — this pins
    /// that it behaves as the contract describes: order-sensitive, and
    /// sensitive to how many children there are even when their hashes
    /// coincidentally repeat.
    #[test]
    fn combine_subtree_hash_is_order_and_count_sensitive() {
        let leaf = [7u8; 32];
        let a = [1u8; 32];
        let b = [2u8; 32];

        assert_ne!(
            combine_subtree_hash(leaf, &[a, b]),
            combine_subtree_hash(leaf, &[b, a]),
            "two children in a different order is a different tree"
        );
        assert_ne!(
            combine_subtree_hash(leaf, &[a]),
            combine_subtree_hash(leaf, &[a, a]),
            "repeating the same child hash is still a different child count"
        );
        assert_ne!(
            combine_subtree_hash(leaf, &[]),
            combine_subtree_hash(leaf, &[a]),
            "no children and one child must differ even when nothing else does"
        );
    }

    /// A frame with no placements still digests deterministically, and that
    /// digest is distinct from every populated frame this module builds —
    /// nothing collapses "nothing was placed" onto "something was placed".
    #[test]
    fn an_empty_frame_digests_deterministically_and_distinctly() {
        let vp = viewport();
        let first = digest(&vp, &[]);
        for _ in 0..10 {
            assert_eq!(digest(&vp, &[]), first);
        }
        let populated = digest(&vp, &[rich_placement()]);
        assert_ne!(first, populated);

        assert_eq!(
            root_hash_from(&subtree_hashes(vp.scale, &[])),
            empty_root_hash(),
            "root_hash_from must fall back to empty_root_hash with no placements"
        );
    }

    /// The per-placement hash array [`subtree_hashes`] exposes is what a
    /// reused subtree hands back to its parent
    /// (`crate::frame::petrify_with_memo`'s incremental path). Pinned here at
    /// unit scale: the root's own
    /// entry is the frame's root hash, a leaf with no children combines with
    /// an empty child list, and the count matches the placement count.
    #[test]
    fn subtree_hashes_root_entry_is_the_frame_root_hash() {
        let vp = viewport();
        let mut child = placement("/root/a", Rect::ZERO);
        child.parent = Some(0);
        let placements = vec![placement("/root", Rect::ZERO), child];

        let hashes = subtree_hashes(vp.scale, &placements);
        assert_eq!(hashes.len(), 2);
        assert_eq!(root_hash_from(&hashes), hashes[0]);

        // The leaf's own subtree hash is its leaf hash combined with no
        // children — it has none.
        assert_eq!(
            hashes[1],
            combine_subtree_hash(leaf_hash(vp.scale, &placements[1]), &[])
        );
        // The root's subtree hash folds in the child's subtree hash.
        assert_eq!(
            hashes[0],
            combine_subtree_hash(leaf_hash(vp.scale, &placements[0]), &[hashes[1]])
        );
    }

    /// F5: `subtree_hashes` panics on a malformed parent chain (`Placement`
    /// has no sealed constructor, so a caller can build one); a caller that
    /// cannot guarantee pre-order needs a path that does not panic.
    #[test]
    fn subtree_hashes_panics_on_a_malformed_parent_chain() {
        let vp = viewport();
        let mut child = placement("/root/a", Rect::ZERO);
        // Points at itself: never a strictly earlier index.
        child.parent = Some(0);
        let placements = vec![child];
        let result = std::panic::catch_unwind(|| subtree_hashes(vp.scale, &placements));
        assert!(
            result.is_err(),
            "a self-referencing parent must panic, not silently hash wrong"
        );
    }

    /// The non-panicking counterpart: the same malformed chain refused by
    /// name instead of by panic.
    #[test]
    fn try_subtree_hashes_refuses_the_same_chain_without_panicking() {
        let vp = viewport();
        let mut child = placement("/root/a", Rect::ZERO);
        child.parent = Some(0);
        let placements = vec![child];

        let err = try_subtree_hashes(vp.scale, &placements)
            .expect_err("a self-referencing parent must be refused");
        assert_eq!(err.child_index, 0);
        assert_eq!(err.child_id, "/root/a");
        assert_eq!(err.parent_index, 0);
        assert_eq!(
            err.to_string(),
            "placement 0 (/root/a) names parent 0, which must be a strictly \
             earlier index in a pre-order placement list"
        );
    }

    /// A well-formed chain succeeds through the non-panicking path too, and
    /// agrees with the panicking one byte-for-byte.
    #[test]
    fn try_subtree_hashes_agrees_with_subtree_hashes_when_well_formed() {
        let vp = viewport();
        let mut child = placement("/root/a", Rect::ZERO);
        child.parent = Some(0);
        let placements = vec![placement("/root", Rect::ZERO), child];

        let via_panicking = subtree_hashes(vp.scale, &placements);
        let via_result =
            try_subtree_hashes(vp.scale, &placements).expect("a well-formed chain must succeed");
        assert_eq!(via_panicking, via_result);
    }

    /// A field's caret bar is a picture: two offsets are two digests, and a
    /// payload carrying only a bar is not the empty payload. A payload with
    /// no bar hashes exactly as it did before the field existed, which the
    /// pinned vectors above hold for every other payload.
    #[test]
    fn a_caret_bar_moves_the_paint_hash_and_only_when_present() {
        let bare = rich_content();
        let at = |offset| PaintContent {
            insertion: Some(offset),
            ..rich_content()
        };
        assert_ne!(hash_paint_content(&bare), hash_paint_content(&at(0)));
        assert_ne!(hash_paint_content(&at(1)), hash_paint_content(&at(2)));
        let only_a_bar = PaintContent {
            insertion: Some(0),
            ..PaintContent::default()
        };
        assert!(!only_a_bar.is_empty());
        assert_ne!(hash_paint_content(&only_a_bar), 0);
    }
}
