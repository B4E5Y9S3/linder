# Settings

`settings.toml` lives in `$XDG_CONFIG_HOME/io.github.B4E5Y9S3.Linder/` and is edited by you; Linder never writes it
(D-043). Use "Settings File…" in the view-options menu to create it with every option commented out.
Changes apply about 300 ms after you save, in every window (D-044). Each value is checked on its own: a wrong one is
replaced by its default and named in a banner at the top of the window and in the log. A file that is not valid TOML
leaves the settings in use as they are (at startup: the defaults).

| Setting | Values | Default |
|---|---|---|
| `[view] sort` | `"name"`, `"kind"`, `"modified"`, `"size"` | `"name"` |
| `[view] sort_descending` | `true`, `false` | `false` |
| `[view] folders_first` | `true`, `false` | `true` |
| `[view] show_hidden` | `true`, `false` | `false` |
| `[view] column_width` | 160 to 600 | `240` |
| `[appearance] icon_theme` | `"bundled"` (WhiteSur), `"system"` | `"bundled"` |
| `[appearance] animations` | `true`, `false` (GTK's own animation setting turns them off too) | `true` |
| `[session] restore` | `true`, `false` | `true` |
| `[terminal] command` | a command, arguments allowed | none: `$LINDER_TERMINAL`, this, `$TERMINAL`, then a search of `PATH` |

The view options in the header (Sort By, Descending, Folders First, Show Hidden Files) change the window until it
closes (D-045). When `[view]` changes in the file, its new values replace them.

## Keys

`[keys]` maps an action to a key or a list of keys in GTK accelerator form (`"F2"`, `"<Ctrl>r"`,
`["Menu", "<Shift>F10"]`). Key names are GDK's (`Delete`, `Return`, `F2`, `Left`). An empty list removes the keys.
If anything in `[keys]` is wrong (an unknown action, a key GTK does not know, two actions on one key) none of it is
applied: the bindings in use stay, and the banner says why.

| Action | Default |
|---|---|
| `column_next` | `Right` |
| `column_previous` | `Left` |
| `back` | `<Alt>Left` |
| `forward` | `<Alt>Right` |
| `open` | `Return` |
| `rename` | `F2` |
| `trash` | `Delete` |
| `delete_permanently` | `<Shift>Delete` |
| `new_folder` | `<Ctrl><Shift>n` |
| `copy` | `<Ctrl>c` |
| `cut` | `<Ctrl>x` |
| `paste` | `<Ctrl>v` |
| `duplicate` | `<Ctrl>d` |
| `toggle_hidden` | `<Ctrl>h` |
| `context_menu` | `Menu`, `<Shift>F10` |
| `new_tab` | `<Ctrl>t` |
| `close_tab` | `<Ctrl>w` |
| `next_tab` | `<Ctrl>Tab`, `<Ctrl>Page_Down` |
| `previous_tab` | `<Ctrl><Shift>Tab`, `<Ctrl>Page_Up` |
| `tab_1` to `tab_9` | `<Alt>1` to `<Alt>9` |
| `switch_pane` | `F6` |
| `edit_location` | `<Ctrl>l` |
| `quick_look` | `space` |
| `undo` | `<Ctrl>z` |
| `redo` | `<Ctrl><Shift>z` |
| `search` | `<Ctrl>f` |

Up, Down, type-ahead and the keys of the selection (Shift+arrows, Ctrl+A) belong to the list and are not configurable.

## What Linder writes

`state.toml` in `$XDG_STATE_HOME/io.github.B4E5Y9S3.Linder/`: the pinned folders, the window size and maximized state, and the tabs of the
last window you closed (each tab's open columns and selected file) for `[session] restore`. It is written when pins change and when a window closes.
The pins of an older `settings.toml` are copied there once.
