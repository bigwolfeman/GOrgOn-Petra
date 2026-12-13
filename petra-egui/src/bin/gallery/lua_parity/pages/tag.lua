-- Lua source for inventory row "Tag" (spec 013 T009).
--
-- Ported by hand from `page/tag.rs`'s `Tag::body()`, at the page's default
-- state (`tag_sel = false`): the four uncoloured forms, then `colour_grid()`,
-- every `TagColor` on the read-only, dismissible and operational forms, one
-- colour to a row, each tag worded with its colour's name.
local COLOURS = {
  { "Red", "red", "Red" },
  { "Magenta", "magenta", "Magenta" },
  { "Purple", "purple", "Purple" },
  { "Blue", "blue", "Blue" },
  { "Cyan", "cyan", "Cyan" },
  { "Teal", "teal", "Teal" },
  { "Green", "green", "Green" },
  { "Gray", "gray", "Gray" },
  { "CoolGray", "cool-gray", "Cool gray" },
  { "WarmGray", "warm-gray", "Warm gray" },
  { "HighContrast", "high-contrast", "High contrast" },
  { "Outline", "outline", "Outline" },
}
local FORMS = {
  { "ReadOnly", "read-only" },
  { "Dismissible", "dismissible" },
  { "Operational", "operational" },
}

local cells = {}
for _, colour in ipairs(COLOURS) do
  for _, form in ipairs(FORMS) do
    cells[#cells + 1] = ui.tag_colored({
      key = "colour-" .. colour[1] .. "-" .. form[1],
      label = colour[3],
      color = colour[2],
      size = "md",
      form = form[2],
    })
  end
end

return common.filled_body("tag-sections", "spacing-07", {
  ui.section({
    key = "tags",
    label = "Tags",
    children = {
      common.body("tag-row", "spacing.md", {
        ui.tag({ key = "tag-ro", label = "Read only" }),
        ui.dismissible_tag({ key = "tag-x", label = "Filter" }),
        ui.selectable_tag({ key = "tag-sel-off", label = "Unselected", selected = false }),
        ui.selectable_tag({ key = "tag-sel-on", label = "Selected", selected = true }),
        ui.selectable_tag({ key = "tag-sel", label = "Selectable", selected = false }),
        ui.tag_operational({ key = "tag-op", label = "Filters" }),
      }),
    },
  }),
  ui.section({
    key = "colour",
    label = "Colours",
    children = {
      ui.node.grid({
        key = "colours",
        columns = { ui.track.fit_content(), ui.track.fit_content(), ui.track.fit_content() },
        column_gap = "spacing-05",
        row_gap = "spacing-03",
        align = "start",
        children = cells,
      }),
    },
  }),
})
