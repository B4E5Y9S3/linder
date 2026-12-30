# Linder

A Miller-columns file manager for Linux, inspired by the macOS Finder.
Native GTK4 + Rust. Wayland-first. Finder for macOS, Linder for Linux.

> Young software (0.x). It is usable every day: see [known issues](docs/known-issues.md) for what is rough.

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
- **Network servers** (SMB, SFTP, FTP, WebDAV, NFS): "Connect to Server…" in the sidebar, or type the address into the path bar.
- **Search** (Ctrl+F) by name below the current folder, with a type filter.
- **Undo and redo** (Ctrl+Z, Ctrl+Shift+Z) for moving, copying, renaming, new folders, duplicates and the Trash.
- **Drives and phones**: click to mount (with a passphrase prompt for encrypted ones), eject from the sidebar.
- Sidebar with pinned folders, places and drives, Trash with Put Back, Open With, Open in Terminal.
- **Quick Look**: press Space to see images, text, PDF, audio and video without opening them.
- **Type a path** (Ctrl+L, or click the empty part of the path bar), with Tab completion.
- **Open several files** at once, each application started once with its own files.
- **For other programs**: answer "Show in folder", and be the file dialog for opening and saving (Hyprland).

| | |
|---|---|
| ![Conflict dialog](docs/screenshots/conflict-dialog.png) | ![View options and Trash](docs/screenshots/view-menu.png) |

## Install (Arch Linux)

### 1. Packages

```
sudo pacman -S --needed base-devel git rust gtk4 gvfs
```

GTK 4.14 and Rust 1.88, or newer, are needed. `gvfs` is needed for the Trash.

Optional, for phones, cameras and iPhones (log in again after installing):

```
sudo pacman -S --needed --asdeps gvfs-mtp gvfs-gphoto2 gvfs-afc fuse3
```

For Windows shares and NFS servers:

```
sudo pacman -S --needed --asdeps gvfs-smb gvfs-nfs fuse3
```

Internal disks ask for your password through a polkit agent; on Hyprland, install and start one (for example `hyprpolkitagent`).

Optional, for Quick Look:

```
sudo pacman -S --needed --asdeps poppler gst-plugins-base gst-plugins-good gst-libav
```

`poppler` shows PDF pages; the GStreamer plugins play audio and video.

### 2. Build and install

As a real Arch package, so that `pacman` knows about it and can remove it:

```
git clone https://github.com/B4E5Y9S3/linder.git && cd linder
cargo build --release
cd target/release/arch && makepkg -si
```

Or without a package: `make && sudo make install` (under `/usr/local`; `make install PREFIX=$HOME/.local` for your user only), removed with
`sudo make uninstall`. The file picker needs the package or `PREFIX=/usr`, because some portal versions only look under `/usr/share`.

To try it without installing: `cargo run -p linder-app`.

### 3. Make it your file manager (all optional, run as your user)

```
xdg-mime default io.github.B4E5Y9S3.Linder.desktop inode/directory   # open folders with Linder
linder --use-as-file-manager    # "Show in folder" in browsers and other programs
linder --use-as-file-picker     # open and save dialogs in other programs (Hyprland)
```

- `--use-as-file-manager`: quit any other file manager that is running (`nautilus -q`).
- `--use-as-file-picker`: adds one line to `~/.config/xdg-desktop-portal/hyprland-portals.conf`.
- `--undo-use-as-file-manager` and `--undo-use-as-file-picker` take these back.

For a Hyprland window rule, the file dialog's class is `io.github.B4E5Y9S3.Linder.FilePicker`. If "Show in folder" adds a tab but Hyprland
does not switch to Linder, set `focus_on_activate = true` under `misc`.

### Update

```
git pull
cargo build --release
(cd target/release/arch && makepkg -sif)
pkill -f file-picker-service    # the old file dialog stays running until then
```

Close open Linder windows too.

### Uninstall

Take back the choices first, while the program is still there:

```
linder --undo-use-as-file-manager
linder --undo-use-as-file-picker
sudo pacman -R linder
```

If you made Linder the default for folders, point `xdg-mime default` at your other file manager.

### If something does not work

- **"Show in folder" or a file dialog opens nothing:** `systemctl --user show-environment | grep WAYLAND_DISPLAY` must print a line.
- **A phone does not show up or does not open:** install the phone packages above, unlock the phone and choose "File transfer" in its USB
  notification.
- **Audio or video is not played, or PDF pages are missing:** install the optional packages above.

### Package files (.deb, .rpm, AppImage, Arch)

```
make bundle                                 # writes target/release/bundle/
```

The `.deb` is always made. The `.rpm` needs `rpm-tools`, the AppImage needs `appimagetool` (AUR: `appimagetool-bin`), and the
Arch package needs `makepkg`; what is missing is skipped with a note. The AppImage does not carry GTK: the machine that runs it
needs GTK 4.14 or newer. Packages built on Arch link against Arch's newer system libraries, so they may not run on older
distributions; build on the oldest system you want to support. Only Arch has been tried on real hardware.

## Use

```
linder [PATH | file:// URI]...
```

A folder opens in a tab, a file opens its folder with the file selected. With no window open, your saved tabs come back and these are
added to them; if Linder is already running, a new window shows just what you named. The saved session can be switched off in the settings.

- Keys: [docs/keybindings.md](docs/keybindings.md). **Space** is Quick Look, **Ctrl+L** types a path, **F6** moves between the sidebar and
  the columns.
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
