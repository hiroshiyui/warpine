# ADR-0192: The Workplace Shell's Trash Bin, LaunchPad and Task Bar

- **Status:** Accepted (2026-12-11; the maintainer's decisions: one trash per drive, deleting for good only through the Trash Bin, a top-edge Task Bar beside the LaunchPad).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0129 (the Workplace classes: delete moves to the trash), ADR-0162 / ADR-0190 (the shell's desktop session: the Task Bar), ADR-0052 (the desktop protocol: a topmost bar and a work area).
- **Sources:** own design. OS/2 Warp has a LaunchPad (a floating bar of object buttons), Warp 4 a task bar at a screen edge, and Windows a Recycle Bin. Warpine follows these ideas, not their code, names of products or artwork. The user-facing names are "Trash Bin", "LaunchPad" and "Task Bar", drawn in the Warp 3/4 look (ADR-0157).

## Context

Deleting a Workplace object deletes it for good. `wpDelete` goes to `wpFree`, which removes the file (`DosDelete`) or the object's record, and nothing asks first. OS/2's Shredder works the same way, and the maintainer does not want that: a careless drop loses work.

The shell has no launcher besides folders, and no task switcher besides the Ctrl+Esc pop-up. The switch list is session-wide (the desktop server), and the shell, being unconfined, may act on other programs' windows (`pm_remote.rs`).

Nothing keeps a window on top of others or reserves a strip of the screen. Only the bottom-most desktop frame exists (ADR-0190).

## Decision

1. **A Trash Bin, one per drive.**
   - **Where items go.** Each drive keeps deleted items in a hidden directory at its root, `X:\Trash Bin`, made on first use.
   - **How an item gets there.** It is renamed into it, never copied, under a unique name, and an EA `WARPINE.TRASHORIGIN` records its origin: original path, title, time and deleting folder.
   - **Abstract objects.** Programs, shadows and notes go to a `WrpWPS:Trash` record in the user profile instead of being freed.
   - **The desktop object.** `<WP_TRASH>`, class `WPTrashBin`, a `WPFolder` subclass, is drive C:'s Trash Bin folder; `WPSHELL /DESKTOP` puts a shadow of it on the desktop. It shows every drive's trash and the trashed abstract objects as one folder; `user-trash` and `user-trash-full` are its icons; it accepts drops; its details show the origin and the date.
   - **Restore** puts an item back at its origin, numbering a taken name.
2. **Delete moves to the Trash Bin; only the Trash deletes for good.**
   - The menus' Delete, Selected → Delete, and drops on the Trash Bin move an object there (`wrp_wps_trash_object`). An object that can never be stored (a transient one) or whose style forbids moves is deleted as before.
   - Deleting inside the Trash Bin, or **Empty Trash Bin…**, deletes for good, after a confirmation that names what goes, with No as the default button.
   - There is no Shredder object. `wpFree`, `WinDestroyObject` and a program's own `DosDelete` keep their documented, immediate effect: they are program interfaces, not the user's.
3. **A LaunchPad**: `WPLaunchPad`, `<WP_LAUNCHPAD>`.
   - **The bar.** A small floating frame with a row of object buttons, kept in the object's state with its position and orientation. A click opens the object; a drop adds a button, or, onto a program's button, starts it with the dropped file.
   - **Dock-like.** A program button whose program runs (by its executable, against the switch list) shows a running mark, and a click switches to the running program instead of starting another.
4. **A Task Bar at the top edge** (`WPSHELL /DESKTOP`; `/NOTASKBAR` leaves it out). It is a chromeless frame across the top. Left to right it holds:
   - a **Warpine** menu (programs, packages, the Drives folder, the Trash Bin, Shut down);
   - a **Window List** button;
   - one button per switch-list entry (a click switches or minimizes; a pop-up offers Restore, Minimize and Close);
   - a clock.

   Ctrl+Esc shows its Window List.
5. **Host support for the bar.**
   - **`WrpSetTaskbarWindow(hwndFrame, edge, thickness)`** (WARPINE.39) is the installed shell's alone, as `WrpSetDesktopWindow` is. The window manager and the desktop server keep that frame above every other (protocol 21, `Update::taskbar`; protocol 22 names it to every program with the work area, so that Ctrl+Esc anywhere posts `WM_WRPWINDOWLIST` to it).
   - **A session work area.** The screen less the bar's strip is shared by the server (`ServerMsg::WorkArea`), so maximized frames, minimized icons and default positions stay clear of it.
   - **Switch-list notices.** `ServerMsg::SwitchChanged` becomes `WM_WRPSWITCHCHANGED`, posted to the registered bar, so it need not poll.

## Consequences

- An accidental delete can be undone until the Trash Bin is emptied, at the cost of disk space kept in `Trash Bin` directories.
- `wpDelete` from a program keeps deleting at once, as the WPS Programming Reference documents it; only the user's Delete goes to the Trash Bin.
- The Task Bar and the work area change where maximized windows go, session-wide.

## Warpine's choices (unverified)

- The trash directory's name `Trash Bin` and its EA `WARPINE.TRASHORIGIN`.
- The `WrpWPS:Trash` profile records.
- No Shredder object.
- Restore numbering a taken name.
- The LaunchPad's default buttons, and a running program matched by its executable path; its frame without a title bar (a thin border, a grip to drag it by, its place kept), first centred near the bottom of the screen.
- The Task Bar at the top, one row high, its menu's contents, and Ctrl+Esc going to it.
- The work area's sharing by the desktop server.
- Ctrl+Esc's `WM_WRPWINDOWLIST` (0x0FB6) and the bar made active to take the menu's keys; the desktop's view sized to leave the bar's strip, set before the desktop opens (`wrp_wps_set_desktop_inset`), so its icons are laid out below it.
