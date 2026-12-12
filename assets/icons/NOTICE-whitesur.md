# WhiteSur icons

The icons in `WhiteSur-filemanager-icons/` are a curated subset of the WhiteSur icon theme by
Vince Liuice, <https://github.com/vinceliuice/WhiteSur-icon-theme>, licensed under the GNU
General Public License v3.0. The upstream `COPYING` and `AUTHORS` files (taken from upstream
commit `73d8040da51a9ed74e47c7366e7e9ff437601a5c`, 2026-09-10) sit next to the icons.

- Selection: the subset was prepared by the project owner (B4E5Y9S3) for this project: only the
  icons a Finder-style file manager needs (places, actions, mimes, devices, emblems, status),
  with alias names resolved to real files. See the `README.md` inside the folder.
- Modified: pruned, and `index.theme` lists only the directories that remain. The theme is
  registered under its own folder name (`WhiteSur-filemanager-icons`) so it cannot be confused
  with a full WhiteSur theme installed on the system.
- Further pruned by this project: the fixed-size (16, 22, 24, 32 px) variants of the places, mimes
  and devices icons were removed. WhiteSur draws those small sizes as outlines, and GTK prefers
  a fixed size that matches the request over a scalable one, so keeping them made folders and file
  types show as outlines in the columns instead of the colored Finder-style icons. The scalable
  (colored) and symbolic (monochrome) versions remain. The sidebar uses the symbolic names.
- Missing names fall back to the system theme (`Inherits=hicolor,breeze`). The theme has no
  `folder-pictures` (use `folder-images`) and no link emblem (the app uses `external-link-symbolic`).

This directory is not covered by the project's own copyright notices.
