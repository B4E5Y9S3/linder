# Roadmap

Each step is a vertical slice, built once (see D-020). Riskiest UI work comes early; file
mutation starts only after the read-only half is solid.

| Version | Theme | Status | Doc |
|---|---|---|---|
| 0.0.1 | Repo bootstrap, window, core lists `$HOME` into one column | done (verified by owner) | [steps/0.0.1-bootstrap-and-first-column.md](steps/0.0.1-bootstrap-and-first-column.md) |
| 0.0.2 | Multi-column Miller navigation with the keyboard | done (verified by owner) | [steps/0.0.2-miller-columns.md](steps/0.0.2-miller-columns.md) |
| 0.0.3 | Sidebar, path bar, history, WhiteSur icons, Finder toolbar | done (verified by owner) | [steps/0.0.3-sidebar-pathbar-icons.md](steps/0.0.3-sidebar-pathbar-icons.md) |
| 0.0.4 | Preview column: metadata + image preview | done (verified by owner) | [steps/0.0.4-preview-column.md](steps/0.0.4-preview-column.md) |
| 0.0.5 | Rename, new folder, open, Open With, trash | done (verified by owner) | [steps/0.0.5-basic-file-ops.md](steps/0.0.5-basic-file-ops.md) |
| 0.0.6 | Multi-selection; copy / move / paste with progress and conflicts | done (verified by owner) | [steps/0.0.6-copy-move-paste.md](steps/0.0.6-copy-move-paste.md) |
| 0.0.7 | Tabs, settings file, per-folder state, configurable keys | planned | [steps/0.0.7-tabs-and-settings.md](steps/0.0.7-tabs-and-settings.md) |
| 0.1.0 | Polish and bug-fix release (no new features) | planned | [steps/0.1.0-early-release.md](steps/0.1.0-early-release.md) |

## After 0.1.0 (not scheduled)
Quick Look (0.2.0 target), `FileManager1` D-Bus interface, more preview providers (text, PDF,
media), drag-and-drop, Spotlight-like search, network/MTP locations, tags, undo, packaging
(AUR/Flatpak), `org.freedesktop.portal.FileChooser` backend.

Ideas to think about later (no plan): archive extraction and compression as jobs in the progress panel,
with progress and cancel. Today a double-click hands archives to the default application.
