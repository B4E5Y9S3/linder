# Architecture

Linder is a Cargo workspace of two crates. The core knows nothing about widgets; the app
knows nothing about GIO's file/I-O side (it only uses GTK's own list-model types).

```
┌───────────────────────── linder-app (GTK4, gtk4-rs) ─────────────────────────┐
│ Application · Window · Toolbar · Sidebar · ColumnsView · PreviewPane · Tabs  │
│ OpsUI (progress, conflicts) · Style (CSS) · Shortcuts · i18n · log setup     │
│   GObject wrappers: EntryObject, NavigationObject (observable, thin)         │
│   mirrors core change events into gio::ListStore models                      │
└───────────────▲──────────────────────────────────────────┬──────────────────┘
                │ change events / futures / streams        │ commands
┌───────────────┴──────────────────────────────────────────▼──────────────────┐
│ linder-core (no GTK; runtime-agnostic async; `futures` only)                 │
│  location · entry · error · listing · navigation · ops · preview · thumbs    │
│  config · backend (traits)                                                   │
│        ┌───────────────────────── backend ─────────────────────────┐         │
│        │ traits: Lister, Watcher, Mutator, Volumes, Apps           │         │
│        │ impls : backend::gio (the only place gio/glib appear)     │         │
│        │         backend::fake (in-memory; tests and UI dev)       │         │
│        └───────────────────────────────────────────────────────────┘         │
└──────────────────────────────────────────────────────────────────────────────┘
```

## linder-core modules

| Module | Responsibility |
|---|---|
| `location` | `Location` newtype. Holds raw bytes (`OsString`-like) plus a scheme tag (`Local`, `Trash`). Separate lossy `display_name`. Opaque to the UI. |
| `entry` | `Entry`: location, display name, kind (File / Dir / Symlink{target, broken, points_to_dir} / Special), size, modified, content type, hidden flag, opaque `identity`. |
| `error` | `CoreError` (`thiserror`): `NotFound`, `PermissionDenied`, `NoSpace`, `Cancelled`, `Other(..)`. Backends map native errors into it. |
| `backend` | Traits. `Lister` (`list` as a stream of batches, `stat`), `Watcher` (`watch` -> `WatchEvent` stream), `Volumes` (`watch_volumes`, `eject`), `Backend` = `Lister + Watcher + Volumes`; `Mutator` (mkdir, rename, trash, delete, restore; copy and move in 0.0.6), `Apps` (open-with, launch, terminal). |
| `backend::gio` | The GIO implementation. Behind Cargo feature `backend-gio` (default). |
| `backend::fake` | In-memory backend for unit tests and developing UI without a disk. |
| `listing` | One directory's sorted, filtered view (a cheap single-threaded handle, `Rc<RefCell<..>>`, never borrowed across an `.await`; batches are merged in one pass). Applies sort spec (name; folders first) and hidden filter. Emits ordered `ListingChange` values. `ListingChange` is `#[non_exhaustive]`: 0.0.1 emits `Reset` and `Insert{index,entry}`; `Remove` and `Update` arrive with the watcher in 0.0.2. Also answers type-to-select queries from the sorted order. |
| `navigation` | Pure state machine: stack of columns, selection per column, symlink-cycle refusal by entry identity; back/forward history arrives in 0.0.3. Also `Place` and `History` (D-027). Owned by the app's `ColumnsView` (D-022). Toolkit-free and unit-tested. |
| `typeahead` | `TypeAhead`: the type-to-select buffer with an injected clock; pairs with `Listing::find_prefix`. |
| `prefs` | The settings the user edits: per-value validation, issues, diff, template (D-043, D-044). |
| `session` | Saving a window's tabs and bringing them back (D-046). |
| `dnd` | What a drop means: move or copy, and which drops are refused (D-053). |
| `filemanager` | What a "Show in folder" request opens, and the per-user service file (D-055). The app serves the D-Bus object. |
| `picker` | What a file dialog request accepts, its type filters, and the line in the portal configuration (D-057). The app has the D-Bus service and the window. |
| `typed_path` | What a path typed into the path bar means, and Tab completion (D-058). |
| `undo` | What operations did, and taking it back and doing it again (D-064). |
| `server` | Network addresses and the recently used ones (D-065). |
| `search` | Walking folders for names that match (D-066). |
| `open` | Which application gets which of several files (D-059). |
| `quicklook` | How Quick Look shows a file, and reading the start of a text file (D-061). |
| `tabs` | Which tab goes where: the index rules behind opening, closing and switching tabs. |
| `keys` | Actions, accelerators and the checking of `[keys]`. |
| `state` | What Linder remembers for itself: pins, window size. |
| `transfer` | Copy and move trees: scan, conflicts, progress, per-item failures (D-039). |
| `clipboard` | File list clipboard formats (D-040). |
| `terminal` | Which terminal to start (D-036). |
| `ops` | Operations as command objects (`Trash`, `Rename`, `NewFolder`, ...; `Copy` and `Move` in 0.0.6). Concurrent jobs (D-035), progress, cancellation, conflict policy (replace / skip / keep both, apply to all), per-job errors. Each command can later describe its inverse (undo is not in v1). |
| `preview` | `Metadata` (facts about an entry), `PreviewProvider` trait with `ImagePreview` (D-031), `PreviewRegistry`. Reads regular files only. |
| `thumbs` | Freedesktop thumbnail-spec cache ("large" class), read-through, shared with other file managers. Decoder: `image` crate. |
| `pool` | `BlockingPool` (implemented by the app), `CancelToken`, `run_blocking` (D-032). |
| `mime` | Icon names for content types (pure) and their descriptions (GIO). |
| `config` | Settings structs, TOML via `serde`, XDG paths. 0.0.3: sidebar pins only; per-folder view state and the rest arrive in 0.0.7. Invalid files are moved aside, never fatal. |

