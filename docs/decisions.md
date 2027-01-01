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

## D-026 · Icons: the owner's curated WhiteSur subset · Accepted · 2026-12-12
Supersedes the "pruned copy built by a script" part of the 0.0.3 icon decision. The owner supplied a curated
subset (`WhiteSur-filemanager-icons`); it is vendored as `assets/icons/WhiteSur-filemanager-icons` with upstream
`COPYING`, `AUTHORS` and `NOTICE-whitesur.md`, and registered under that own name. Its small fixed-size places,
mimes and devices variants (outline style) were removed so the colored scalable icons are used. The sidebar uses the
symbolic (monochrome, accent-tinted) icons; columns, title and path bar use the colored ones.

## D-027 · Places, history and navigation from sidebar and path bar · Accepted · 2026-12-12
A `Place` is the first column's folder plus the chain of folders opened after it. A sidebar click replaces all columns
(`Place::new(folder)`). A path-bar click on an existing column drops the columns after it; on a folder above the first
column it re-roots (`Place::reroot`) keeping the chain. History stores places and rebuilds all columns when stepping;
an entry is recorded once the place has been stable for 500 ms. Alt+Left / Alt+Right step back and forward.

## D-028 · Trash is `trash:///` through GIO and needs gvfs · Accepted · 2026-12-12
`Location::trash()` (scheme `Trash`) maps to GIO's `trash:///`, which supports every volume's trash and later
restore/empty. It needs the gvfs daemon; without it listing fails with `CoreError::Unsupported` and the app says so.
Reading the XDG trash folder ourselves was rejected: it would miss other volumes' trash and duplicate GIO.

## D-029 · Settings file and pins · Accepted · 2026-12-12
`$XDG_CONFIG_HOME/<app-id>/settings.toml`, written atomically. A malformed file is moved to `settings.toml.bad` and
defaults are used. Pins are absolute UTF-8 paths under `[sidebar] pins`. Unknown keys are not preserved on save.
Extended by 0.0.7.

