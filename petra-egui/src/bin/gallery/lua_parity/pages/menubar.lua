-- Lua source for inventory row "Menubar" (spec 013 T009).
--
-- Ported by hand from `page/menubar.rs`'s `Menubar::body()`, at the page's
-- default state (`open = None`, `flyout = false`): every menu shut. The bar
-- docks to the window's top edge, so an open menu hangs from the window,
-- over the index, where no card can hold it
-- (`.agents/notes/implemented/architecture/2026-12-13-overlays-shown-at-rest-reserve-their-room.md`).
-- File, Edit and View are closed slots: each is a bare `menu_item` keyed by
-- its own constant (`mb-file`, `mb-edit`, `mb-view`), returned directly by
-- `Menubar::slot` with no menu mounted beside it.

return ui.section({
  key = "bar",
  label = "Top edge",
  children = {
    common.body("mb-body", "spacing.md", {
      common.wrapped(
        "mb-note",
        "File, Edit and View dock to the top of the window. Menus list icons and "
          .. "Ctrl+ shortcuts. Hover File \xe2\x86\x92 Open Recent to fold it out to the right."
      ),
      ui.menubar_top({
        key = "menubar",
        label = "Application",
        children = {
          ui.menu_item({ key = "mb-file", label = "File" }),
          ui.menu_item({ key = "mb-edit", label = "Edit" }),
          ui.menu_item({ key = "mb-view", label = "View" }),
        },
      }),
    }),
  },
})
