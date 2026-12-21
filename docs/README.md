# Linder documentation index

| Doc | What it is |
|---|---|
| [keybindings.md](keybindings.md) | Current keys |
| [roadmap.md](roadmap.md) | Ordered release steps (0.0.1 → 0.1.0) with status |
| [architecture.md](architecture.md) | Crates, modules, data flow, threading model |
| [decisions.md](decisions.md) | Append-only decision log (ADR style). Settled choices and why |
| [conventions.md](conventions.md) | Git, commits, versioning, errors, logging, i18n, CI, testing |
| [dependencies.md](dependencies.md) | Every crate we use and why |
| [settings.md](settings.md) | Every setting and key action, with defaults |
| [known-issues.md](known-issues.md) | What is rough, missing or untried as of the latest release |
| [performance.md](performance.md) | Large-folder measurements and targets |
| [accessibility-checklist.md](accessibility-checklist.md) | Keyboard walkthrough and the Orca checks |
| [steps/](steps/) | One doc per roadmap step: scope, acceptance criteria, discoveries |

## Rules for these docs
- `decisions.md` is append-only. To change a decision, add a new entry that supersedes it.
- Step docs have a **Discoveries** section. Anything relevant that comes up while building
  goes there, dated, instead of reworking finished steps.
- Keep docs short and true. Update them in the same PR as the code.
