# Linder 0.1.0

The first early release of Linder: a Miller-columns file manager for Linux, inspired by the macOS Finder. Native GTK4 and Rust,
Wayland first.

**Columns and preview**: open a folder and it appears in the next column; the selected file is previewed on the right.
**Tabs** that come back when you reopen Linder. **Copy, cut, paste, duplicate, rename, trash** with progress, cancel, retry and a conflict
dialog. **One settings file** that applies the moment you save it, key bindings included, with wrong values named and defaults used.
Keyboard-first, with a sidebar, pinned folders, Trash with Put Back, Open With and Open in Terminal.

## Install (Arch Linux)

```
sudo pacman -S --needed gtk4 base-devel gvfs
git clone https://github.com/B4E5Y9S3/linder.git && cd linder
make && sudo make install
xdg-mime default io.github.B4E5Y9S3.Linder.desktop inode/directory
```

Source only; there are no binaries in this release. Needs GTK 4.14+ and Rust 1.88+.

## Good to know

This is an early release. There is no drag and drop yet, no translations, and some things have not been tried on real hardware
(screen reader, high-DPI, other file managers' clipboards). The honest list is in
[docs/known-issues.md](docs/known-issues.md).

Full changes: [CHANGELOG.md](CHANGELOG.md).