## D-030 · Volumes: mounted only, via the volume monitor · Accepted · 2026-12-12
The sidebar lists user-visible, non-shadowed mounts that have a local folder (from GIO's volume monitor), with an
eject button that unmounts and ejects when possible. Unmounted drives and click-to-mount are later. Names of drives
and their icon names come from the monitor; the app tries `<icon>-symbolic` first and falls back to generic drive icons.

## D-031 · Image previews: formats, limits and the thumbnail cache · Accepted · 2026-12-13
Refines D-012. PNG, JPEG, GIF (first frame), WebP and BMP via the `image` crate (only those features). Limits: 64 MiB file,
50 megapixels, 16,384 px per side, 256 MiB decoder allocation; anything above shows "Too large to preview." Only regular
files are ever opened (a FIFO or a link to one is refused before opening). The shared freedesktop cache is used with the
"large" (256 px) class only: read-through, valid when the stored URI, modification time and size match; written back only
when the image is bigger than 256 px. GIO validates the files we write.

## D-032 · Blocking work runs on an app-provided pool with cancellation · Accepted · 2026-12-13
The core defines `BlockingPool` and `run_blocking` (a future whose drop cancels a not-yet-started job and signals a running
one through a `CancelToken`); the app supplies a two-thread pool. The core never spawns threads (D-007). Moving the
selection drops the previous preview future, so quick arrow-key movement decodes only what is left selected.

## D-033 · Content-type icons come from a pure name mapping · Accepted · 2026-12-13
`mime::icon_names` maps `image/png` to `image-png`, then `image-x-generic`, then `text-x-generic`, following the
freedesktop naming convention, without GIO. Rows in every column and the preview use it; the human description of a
type ("JPEG image") comes from GIO behind the `backend-gio` feature.

## D-034 · The preview is the rightmost column and fills the remaining width · Accepted · 2026-12-14
Refines D-012 and D-031 (placement and size only). Like the Finder, the preview is the last column: it follows the last
folder column and stretches to fill the width the columns leave free (at least 300 px), so in a short chain it reaches the
right edge of the window and in a long chain the columns scroll until it is fully visible. An overlay anchored to the right
edge was proposed and dropped in favor of this. The picture is never scaled to the pane (it is a 256 px thumbnail): it keeps
its own size, centered. Only the last column decides whether the preview is shown.

## D-035 · Operations are cancellable jobs that run concurrently · Accepted · 2026-12-17
An `ops::Operation` is data; `Jobs::start` returns its id and the future that does it. There is no queue, so a rename
never waits behind a long delete. Revisit in 0.0.6 if copies need ordering.

## D-036 · Terminal choice · Accepted · 2026-12-17
`$LINDER_TERMINAL`, else `$TERMINAL`, else the first of kitty, foot, alacritty, wezterm, konsole, gnome-terminal, xterm
on `PATH`; started with the folder as its working directory, which needs no per-terminal flags.

## D-037 · Deleting, naming and menus · Accepted · 2026-12-17
Delete moves to the trash at once. Shift+Delete (and Delete in the trash) asks, with Cancel as default. New folders are
`untitled folder`, `untitled folder 2`, ... and start in rename mode. Nothing ever overwrites. Item menu: Open, Open With,
Rename, Move to Trash, and for folders Open in Terminal and Add to Sidebar. Empty space: New Folder, Open in Terminal.
Trash: Put Back, Delete Immediately, and an Empty Trash button in the header bar.

## D-038 · Terminal applications and error text · Accepted · 2026-12-17
For a `Terminal=true` application, Linder expands its `Exec` line and runs it in the terminal of D-036
(`-e` for unknown terminals), in the file's folder. For errors with no specific message, the dialog shows
the system's own text, which was previously hidden; it is still not logged above `debug`.

## D-039 · How copy and move work · Accepted · 2026-12-18
`transfer::run` scans first (for totals), then handles each item in turn. Folders merge, files and links conflict. A move tries a
rename, then copy and delete. Failures are collected per item and reported together; only a full disk or a Cancel in a conflict
dialog stops the job. Symlinks are copied as symlinks, special files are reported as unsupported.

## D-040 · Clipboard formats · Accepted · 2026-12-18
`x-special/gnome-copied-files` (`copy` or `cut`, then URIs), `text/uri-list`, and `application/x-kde-cutselection`. Reading prefers the first.

## D-041 · Progress panel · Accepted · 2026-12-18
A header-bar button, shown for jobs that run longer than 0.4 s or fail, lists copies, moves and deletions with a bar and Cancel; failed
jobs stay until dismissed, with Retry for the failed items only.

## D-042 · No per-folder view state · Accepted · 2026-12-18
Considered and scrapped: it would mean reading and writing a state file whenever a folder is opened or changed, columns that change
width and order as you move around, and a hidden reason for it all. Sort and width are global settings instead.

## D-043 · Who writes which file · Accepted · 2026-12-18
`settings.toml` is edited by the user and never written by Linder. `state.toml` (state directory) is written by Linder: sidebar pins,
the window size, later the session. It is written when pins change and when a window closes, not on every change.
The pins in an old `settings.toml` are copied once; that file is left alone.

## D-044 · Validation and live reload · Accepted · 2026-12-18
Each setting is checked on its own and falls back to its default, with an issue shown in a banner and the log. Unknown keys are
reported and ignored. Every setting applies live, about 300 ms after the file is saved, and only values that changed are applied.
A syntax error means all defaults at startup but, during a live reload, the last good settings.

## D-045 · View options are for the session · Accepted · 2026-12-18
Sort By, Descending, Folders First and Show Hidden in the header apply to the window until it closes. `settings.toml` holds the defaults.

## D-046 · Session restore · Accepted · 2026-12-20
When a window closes, its tabs (each one's columns and the selected file) are written to `state.toml`; at the next start they come back, if
`[session] restore` is on (the default). Folders that are gone fall back to the nearest folder above them that exists. Written only at close,
so a crash loses the session. The last window closed wins.

## D-047 · Command line and a second launch · Accepted · 2026-12-20
`linder [PATH | file:// URI]...`: a folder opens in a tab, a file opens its folder with the file selected, a path that does not exist is skipped
with a log line. Each launch makes one new window with a tab per path. A second `linder` while one runs opens its new window in the
running instance (GTK application, `HANDLES_OPEN`), not a tab in the existing window. A launch with paths does not restore the session.

## D-048 · Names for screen readers · Accepted · 2026-12-20
Icon-only widgets and the lists get explicit accessible labels (`a11y::label`); tooltips alone are not relied on. Each folder column is
named "Contents of <folder>".

## D-049 · Batches of new rows in small lists · Accepted · 2026-12-20
A listing batch of 8 or more new rows, in a list of up to 20,000 rows, is applied as one change to the list model instead of one per row.

## D-050 · Rust version and CI · Accepted · 2026-12-20
The workspace declares `rust-version = "1.88"`. CI follows the current stable Rust on purpose, to meet new lints early; when a new Clippy
lint fails CI after a Rust release, it is fixed in code, not silenced.

## D-051 · Arch package from the release build, no AUR yet · Accepted · 2026-12-21
`cargo build --release` writes `target/release/arch/` (a generated PKGBUILD and the files it installs) with a build script; the package
uses the binary cargo built. AUR packages, an Arch CI job and publishing instructions were dropped from this step at the owner's request.

## D-052 · `make bundle` for .deb, .rpm, AppImage and Arch · Accepted · 2026-12-22
`packaging/bundle.sh` packages the release binary into `target/release/bundle/`, skipping formats whose tool is missing. It uses no Cargo
plugin and downloads nothing. The AppImage relies on the host's GTK.

## D-053 · What a drop does · Accepted · 2026-12-23
Within one drive a drop moves, across drives it copies; Ctrl copies, Shift moves, and only what the source offers is used. Dropping on the
Trash trashes. A folder cannot be dropped into itself, and moving into the folder a file is already in is refused. Drops use the same jobs as
paste. Nothing is dragged out of the Trash.

## D-054 · Picking items keeps the deeper columns · Accepted · 2026-12-26
So that files can be dragged from an earlier column into a folder further on, extending a selection (Ctrl or Shift), selecting several
items, or sweeping a rectangle over one or more items leaves the columns after that one open. A plain click, or a click on empty space, still
closes them. The open folder stays marked in grey, and leaves the selection when picking starts. A rectangle is acted on when it is let go,
not while it moves. A dragged folder that holds the destination is left behind and the rest is moved or copied.

## D-055 · Who answers "Show in folder" · Accepted · 2026-12-26
Linder offers `org.freedesktop.FileManager1` whenever it runs, and waits in line if another program has the name. Its system service file has
Linder's own name, so it never overwrites another file manager's. Priority is the user's choice: `--use-as-file-manager` writes a service file
under `$XDG_DATA_HOME/dbus-1/services`, which the bus reads before the system's; `--undo-use-as-file-manager` removes it.

## D-056 · Where "Show in folder" opens · Accepted · 2026-12-26
A request over `org.freedesktop.FileManager1` adds tabs to the window used last. With no window it opens one with the saved session (if
restore is on) and adds the tabs to it, so that closing the window does not replace the session with only what was asked for. This applies to
requests from other programs; the command line still follows D-047.

## D-057 · The file picker · Accepted · 2026-12-26
An XDG desktop portal backend for `org.freedesktop.impl.portal.FileChooser`, in its own process (`linder --file-picker-service`) with its
own application ID, `io.github.B4E5Y9S3.Linder.FilePicker`, so window rules can single it out. It reuses the columns view and only acts on
opening, New Folder and renaming; trashing, pasting and drops do nothing there. It does not touch the session. Choosing it is the user's
decision: `--use-as-file-picker` edits the user's `hyprland-portals.conf`.

## D-058 · Typing a path · Accepted · 2026-12-27
The path bar turns into a text field on request and back into breadcrumbs afterwards, so its normal look is unchanged. What the text means is
decided in `linder_core::typed_path`. The key is bindable (`edit_location`).

## D-059 · Opening several files · Accepted · 2026-12-27
Files are grouped by their default application and each application is started once with its group (`linder_core::open`). Enter and the
context menu do this; a selection that mixes files and folders opens nothing.

## D-060 · Command-line folders join the saved tabs · Accepted · 2026-12-27
`linder /folder` with no window open restores the session and adds the folder as a tab, as D-056 does for other programs. With a window open
it still makes a new window showing only what was named (D-047).

## D-061 · Quick Look · Accepted · 2026-12-27
A modal window attached to the one it was opened from. `linder_core::quicklook` decides how a file is shown and never reads anything but
regular files. Audio and video use `GtkVideo` (GStreamer) and PDF uses the `pdftoppm` program; both are optional at run time.

## D-062 · Drives and phones · Accepted · 2026-12-27
The sidebar lists what GIO's volume monitor can mount, as other file managers do, and nothing is mounted unasked. Mounted phones are used
through the folder `gvfs` gives them, so every feature works on them unchanged; only automatic image decoding is turned off there.

## D-063 · Animations · Accepted · 2026-12-27
All movement is 150 ms and lives in the app's `motion` module. `[appearance] animations = false` turns GTK's animation switch off for Linder.
Opening and closing windows is left to the compositor.

## D-064 · Undo · Accepted · 2026-12-27
Operations note what they did as three kinds of change: appeared, went to the trash, moved (`linder_core::undo`). Reverting a change gives
another of the three, so redo is the same code. Everything is checked before anything is touched. This replaces the unused
`Operation::inverse` that was kept for it.

## D-065 · Network servers · Accepted · 2026-12-29
Servers are mounted through `gvfs` and used by the folder its FUSE bridge gives them, like phones, so every feature works on them unchanged.
Passwords are never stored by Linder and are cut out of addresses before they are remembered. Folders behind `gvfs` are re-read after
Linder's own operations, since many of them announce nothing.

## D-066 · Search · Accepted · 2026-12-30
A walk of the folders, breadth first, with no index (`linder_core::search`). Links to folders are not followed, and mounts below the start
that are other drives, servers or the system's own trees are left out. Results take the columns' place and use the same actions.

## D-067 · Deleting · Accepted · 2027-01-01
What is being trashed or deleted is no longer listed from the moment it is confirmed, and operations that touch it are refused until the job
ends; it shows again if it is still there then. Local disks are deleted on a worker thread, since one round trip through the main loop per
file was many times slower. Servers and phones still go through GIO.
