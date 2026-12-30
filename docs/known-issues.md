# Known issues

What is rough, missing or not yet tried, as of 0.4.0. Every entry says where it came from (the step that found it) so the
reasoning can be read in [`steps/`](steps/). Nothing here loses or damages files.

## Limitations

| What happens | Why | Workaround | Step |
|---|---|---|---|
| Sorting by name is natural and case-insensitive but not locale-aware (accents sort by code point). | No locale collation is used. | None. | 0.0.1 |
| Very large folders (about 75,000 files and up) can block the window for 0.1 to 0.2 s at a time while they load. | The list is rebuilt in whole in the last steps of loading. | It loads fine; wait for it. See [performance.md](performance.md). | 0.1.0 |
| A running image decode cannot be stopped, so moving quickly over huge images keeps a worker busy until each one finishes. | The decoder has no cancel hook. | None; it never blocks the window. | 0.0.4 |
| Image previews are 256 px; on a 2x display they look soft. | Fixed preview size. | None yet. | 0.0.4 |
| Up, Down, Shift+arrows, Ctrl+A and type-ahead cannot be rebound. | They belong to the list widget. | Everything else can be, in `[keys]`. | 0.0.7 |
| Context menus have no separator lines. | GTK clipped menus that used sections. | None. | 0.0.6 |
| Only folders and files on this computer can be opened from the command line (`file://` URIs work; `sftp://` and the like do not). | Local files only in v1. | Open them from your desktop's mount. | 0.1.0 |
| The Trash needs `gvfs`, and items inside a trashed folder cannot be put back or deleted one by one. | The Trash is served by the gvfs daemon. | Install gvfs; handle the whole trashed folder. | 0.0.3 |
| Folders pinned in the sidebar whose path is not valid UTF-8 are not kept. Unknown keys in `state.toml` are dropped when it is saved. | The state file is plain TOML text. | None. | 0.0.3 |
| A crash loses the session (tabs are saved when a window closes). With several windows, the last one closed decides what comes back. | By design (D-046). | Close windows normally. | 0.0.9 |
| English only. | No translations exist yet, though every string is marked for translation. | None. | 0.0.1 |
| A second `linder` always opens a new window in the running one, never a tab. | Chosen for tiling window managers (D-047). | Use Open in New Tab or Ctrl+T. | 0.1.0 |
| Changes others make on a server do not appear by themselves. | Many protocols cannot announce them. | Open the folder again. | 0.8.0 |
| A pinned server folder only opens while the server is connected. | It is reached through the gvfs folder. | Connect first. | 0.8.0 |
| Search looks at names only, not inside files, and stops at 2000 results. | No index. | Type more of the name. | 0.9.0 |
| Quick Look does not draw SVG, TIFF or HEIC, shows only the first frame of a GIF, the first 20 pages of a PDF and the first 256 KB of a text. | Kept small. | Open the file. | 0.4.0 |
| Several files asked for by "Show in folder" from one folder: only the first is selected. | One selection per tab. | None. | 0.1.4 |
| The file picker does not show extra options a program adds, and a MIME type filter does not include subtypes. | Not built. | None. | 0.2.0 |

## Not yet tried on real hardware

These were tested in a virtual display and with automated tests, then (where noted) on the author's Arch + Hyprland setup.

| What | State |
|---|---|
| Drag and drop with other file managers | Not confirmed. |
| Orca (screen reader) | Not run. Names and the keyboard walkthrough are done; the checks are in [accessibility-checklist.md](accessibility-checklist.md). |
| High-DPI displays | Not tried. |
| USB sticks, encrypted drives, iPhones, cameras; network mounts | Internal NTFS and ext4 partitions and an Android phone work; these were not tried. |
| Pasting to and from other file managers | Linder's clipboard formats are those of Nautilus and Dolphin; round trips with them are untested. |
| Very many tabs (dozens) | Not tried. |
| A full disk during a copy | Covered by logic and tests, not run for real. |

## Won't fix in v1

- Per-folder view settings (sort, width): scrapped on purpose (D-042).
- A graphical settings window: the settings file is the interface.
