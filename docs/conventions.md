# Conventions

## Versioning
- Semantic Versioning (semver.org). First version `0.0.1`. `0.1.0` is the first early release.
- Pre-1.0: anything may change between minor versions.
- One roadmap step = one version = one tag `vX.Y.Z`. The release PR bumps the workspace version
  and updates `CHANGELOG.md`.

## Git
- `main` is protected: no direct pushes, CI must pass.
- One branch per feature: `feat/<slug>`, `fix/<slug>`, `docs/<slug>`, `refactor/<slug>`,
  `test/<slug>`, `chore/<slug>`.
- Conventional Commits: `type(scope): subject`. Types: feat, fix, docs, refactor, test, chore,
  perf, ci. Scopes: core, app, ci, docs, assets, deps.
- Squash-merge; the PR title becomes the commit and must follow Conventional Commits (CI checks).
- Breaking changes (even pre-1.0): `!` after the type and a `BREAKING CHANGE:` footer.

## CI (GitHub Actions, every PR)
1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. PR-title check for Conventional Commits
GTK4 development packages must be installed in the CI image.

## Testing
- Core is tested without a display, using `tempfile` directories and the fake backend.
- **Backend contract tests:** one shared suite in `linder-core` that every `Backend` impl must pass
  (listing, ordering inputs, watch events, errors mapping, trash, copy/move). Adding a backend =
  running this suite against it.
- The UI layer gets smoke tests only; logic belongs in core where it can be tested.

## Errors
- `CoreError` (`thiserror`) is the only error type crossing the core's public API.
- Backends convert native errors (`gio::Error`, `io::Error`) into it at the boundary.
- UI: transient errors show inline in the affected column; operation errors show on the job
  (with retry). The app never matches on `gio::Error`.

## Logging (`tracing`)
- From the first commit. Every subsystem logs as it is written.
- Targets: stderr plus rolling files in `$XDG_STATE_HOME/io.github.B4E5Y9S3.Linder/logs/`.
- Control: env var (`LINDER_LOG`, filter syntax, targets `linder` and `linder_core`) and `--debug` flag (sets debug level).
- Spans with an operation id around: directory listings, previews/thumbnails, file operations.
- Levels: `error` = something broke for the user; `warn` = recovered; `info` = lifecycle events
  and counts; `debug`/`trace` = detail.
- **Privacy:** file paths and names only at `debug`/`trace`. Never at `info` or above.

## i18n and a11y
- Every user-facing string goes through the gettext wrapper from the first commit.
- `CoreError`'s `Display` is for logs (English). The app maps error kinds to translated messages.
- Use standard GTK widgets for lists so accessibility works; set roles/labels on custom widgets.
- Everything must be operable by keyboard alone.

## Code style
- `rustfmt` defaults. `clippy` clean with `-D warnings`.
- SPDX header in every source file: `// SPDX-License-Identifier: GPL-3.0-or-later`.
- Public items in `linder-core` have doc comments.
- No `unwrap()`/`expect()` outside tests except for provable invariants (comment why).

## Standard definition of done
See "Definition of done" in `CLAUDE.md`. Each step doc adds its own acceptance criteria.
