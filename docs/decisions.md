# Decision log (append-only)

Format: ID · title · status · decision · why. To change one, add a new entry marked
`Supersedes D-0xx`; never edit or delete old entries. Date = day decided.

## D-001 · Native GUI in Rust, GTK4 via gtk4-rs + GIO, no libadwaita · Accepted · 2026-12-09
No browser tech. Rust is the language. GTK4 has virtualized list widgets, CSS styling, and
GIO for async I/O, trash, mounts and monitoring. libadwaita is excluded because it forces a
GNOME look that fights a Finder look.

## D-002 · License GPL-3.0-or-later with SPDX headers · Accepted · 2026-12-09
WhiteSur icon theme is GPL-3.0, so the project is GPL-3. "or-later" lets it follow future
GPL versions. WhiteSur is vendored under `assets/icons/whitesur/` with its own LICENSE.

## D-003 · Wayland-first, DE-agnostic · Accepted · 2026-12-09
Developed on Arch + Hyprland. Use XDG portals and freedesktop specs. No X11-specific code.

## D-004 · Two-crate workspace: linder-core and linder-app · Accepted · 2026-12-09
Core has no widgets and no GTK. App is GTK-only. Keeps the model testable without a display.

## D-005 · GIO behind traits, never in the public API · Accepted · 2026-12-09
`backend::gio` is the only place GIO's file/I-O types (File, FileInfo, FileMonitor, Volume,
VolumeMonitor, AppInfo, gio::Error) appear. Core's public API uses its own types. The app may
still use `gio::ListStore`/`GListModel` and `gio::Application` (they ship with GTK) but never to
touch files, volumes or apps.
Goal: replacing GIO later must not touch the rest of the code. A shared contract test
suite defines what any backend must do. An in-memory fake backend exists for tests.

## D-006 · `Location` newtype with raw bytes; v1 local only · Accepted · 2026-12-09
Filenames are bytes on Linux. `Location` is opaque to the UI. v1 supports local paths,
mounted volumes and trash. Network (smb/sftp) and MTP are later and additive.

## D-007 · Async, runtime-agnostic core; no tokio in core · Accepted · 2026-12-09
Core exposes futures/streams using the `futures` crate. The app drives them on the glib main
context. Cancellation by dropping futures. The app injects a blocking-task pool.

## D-008 · Core owns sorting, filtering, hidden files, type-to-select · Accepted · 2026-12-09
Core emits ordered change events; the app mirrors them into `gio::ListStore`. Rules live in
one testable, toolkit-free place. Default: name sort, folders first, hidden files off.

## D-009 · Plain gtk4-rs; central navigation state; columns observe it · Accepted · 2026-12-09
No Relm4. The navigation state machine is implemented as a pure Rust type in core
(`navigation`) with a thin GObject wrapper in the app so widgets can observe it.
Implementation note (added while writing docs): the owner approved "one central navigation-state
object"; placing the pure logic in core is an elaboration for testability. Revisit in step 0.0.2
if it proves awkward, via a superseding entry.

## D-010 · File operations model · Accepted · 2026-12-09
Operations are command objects with progress and cancellation. Conflicts: replace / skip /
keep both, with "apply to all". Per-job errors with retry. No undo in v1; commands must
be able to describe an inverse so undo can be added later without a rewrite.

## D-011 · Settings and state storage · Accepted · 2026-12-09
TOML (`serde`) in `$XDG_CONFIG_HOME/<app-id>/`. Per-folder view state in `$XDG_STATE_HOME/<app-id>/`.
No GSettings (no schema install).

## D-012 · Preview scope and thumbnails · Accepted · 2026-12-09
Last column shows a metadata panel plus image previews in v1, through a `Preview` trait so
other types (text, PDF, media) plug in later. Thumbnails follow the freedesktop spec with the
shared cache. Decoder: `image` crate (memory-safe), behind the provider interface. Glycin may be
evaluated later (state unverified). Decoding is off the main thread, bounded, cancellable.

## D-013 · Errors and logging · Accepted · 2026-12-09
`CoreError` via `thiserror`; backends map native errors; the UI never matches `gio::Error`.
Logging via `tracing` from the first commit: stderr plus files in
`$XDG_STATE_HOME/<app-id>/logs/`; level via env var and `--debug`; spans with operation ids
around listings, previews and operations. Paths only at debug/trace.