## linder-app modules

`application` (GtkApplication, app ID, CLI args) · `window` · `toolbar` (Finder-style
headerbar) · `sidebar` · `columns_view` (`ColumnsView`: owns `Navigation`, one loading/watching task per column, keyboard handling, preview placeholder) · `column`
(a `GtkListView` over a `gio::ListStore<EntryObject>`, with a resize handle) · `preview_pane` · `tabs` · `ops_ui`
· `preview_pane` (the preview column) · `pool` (decoding threads) · `style.css` (loaded by `style.rs`) · `icons` (bundled theme) · `sidebar` · `pathbar` · `menu` · `file_ops` (runs operations, menus, dialogs) · `jobs_panel` · `live_prefs` · `keymap` · `view_menu` · `tabs` · `conflict_dialog` · `file_clipboard` · `shortcuts` · `i18n` · `logging` (subscriber setup).

The app also supplies the core with a **blocking-task pool** (trait object) for image
decoding and similar. The core never spawns threads.

## Data flow: opening a folder

1. User selects a folder in column N.
2. `NavigationObject` (wrapper over core `navigation`) truncates columns > N, pushes a new
   column for that `Location`, emits a change.
3. `ColumnsView` creates a column widget; it asks the core for a `Listing` of that location.
4. `backend::gio` streams entry batches; `listing` sorts/filters and emits `ListingChange`s.
5. The column mirrors changes into its `gio::ListStore`; `GtkListView` renders virtualized rows.
6. `Watcher` events (create/delete/rename) flow through the same `listing` path.
7. If a file is selected instead, the preview column asks `preview` for a `Preview`.
   Decoding runs on the injected pool and is cancelled when the selection moves.

## Threading and async

- One glib main context drives the UI and all core futures (`MainContext::spawn_local`).
- Core exposes runtime-agnostic `async fn`/streams. Cancellation = drop the future.
- Blocking work (decoding, big copies where GIO is not already async) goes to the injected pool.
- No tokio in core. No `Send` requirement on core futures unless a step records a need.

## Storage locations (XDG)

| What | Where |
|---|---|
| Settings (TOML) | `$XDG_CONFIG_HOME/io.github.B4E5Y9S3.Linder/settings.toml` |
| Per-folder view state, window state | `$XDG_STATE_HOME/io.github.B4E5Y9S3.Linder/` |
| Logs | `$XDG_STATE_HOME/io.github.B4E5Y9S3.Linder/logs/` |
| Thumbnails | Shared `~/.cache/thumbnails/` per the freedesktop spec |

## Look and feel

Own stylesheet that mimics the Finder structure (columns, sidebar, selection, toolbar).
Colors come from GTK named colors so it follows system light/dark. No libadwaita. No
blur/translucency support. Header bar styled as a Finder toolbar; window buttons follow the
user's decoration-layout setting. Icons: bundled WhiteSur by default, option to follow the
system icon theme (setting arrives in 0.0.7).

## Out of scope for 0.1.0

(Drag-and-drop and Quick Look have since been built.) Spotlight-like search (name search has since been built), tags,
Flatpak/AUR packaging.
