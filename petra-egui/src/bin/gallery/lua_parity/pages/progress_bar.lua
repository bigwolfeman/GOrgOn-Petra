-- Lua source for inventory row "Progress bar" (spec 013 T009).
--
-- Ported by hand from `page/progress_bar.rs`'s `ProgressBar::body()`, at the
-- page's default state (`now = 0.0`, `#[derive(Default)]` on an f64 field).
return common.filled_body("progress-sections", "spacing-07", {
  ui.section({
    key = "bars",
    label = "Determinate",
    children = {
      common.body("progress", "spacing.md", {
        ui.progress({ key = "prog-big", label = "Rebuild", value = 0.62 }),
        ui.progress_sm({ key = "prog-sm", label = "Upload", value = 0.25 }),
        ui.progress_with_helper({ key = "prog-help", label = "Index", value = 1.0, helper = "Complete" }),
      }),
    },
  }),
  ui.section({
    key = "busy",
    label = "Indeterminate",
    children = {
      common.body("progress-busy", "spacing.md", {
        ui.progress_indeterminate({ key = "prog-busy", label = "Scanning", value = 0 }),
        ui.progress_indeterminate_sm({ key = "prog-busy-sm", label = "Scanning", value = 0 }),
      }),
    },
  }),
})