## D-014 · Odd filenames, symlinks, special files · Accepted · 2026-12-09
Raw-bytes locations with a lossy display name. Symlinks show a badge and resolved target;
descent is refused on cycles (canonical path tracking); broken links show a warning.
FIFOs/sockets/devices are listed but never opened or read for preview.

## D-015 · Keybindings (Finder-like, Linux-adapted) · Accepted · 2026-12-09
Right/Left = next/previous column like Finder. Enter opens, F2 renames. Ctrl replaces Cmd.
Delete = trash, Shift+Delete = permanent delete (with confirmation). All bindings configurable
(0.0.7).

## D-016 · Look: own stylesheet, Finder-like toolbar, no blur · Accepted · 2026-12-09
Named colors, follows system light/dark. Blur/translucency is explicitly not supported.
Header bar styled as the macOS Finder toolbar (back/forward, path, view options; search later).
Window buttons follow the user's decoration-layout setting. Keep similarity to Finder.

## D-017 · i18n and accessibility · Accepted · 2026-12-09
All strings wrapped for gettext from the first commit (English only at first). Columns built on
standard GTK list widgets so accessibility is mostly free; try Orca around 0.0.2.

## D-018 · Distribution and system integration · Accepted · 2026-12-09
Build from source for now (no AUR/Flatpak yet). 0.1.0 ships a `.desktop` file declaring
`inode/directory` and CLI path arguments. "Open With" via GIO `AppInfo` arrives with file
operations (0.0.5). `org.freedesktop.FileManager1` right after 0.1.0. "Open in Terminal"
is a configurable command.

## D-019 · Versioning, branching, quality baseline · Accepted · 2026-12-09
Semver from 0.0.1; 0.1.0 early release; one step = one tag. Branch per feature, Conventional
Commits, squash-merge to protected `main`. CI on every PR: fmt, clippy `-D warnings`, test.
Backend contract tests run against every backend.

## D-020 · Working process: build each step once; write things down · Accepted · 2026-12-09
Each roadmap step is built once. Relevant discoveries are recorded in the step doc (and as
a superseding decision if they change one) instead of reworking finished steps. CLAUDE.md and
step docs exist before any code is written.

## D-021 · Pins need minimal config earlier than 0.0.7 · Accepted · 2026-12-09
Sidebar pinning (0.0.3) must persist, but the settings system lands in 0.0.7. So 0.0.3
introduces a minimal `config` module (pins only); 0.0.7 completes it. Recorded here instead of
reordering the approved roadmap.

## D-022 · No NavigationObject; ColumnsView owns the Navigation · Accepted · 2026-12-10
Supersedes the GObject-wrapper part of D-009. The pure `Navigation` state machine stays in core, but
there is no `NavigationObject`: `ColumnsView` holds it, feeds it selections and applies the returned
`NavChange`s to its widgets. Nothing else needs to observe navigation yet, and one owner is simpler and
avoids signal re-entrancy. Revisit when tabs (0.0.7) or the path bar (0.0.3) need to observe it.

## D-023 · Identity, stat and watching in the backend traits · Accepted · 2026-12-10
`Entry::identity` is an opaque string: equal identity means the same directory even through different paths
or symlinks (GIO: `id::filesystem` + `id::file`). `Navigation` refuses to open a folder whose identity matches
an open column, which stops symlink cycles without canonicalizing paths in core. `Lister::stat` looks up one
entry; `Watcher::watch` yields `WatchEvent::{Changed, Removed}` for the direct children of a directory (watching
starts when `watch` is called). `Backend` is `Lister + Watcher`; the app only holds `Rc<dyn Backend>`.

## D-024 · Large directories are loaded in paced steps · Accepted · 2026-12-10
Up to 2,000 entries are shown as they arrive; beyond that the list view is rebuilt each time the count doubles
and once at the end. Per-row insertion into a live `GtkListView` was the dominant cost (about 3 s for 50,000
entries). The pacing lives in the app (`LoadPacer`); `Listing` still emits ordered changes.

## D-025 · Left arrow moves focus only · Accepted · 2026-12-10
As in Finder, the selected folder keeps its child column, so Left just focuses the parent column. Columns are
discarded only when the selection changes. Right/Enter on a folder focuses (and selects the first item of) its
child column; on a file they do nothing.
