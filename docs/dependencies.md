# Dependencies

Record every crate here when it is added (purpose, where it is used). No dependency without a row.

| Crate | Used in | Purpose | Added in |
|---|---|---|---|
| `gtk4` (gtk4-rs 0.11, feature `v4_14`) | app | GUI toolkit | 0.0.1 |
| `gdk4-wayland` (0.11, feature `v4_10`) | app | Keep the file picker attached to the window of the program that asked (xdg-foreign) | 0.2.0 |
| `gio` (0.22; `glib` comes through its re-export) | core (`backend::gio` only, feature `backend-gio`); the app uses GTK's re-exports for list models, `Application` and the main loop | I/O backend; glib main context to drive futures | 0.0.1 |
| `futures` | core, app | Runtime-agnostic async, streams | 0.0.1 |
| `thiserror` | core | `CoreError` | 0.0.1 |
| `tracing` | core, app | Instrumentation | 0.0.1 |
| `tracing-subscriber` (env-filter) | app | Subscriber, level filtering | 0.0.1 |
| `tracing-appender` | app | Log files in the XDG state dir | 0.0.1 |
| `gettext-rs` | app | Translations | 0.0.1 |
| `tempfile` | core (dev) | Temp dirs in tests | 0.0.1 |
| `image` (features `png`, `jpeg`, `gif`, `webp`, `bmp` only) | core | Image decoding for previews | 0.0.4 |
| `png` | core | Reading and writing thumbnail PNGs with their text chunks | 0.0.4 |
| `md5` | core | File name of a cached thumbnail (MD5 of the file URI), as the spec requires | 0.0.4 |
| `serde`, `toml` | core | Settings and state files | 0.0.3 (pins), 0.0.7 |

Versions are declared once in the workspace `Cargo.toml` (`[workspace.dependencies]`).

Rules: prefer fewer dependencies; no tokio in core; no web tech; check licenses are GPL-3
compatible before adding.
Note: in the app, `gio`/`glib` are limited to list models (`gio::ListStore`), `gio::Application`,
the main loop and the executor. File, volume and app handling all goes through core.

## Optional at run time

`poppler` (`pdftoppm`) for PDF pages in Quick Look; `gst-plugins-base`, `gst-plugins-good` and `gst-libav` for audio and video.
