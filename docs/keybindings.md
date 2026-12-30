# Keybindings (current)

Finder-inspired, adapted to Linux (D-015, D-025). Every action here except the list's own keys can be rebound, live, in `settings.toml` (see [settings.md](settings.md)).

| Key | Action |
|---|---|
| Up / Down | Move the selection in the focused column |
| Right | Move into the selected folder (selects its first item). Does nothing on a file |
| Enter | Same as Right for folders; opens a file with its default application |
| F2 | Rename in place (Enter applies, Escape cancels) |
| Ctrl+Shift+N | New folder in the deepest open folder |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy, cut, paste (into the deepest open folder) |
| Ctrl+D | Duplicate |
| Alt+Left / Alt+Right | Back / forward in history |
| Ctrl+T / Ctrl+W | New tab / close tab |
| Ctrl+Tab, Ctrl+PageDown / Ctrl+Shift+Tab, Ctrl+PageUp | Next / previous tab |
| Alt+1 to Alt+9 | Go to tab 1 to 9 |
| F6 | Move focus between the sidebar and the columns |
| Ctrl+F | Search by name below the current folder; Esc returns |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo the last file operation |
| Space | Quick Look; arrows move to the next file, Space or Esc closes |
| Ctrl+L, or a click on empty space in the path bar | Type a path; Tab completes, Enter goes, Esc leaves |
| Ctrl / Shift while dragging | Copy / move, instead of the default (move on one drive, copy across) |
| Shift+click, Ctrl+click, Shift+arrows, Ctrl+A | Select several items in a column |
| Delete | Move to the Trash (in the Trash: delete immediately, after asking) |
| Shift+Delete | Delete immediately, after asking |
| Menu, Shift+F10 | Context menu of the selected item or column |
| Left | Move focus to the parent column (the child column stays open) |
| Alt+Left / Alt+Right | Back / forward through the places you visited |
| Ctrl+H | Show or hide hidden files, in every column |
| Any letter, digit or symbol | Type-to-select: jump to the first name starting with what you typed (restarts after a one-second pause) |

Mouse: click a row to select it (a folder opens in a new column to the right); drag the thin handle at the
right edge of a column to resize it (160 to 600 px).

Sidebar and path bar: click a sidebar item to show that folder as the first column; click a path-bar segment to
jump to that folder. Right-click an item or empty column space for its menu; double-click opens a file; right-click a
pinned folder in the sidebar to remove it.
