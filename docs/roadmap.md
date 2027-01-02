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
| 0.0.7 | Validated settings with live reload, configurable keys, sort and view options, window size | done (verified by owner) | [steps/0.0.7-settings-and-keys.md](steps/0.0.7-settings-and-keys.md) |
| 0.0.8 | Tabs | done (verified by owner) | [steps/0.0.8-tabs.md](steps/0.0.8-tabs.md) |
| 0.0.9 | Session restore: tabs and open folders come back, switchable in settings | done (verified by owner) | [steps/0.0.9-session-restore.md](steps/0.0.9-session-restore.md) |
| 0.1.0 | Polish and bug-fix release (no new features) | built, awaiting owner verification | [steps/0.1.0-early-release.md](steps/0.1.0-early-release.md) |
| 0.1.1 | Arch package built from `cargo build --release` (no AUR yet) | built, awaiting owner verification | [steps/0.1.1-arch-packaging.md](steps/0.1.1-arch-packaging.md) |
| 0.1.2 | Drag and drop (within Linder and with other apps) | built, awaiting owner verification | [steps/0.1.2-drag-and-drop.md](steps/0.1.2-drag-and-drop.md) |
| 0.1.3 | Fix: picking items in an earlier column keeps the deeper columns (D-054) | done (verified by owner) | [steps/0.1.2-drag-and-drop.md](steps/0.1.2-drag-and-drop.md) |
| 0.1.4 | "Show in folder" for other apps (`org.freedesktop.FileManager1`) | done (verified by owner) | [steps/0.1.4-show-in-folder.md](steps/0.1.4-show-in-folder.md) |
| 0.1.5 | Fix: "Show in folder" keeps saved tabs and uses the open window (D-056) | done (verified by owner) | [steps/0.1.4-show-in-folder.md](steps/0.1.4-show-in-folder.md) |
| 0.2.0 | File picker for other apps (XDG desktop portal) | done (verified by owner; theme fixed in 0.2.1) | [steps/0.2.0-file-picker.md](steps/0.2.0-file-picker.md) |
| 0.3.0 | Type a path into the path bar; open several files together | done (verified by owner) | [steps/0.3.0-typed-path-and-open-several.md](steps/0.3.0-typed-path-and-open-several.md) |
| 0.3.1 | Fix: `linder /folder` keeps the saved tabs (D-060) | built, awaiting owner verification | |
| 0.4.0 | Quick Look | done (verified by owner) | [steps/0.4.0-quick-look.md](steps/0.4.0-quick-look.md) |
| 0.5.0 | Drives, phones (MTP) and mounting | done (verified by owner: partitions, Android) | [steps/0.5.0-drives-and-devices.md](steps/0.5.0-drives-and-devices.md) |
| 0.6.0 | Animations | done | [steps/0.6.0-animations.md](steps/0.6.0-animations.md) |
| 0.7.0 | Undo and redo | done | [steps/0.7.0-undo.md](steps/0.7.0-undo.md) |
| 0.7.1 | Progress and Cancel for undo between drives | done | [steps/0.7.0-undo.md](steps/0.7.0-undo.md) |
| 0.8.0 | Connect to network servers (SMB, SFTP) | done | [steps/0.8.0-network-servers.md](steps/0.8.0-network-servers.md) |
| 0.9.0 | Search by name, readable server names | built, awaiting owner verification | [steps/0.9.0-search.md](steps/0.9.0-search.md) |
| 0.9.1 | Fix: highlighting the open folder; faster, guarded deleting (D-067) | built, awaiting owner verification | [steps/0.9.0-search.md](steps/0.9.0-search.md) |
| 0.9.2 | Fix: keys acted on the previous column after a drag selection or a right-click | built, awaiting owner verification | [steps/0.9.0-search.md](steps/0.9.0-search.md) |

## After 0.1.0 (not scheduled)
Quick Look, more preview providers (text, PDF,
media), AUR packages (`linder`, `linder-git`) and an Arch CI job, Spotlight-like search, network/MTP locations, tags, undo, Flatpak and other distributions'
packaging. (Arch packaging and drag-and-drop were
moved up to 0.1.1 and 0.1.2 by the owner on 2026-12-21.)

Ideas to think about later (no plan): archive extraction and compression as jobs in the progress panel,
with progress and cancel. Today a double-click hands archives to the default application.
