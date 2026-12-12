# WhiteSur File-Manager Icons (curated subset)

A lean subset of the [WhiteSur icon theme](https://github.com/vinceliuice/WhiteSur-icon-theme)
by vinceliuice, containing **only the icons a macOS-Finder-style Linux file
manager needs** — no app icons, no per-app symlink aliases, no panel/tray
cruft. License: GPL-3.0 (see `COPYING` in the upstream repo).

## What's inside

1,027 SVG icons (all vector, no raster PNGs) across 6 contexts, ~4.9 MB total:

| Context  | Count | What it's for |
|----------|-------|---------------|
| places   | 164   | Folder types (documents, download, music, pictures, videos, trash, home, desktop, network…) + their symbolic outlines |
| actions  | 335   | Toolbar & context-menu actions (back/forward/up, new folder, copy/cut/paste, delete, find, view-grid/list/column, sort, zoom, eject, refresh…) |
| mimes    | 220   | Per-filetype icons (text, pdf, office docs, images, audio, video, archives, code, executables…) |
| devices  | 125   | Drives & removable media for the sidebar / "Computer" view (HDD, USB, optical, SD, phone, camera, printer…) |
| emblems  | 64    | Small overlays (locked, favorite, sync, readonly, shared, important…) |
| status   | 119   | Status & dialog icons (warning, error, info, network, volume, battery, updates…) |

Each icon ships in the size buckets the theme declares: `16/22/24/32` (fixed),
`scalable` (full-color, large) and `symbolic` (mono outline, recolors with the
foreground color). Standard freedesktop alias names (e.g. `text-html`,
`media-image`, `inode-directory`, `application-zip`) are resolved to **real
files** so the bundle has zero symlinks and is fully portable.

## Layout

```
WhiteSur-filemanager-icons/
├── index.theme              # trimmed to only the shipped directories
├── places/{16,22,24,scalable,symbolic}/
├── actions/{16,22,24,32,symbolic}/
├── mimes/{16,22,scalable,symbolic}/
├── devices/{16,22,24,32,scalable,symbolic}/
├── emblems/{16,22,24,symbolic}/
└── status/{16,22,24,32,symbolic}/
```

## Using it

**As a system icon theme** (so GTK/Qt file managers pick it up):
```bash
mkdir -p ~/.local/share/icons
cp -r WhiteSur-filemanager-icons ~/.local/share/icons/
# then select "WhiteSur-filemanager-icons" in your appearance settings,
# or: gsettings set org.gnome.desktop.interface icon-theme "WhiteSur-filemanager-icons"
```

**Bundled inside your own app** (recommended for a Finder-style app that wants
to ship its own look): point your icon loader at this directory. With GTK:
```c
gtk_icon_theme_append_search_path(gtk_icon_theme_get_default(), "/path/to/WhiteSur-filemanager-icons");
```
With Qt:
```cpp
QIcon::setThemeSearchPaths(QStringList() << "/path/to/WhiteSur-filemanager-icons" << QIcon::themeSearchPaths());
QIcon::setThemeName("WhiteSur-filemanager-icons");
```
Then request icons by standard name, e.g. `folder`, `user-home`, `user-trash`,
`text-x-generic`, `application-pdf`, `view-list-symbolic`, `go-previous-symbolic`,
`edit-delete`, `media-eject-symbolic`, `drive-harddisk`, `emblem-favorite`.

## Notes

- The colored folder for "Pictures" is named `folder-images.svg` in the
  `scalable` bucket (upstream naming); its symbolic outline is
  `folder-pictures-symbolic.svg`. The `folder-images-symbolic →
  folder-pictures-symbolic` alias is included.
- `edit-delete` is a colored icon (in 16/22/24/32); there is no
  `edit-delete-symbolic` upstream. Use `edit-delete` or `user-trash-symbolic`
  for a mono delete glyph.
- The theme `Inherits=hicolor,breeze`, so any icon not in this subset falls
  back to the system hicolor/breeze theme at runtime.
