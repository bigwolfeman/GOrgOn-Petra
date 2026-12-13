-- Lua source for inventory row "Slider" (spec 013 T008/T008a proof).
--
-- Ported by hand from `page/slider.rs`'s `Slider::body()`, at the page's
-- default state (`volume = 0.4`, `draft = slider_input_text(0.4) = "40"`):
--
--   section("slide", "Slider", vec![body(
--       "slid", sp("spacing.md"),
--       vec![
--           valued(slider(VOLUME, "Volume", self.volume), self.draft.clone()),
--           heading("range-title", "Two-handle range"),
--           slider_range(RANGE, "Temperature", self.range.0, self.range.1),
--           heading("no-num-title", "Without a number input"),
--           slider_without_number_input(NO_NUMBER, "Volume", 0.4, self.tip_open(NO_NUMBER)),
--           heading("custom-title", "With custom value"),
--           slider_with_custom_value(CUSTOM, "Volume", 0.4, &["Low", "Medium", "High"],
--               self.tip_open(CUSTOM)),
--       ],
--   )])
--
-- Both value tips are shut at rest (no handle hovered or focused), so
-- `open` is left out and takes the registry's default, `false`.
--
-- The range cell is manifest row 436, the two-handle Range variant, at the
-- page's default (0.2, 0.8). `slider_range` takes normalised values: the
-- 20.0 and 80.0 this page passed until 2026-11-11 both clamped to 1.0, so
-- both handles sat at the right end of the rail.
--
-- Chosen as the first page on purpose: it never calls bare `text(`, bare
-- `button(`, or `common::wrapped`, so it proves the harness's two real load-
-- bearing paths — `common.body` (T008a's one genuine second implementation)
-- and a component reference nested inside a modifier's own params
-- (`ui.valued`'s `node` field, expanded by `registry::expand`'s recursive
-- walk before `valued` itself runs) — without also depending on a third.
--
-- `lua_parity.rs` finds this file by walking `lua_parity/pages/`, and maps
-- it to `page::slider::Slider`'s `body()` by slugging that page's
-- `Page::row()` ("Slider" -> "slider") the same way its own module file is
-- named. Adding the next page's proof is one new file here plus the
-- matching page's own `page/*.rs` if it does not exist yet — never an edit
-- to this file or to `lua_parity.rs` itself, which is what lets T009's 56
-- remaining pages be split across parallel leaves with nothing shared to
-- collide on.
return ui.section({
  key = "slide",
  label = "Slider",
  children = {
    common.body("slid", "spacing.md", {
      ui.valued("vol", {
        node = ui.slider({ key = "vol", label = "Volume", value = 0.4 }),
        value = "40",
      }),
      ui.heading({ key = "range-title", label = "Two-handle range" }),
      ui.slider_range({ key = "range", label = "Temperature", low = 0.2, high = 0.8 }),
      -- Register row 437: no number input, the value rides a tooltip.
      ui.heading({ key = "no-num-title", label = "Without a number input" }),
      ui.slider_without_number_input({ key = "no-num", label = "Volume", value = 0.4 }),
      -- Register row 438: the tip reads bucket labels.
      ui.heading({ key = "custom-title", label = "With custom value" }),
      ui.slider_with_custom_value({
        key = "custom",
        label = "Volume",
        value = 0.4,
        labels = { "Low", "Medium", "High" },
      }),
    }),
  },
})
