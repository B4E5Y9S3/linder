# CLAUDE.md — Linder

Linder is a Miller-columns file manager for Linux, inspired by the macOS Finder
("Finder for macOS, Linder for Linux"). Native GTK4 GUI written in Rust, Wayland-first.

- Owner: GitHub `B4E5Y9S3` · App ID: `io.github.B4E5Y9S3.Linder` · License: GPL-3.0-or-later
- Dev environment: Arch Linux + Hyprland (Wayland)
- Status and plan: `docs/roadmap.md`

## Read first, every session
1. `docs/README.md` (index)
2. `docs/decisions.md` (what is settled, and why — do not relitigate)
3. `docs/architecture.md`
4. The current step: `docs/steps/<version>-<slug>.md`

## Process rules (the owner's rules — follow them strictly)
1. **One step at a time.** Steps are listed in `docs/roadmap.md`; each has its own doc.
   Work only on the current step. Never build postponed features early.
2. **Build each step once.** Do not rewrite or reopen a finished step. If something
   relevant comes up (a bug, an API quirk, a wrong assumption, a better idea), write it
   down instead of redoing work:
   - add it to the current step doc under **Discoveries**;
   - if it changes a decision, add a NEW entry to `docs/decisions.md` that supersedes the
     old one (never delete or edit history);
   - fixes to already-released steps go on a separate `fix/` branch, with the same note.
3. **Docs before code.** Before starting a step, re-read its doc. If it has **Open
   questions**, ask the owner and record the answers in the doc before writing code.
4. **Docs after code.** When a step is done: update its status and Discoveries, update
   `docs/architecture.md` if structure changed, update `docs/roadmap.md`, update
   `docs/dependencies.md` for any new crate, update `CHANGELOG.md`.
5. **Log from the beginning.** Every new subsystem gets `tracing` spans/events as it is
   written, not later (see `docs/conventions.md`).
6. **No new dependency without recording it** in `docs/dependencies.md` (purpose + crate).

## Hard architecture rules
- No browser tech, ever (no Electron, no web views).
- Two crates: `linder-core` (no widgets, no GTK) and `linder-app` (GTK4).
- GIO's file/I-O types (`File`, `FileInfo`, `FileMonitor`, `Volume`, `VolumeMonitor`, `AppInfo`,
  `gio::Error`, ...) appear ONLY inside `linder-core::backend::gio`. They never appear in the
  core's public API and never in `linder-app` logic. The backend must stay swappable.
  (The app may use `gio::ListStore`/`GListModel` and `gio::Application`, which come with GTK,
  but never to touch files, volumes or apps.)
- Core API identity type is `Location` (raw bytes, not `String`, not `PathBuf`). v1 supports
  local paths, mounted volumes and trash only.
- Core is async and runtime-agnostic (`futures` only). No tokio in core. The app drives
  futures on the glib main context. Core never spawns threads itself; the app injects a
  blocking-task pool.
- Core owns sorting, filtering, hidden-file logic and type-to-select. It emits ordered
  change events (insert/remove/update at index). The app only mirrors them into list models.
- Errors: typed `CoreError` enum (`thiserror`). The backend maps `gio::Error` into it. The UI
  never matches on `gio::Error`.
- Previews and thumbnails only ever read regular files (never FIFOs, sockets, devices).
  Navigation tracks canonical paths and refuses symlink cycles.
- All user-facing strings go through gettext from the first commit.
- Paths are user data: log them only at `debug`/`trace`, never at `info` or above.
- Do not read or write outside `$XDG_*` dirs for config, state, cache.

## Git
- Semantic Versioning. Start at `0.0.1`. `0.1.0` is the first early release. One roadmap
  step = one release tag `vX.Y.Z`.
- One branch per feature: `feat/<slug>`, `fix/<slug>`, `docs/<slug>`, `refactor/<slug>`,
  `test/<slug>`, `chore/<slug>`.
- Conventional Commits: `feat(core): ...`, `fix(app): ...`. Squash-merge into protected `main`;
  the PR title is the squash commit and must follow Conventional Commits.
- Never push to `main` directly.

## Commands
```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p linder-app -- --debug
```

## Definition of done (every step)
- Acceptance criteria in the step doc all met
- fmt, clippy (`-D warnings`) and tests green locally and in CI
- Backend contract tests pass for every backend implementation
- Logging present for the new code, strings wrapped for translation
- Docs updated (rule 4) and Discoveries recorded
- Version bumped, `CHANGELOG.md` updated, tag created

## Do not
- Implement drag-and-drop, Spotlight-like search, Quick Look, tags, undo, or network/MTP
  locations before their roadmap step.
- Add libadwaita, tokio, or any web technology.
- Silently change a decision. Supersede it in `docs/decisions.md`.
