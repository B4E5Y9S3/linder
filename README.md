# Linder

A Miller-columns file manager for Linux, inspired by the macOS Finder.
Native GTK4 + Rust. Wayland-first. Finder for macOS, Linder for Linux.

> Early release (0.1.0). It is usable every day, but young: see [known issues](docs/known-issues.md).

![Columns, preview and tabs](docs/screenshots/columns-preview-tabs.png)

## What it does

- **Columns**: open a folder and it appears in the next column; the selected file is previewed on the right
  (a picture for images, and the size, dates and dimensions). Folders sort first, by name, kind, date or size.
- **Tabs** that remember where you were, and a session that comes back when you reopen Linder.
- **Copy, cut, paste, duplicate, rename, trash**, with progress, cancel, retry, and a conflict dialog
  (Replace, Skip, Keep Both). Copies put files on the clipboard in the formats other file managers use.
- **Settings in one file** that you edit by hand and that applies the moment you save it, key bindings included.
  Wrong values are named in a banner and replaced by their defaults.
- **Drag and drop** to folders, columns, the sidebar, the path bar and tabs, and to and from other programs: moves on
  one drive, copies across (Ctrl copies, Shift moves).
- **Keyboard first**: every feature has a key; the keys are configurable.
- Sidebar with pinned folders, places and drives, Trash with Put Back, Open With, Open in Terminal.

| | |
|---|---|
| ![Conflict dialog](docs/screenshots/conflict-dialog.png) | ![View options and Trash](docs/screenshots/view-menu.png) |

## Install (Arch Linux)

```
sudo pacman -S --needed gtk4 base-devel gvfs
git clone https://github.com/B4E5Y9S3/linder.git && cd linder
make                                # builds in release mode
sudo make install                   # installs under /usr/local (or: make install PREFIX=$HOME/.local)
xdg-mime default io.github.B4E5Y9S3.Linder.desktop inode/directory   # make it the default for folders
```

Or, as a real Arch package (so `pacman` knows about it and can remove it):

```
cargo build --release
cd target/release/arch && makepkg -si      # -sif to replace a package from an earlier build
```

### Package files (.deb, .rpm, AppImage, Arch)

```
make bundle                                 # writes target/release/bundle/
```

The `.deb` is always made. The `.rpm` needs `rpm-tools`, the AppImage needs `appimagetool` (AUR: `appimagetool-bin`), and the
Arch package needs `makepkg`; what is missing is skipped with a note. The AppImage does not carry GTK: the machine that runs it
needs GTK 4.14 or newer. Packages built on Arch link against Arch's newer system libraries, so they may not run on older
distributions; build on the oldest system you want to support.

`gtk4` (4.14 or newer) and a Rust toolchain (1.88 or newer) are needed to build. `gvfs` is needed to browse the Trash.
To try it without installing: `cargo run -p linder-app`. Remove it with `sudo make uninstall`.

## Use

```
linder [PATH | file:// URI]...
```

A folder opens in a tab, a file opens its folder with the file selected. If Linder is already running, a new window
opens in that instance. Without arguments the previous session comes back (switch that off in the settings).

- Keys: [docs/keybindings.md](docs/keybindings.md). Press **F6** to move between the sidebar and the columns.
- Settings: menu button in the header, **Settings File…** (everything is explained in the file and in
  [docs/settings.md](docs/settings.md)). `linder --help` lists the options; `--debug` writes a detailed log.

## Status

Linder is a young project. What is missing, what is known to be rough, and what has not been tried on real hardware yet
is written down in [docs/known-issues.md](docs/known-issues.md). Speed on very large folders is in
[docs/performance.md](docs/performance.md); the keyboard and screen-reader checks are in
[docs/accessibility-checklist.md](docs/accessibility-checklist.md).

## License

GPL-3.0-or-later. Bundled icons from [WhiteSur-icon-theme](https://github.com/vinceliuice/WhiteSur-icon-theme)
(GPL-3.0) live under `assets/icons/` with their original license.

## Documentation

See [`docs/README.md`](docs/README.md).
