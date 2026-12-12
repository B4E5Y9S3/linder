# Linder

A Miller-columns file manager for Linux, inspired by the macOS Finder.
Native GTK4 + Rust. Wayland-first. Finder for macOS, Linder for Linux.

> Status: pre-release, in planning. See [`docs/roadmap.md`](docs/roadmap.md).

## Requirements (Arch Linux)

```
sudo pacman -S --needed gtk4 base-devel gvfs
```

`gtk4` and a Rust toolchain are needed to build and run. `gvfs` is needed to browse the Trash; without it
the Trash entry reports that it is unsupported. Run from a checkout with `cargo run -p linder-app`; the bundled
icons are found automatically (or set `LINDER_ICON_DIR`).

## License

GPL-3.0-or-later. Bundled icons from
[WhiteSur-icon-theme](https://github.com/vinceliuice/WhiteSur-icon-theme) (GPL-3.0) live under
`assets/icons/whitesur/` with their original license.

## Documentation

See [`docs/README.md`](docs/README.md).
