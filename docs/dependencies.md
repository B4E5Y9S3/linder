# Dependencies

Record every crate here when it is added (purpose, where it is used). No dependency without a row.

| Crate | Used in | Purpose | Added in |
|---|---|---|---|
| `gtk4` (gtk4-rs) | app | GUI toolkit | 0.0.1 |
| `gio`, `glib` | core (`backend::gio` only, feature `backend-gio`), app (main loop, executor only) | I/O backend; glib main context to drive futures | 0.0.1 |
| `futures` | core, app | Runtime-agnostic async, streams | 0.0.1 |
| `thiserror` | core | `CoreError` | 0.0.1 |
| `tracing` | core, app | Instrumentation | 0.0.1 |
| `tracing-subscriber` (env-filter) | app | Subscriber, level filtering | 0.0.1 |
| `tracing-appender` | app | Log files in the XDG state dir | 0.0.1 |
| `gettext-rs` | app | Translations | 0.0.1 |
| `tempfile` | core (dev) | Temp dirs in tests | 0.0.1 |
| `image` | core | Image decoding for previews/thumbnails | 0.0.4 |
| `serde`, `toml` | core | Settings and state files | 0.0.3 (pins), 0.0.7 |

Rules: prefer fewer dependencies; no tokio in core; no web tech; check licenses are GPL-3
compatible before adding.
Note: in the app, `gio`/`glib` are limited to list models (`gio::ListStore`), `gio::Application`,
the main loop and the executor. File, volume and app handling all goes through core.
