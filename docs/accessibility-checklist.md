# Accessibility checklist

What was checked for 0.1.0, and what is left for someone with a screen reader. Orca could not be run during development.

## Done: keyboard-only walkthrough

Every v1 feature can be reached without a pointer. **F6** moves between the sidebar and the columns; **Tab** and
**Shift+Tab** move through the header buttons, tab strip, banner and the rest; the lists use the arrow keys.

| Feature | Keys |
|---|---|
| Move around the columns | Up, Down, Right (open folder), Left (back one column), Enter, Alt+Left, Alt+Right |
| Select several | Shift+arrows, Ctrl+A (and Ctrl+arrows, Ctrl+Space) |
| Open, Open With, Open in New Tab, Add to Sidebar, everything in the context menu | Menu key or Shift+F10 on a row or on empty space |
| Rename, New Folder, Trash, Delete, Duplicate | F2, Ctrl+Shift+N, Delete, Shift+Delete, Ctrl+D |
| Copy, cut, paste | Ctrl+C, Ctrl+X, Ctrl+V |
| Conflict dialog, confirmations, Open With chooser | Tab, Enter, Escape (all standard dialogs) |
| Progress panel (cancel, retry, dismiss) | Tab to the progress button, Enter; the buttons are in the popover |
| Tabs | Ctrl+T, Ctrl+W, Ctrl+Tab and Ctrl+Shift+Tab, Ctrl+PageUp and PageDown, Alt+1 to Alt+9 |
| Sidebar items, Remove from Sidebar, eject | Down and Enter; Menu key on a row; Tab to the eject button |
| View options, Settings File | Tab to the view button, Enter |
| Settings banner | Tab to Dismiss |
| Hidden files | Ctrl+H |

Fixed along the way: the sidebar's menu (Remove from Sidebar) could only be opened with the mouse; it now opens with the Menu
key. Reaching the sidebar took two Shift+Tab presses; F6 now goes there directly.

## Done: names for screen readers

Icon-only buttons (back, forward, view options, progress, new tab, close tab, cancel, eject), the sidebar, the path bar, the
settings banner and each folder column (named "Contents of <folder>") have explicit accessible names.

## To do with Orca (please report what you find)

1. Start Orca, open Linder. Is the window title announced, and does it change with the folder?
2. Move through a column with the arrow keys. Is each row read with its name, and is "selected" announced?
3. Select several items. Is the count announced? (The preview shows "N items".)
4. Open a folder with Right. Is the new column announced ("Contents of ...")?
5. Open the progress panel during a copy. Are the title and the status read?
6. Provoke a conflict. Is the dialog read, including the two lines about the existing and new file?
7. Create a problem in `settings.toml`. Is the banner announced when it appears?
8. Rename with F2: is the text field announced, and is the error message (name taken) read?
9. Tabs: is the active tab announced when you switch?
10. Anything that is silent or confusing: note it.

Known gap: the banner and the progress panel are not live regions, so they may not announce themselves when they appear.
