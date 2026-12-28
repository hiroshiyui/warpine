# ADR-0192: The Workplace Shell's Trash Bin, LaunchPad and Task Bar

- **Status:** Accepted (2026-12-11; the maintainer's decisions: one trash per drive, deleting for good only through the Trash Bin, a top-edge Task Bar beside the LaunchPad).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0129 (the Workplace classes: delete moves to the trash), ADR-0162 / ADR-0190 (the shell's desktop session: the Task Bar), ADR-0052 (the desktop protocol: a topmost bar and a work area).
- **Sources:** own design. OS/2 Warp has a LaunchPad (a floating bar of object buttons), Warp 4 a task bar at a screen edge, and Windows a Recycle Bin.
  Warpine follows these ideas, not their code, names of products or artwork.
  The user-facing names are "Trash Bin", "LaunchPad" and "Task Bar", drawn in the Warp 3/4 look (ADR-0157).

## Context

Deleting a Workplace object deletes it for good.
`wpDelete` goes to `wpFree`, which removes the file (`DosDelete`) or the object's record, and nothing asks first.
OS/2's Shredder works the same way, and the maintainer does not want that: a careless drop loses work.

The shell has no launcher besides folders, and no task switcher besides the Ctrl+Esc pop-up. The switch list is session-wide (the desktop server), and the shell, being unconfined, may act on other programs' windows (`pm_remote.rs`).

Nothing keeps a window on top of others or reserves a strip of the screen. Only the bottom-most desktop frame exists (ADR-0190).

## Decision

1. **A Trash Bin, one per drive.**
   - **Where items go.** Each drive keeps deleted items in a hidden directory at its root, `X:\Trash Bin`, made on first use.
   - **How an item gets there.** It is renamed into it, never copied, under a unique name, and an EA `WARPINE.TRASHORIGIN` records its origin: original path, title, time and deleting folder.
   - **Abstract objects.** Programs, shadows and notes go to a `WrpWPS:Trash` record in the user profile instead of being freed.
   - **The desktop object.**
     `<WP_TRASH>`, class `WPTrashBin`, a `WPFolder` subclass, is drive C:'s Trash Bin folder; `WPSHELL /DESKTOP` puts a shadow of it on the desktop.
     It shows every drive's trash and the trashed abstract objects as one folder; `user-trash` and `user-trash-full` are its icons; it accepts drops; its details show the origin and the date.
   - **Restore** puts an item back at its origin, numbering a taken name.
2. **Delete moves to the Trash Bin; only the Trash deletes for good.**
   - The menus' Delete, Selected → Delete, and drops on the Trash Bin move an object there (`wrp_wps_trash_object`). An object that can never be stored (a transient one) or whose style forbids moves is deleted as before.
   - Deleting inside the Trash Bin, or **Empty Trash Bin…**, deletes for good, after a confirmation that names what goes, with No as the default button.
   - There is no Shredder object. `wpFree`, `WinDestroyObject` and a program's own `DosDelete` keep their documented, immediate effect: they are program interfaces, not the user's.
3. **A LaunchPad**: `WPLaunchPad`, `<WP_LAUNCHPAD>`.
   - **The bar.** A small floating frame with a row of object buttons, kept in the object's state with its position and orientation.
     A click opens the object; a drop adds a button, or, onto a program's button, starts it with the dropped file.
   - **Dock-like.** A program button whose program runs (by its executable, against the switch list) shows a running mark, and a click switches to the running program instead of starting another.
4. **A Task Bar at the top edge** (`WPSHELL /DESKTOP`; `/NOTASKBAR` leaves it out). It is a chromeless frame across the top. Left to right it holds:
   - a **Warpine** menu (programs, packages, the Drives folder, the Trash Bin, Shut down);
   - a **Window List** button;
   - one button per switch-list entry (a click switches or minimizes; a pop-up offers Restore, Minimize and Close);
   - a clock.

   Ctrl+Esc shows its Window List.
5. **Host support for the bar.**
   - **`WrpSetTaskbarWindow(hwndFrame, edge, thickness)`** (WARPINE.39) is the installed shell's alone, as `WrpSetDesktopWindow` is.
     The window manager and the desktop server keep that frame above every other (protocol 21, `Update::taskbar`; protocol 22 names it to every program with the work area, so that Ctrl+Esc anywhere posts `WM_WRPWINDOWLIST` to it).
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

## Addendum (2026-12-12): the Warpine button's typeface

The Task Bar's Warpine button draws its label in IBM Plex Serif Bold Italic, one of the embedded Plex faces, through a logical font (`GpiCreateLogFont`, face `IBM Plex Serif Bold Italic`, 16 pels), which marks it as the session's own menu beside the other buttons in the system font (the user's choice).
Where the font cannot be made, the label falls back to the system font.

## Addendum (2026-12-13): the bar's menus hang below it; saved icons come out from under it (round five, S2)

- **Menus below the bar.**
  The Task Bar's menus (the Warpine menu, the Window List, a program button's menu) opened over the bar, kept on the screen, as `WinPopupMenu` places a menu's lower-left corner at the point given and the bar could not know a menu's height before it showed.
  A pop-up menu window (a menu on the desktop, not a frame's menu bar) now takes the size the GUI draws it at as its items go in (`WindowManager::size_popup_menu` from `MM_INSERTITEM`, measured by `popup_menu::popup_extent`), as PM's menus format themselves, so `WinQueryWindowPos` gives it;
  the bar (`taskbar.c`'s `popup_below`) places each menu that height below its bottom edge, so it hangs from the bar.
- **Saved desktop icons under the bar.**
  A desktop icon whose saved position (`.ICONPOS`) was taken before the bar took its strip at the top lay above the desktop view's container, out of sight:
  when the desktop view places its icons, one whose cell (48 pels) reaches past the container's top is moved down into it, and the positions are stored again, so this happens once.
  Icons the container placed itself are left as it placed them.
- **Warpine's own (unverified):** a pop-up menu window's size as Warpine draws it (OS/2's own measures are not public); the 48-pel cell height kept clear of the view's top.
- **Tests:**
  `pm_menuitems.rs`'s `a_popup_menu_window_takes_its_drawn_size`; `gui_the_shells_task_bar_lists_the_programs` now finds the Window List below the bar (its picture looked at).
  The icons' move has no test of its own (it needs a saved `.ICONPOS` on the shell's Desktop folder); the shell tests show it leaves icons the container placed where they were.

## Addendum (2026-12-13): the LaunchPad's drawers, and drops on a program's button (round six)

- **Drawers.**
  Each LaunchPad button has a drawer, a column of up to eight objects (`DRAWER_MAX`) opening above the button from a small arrow over its icon, in an 8-pel strip the bar gains above its buttons (pointing up while closed, down while open).
  Warp 4's LaunchPad has drawers; their look, size and placement here are Warpine's own.
  An object dropped on a button's arrow, or on the open drawer, goes in it; a click on a drawer's object opens it (its default view) and closes the drawer; Esc, another drawer's arrow, a click on a button, or the bar's end closes it; button 2 on a drawer's object offers Remove from drawer.
  Removing a button takes its drawer with it.
- **Kept with the state** in a record of their own (`WPLaunchPad` key 3): a version (1), then each button's count and handles.
  A LaunchPad saved before has no such record and so empty drawers; another version, or a count past a drawer's size or past the record, ends the reading (stored data is untrusted, ADR-0191).
- **Methods** (Warpine's own, appended to the release order): `wpAddToDrawer(ulButton, Object)`, `wpRemoveFromDrawer(ulButton, ulIndex)`, `wpQueryDrawerObjects(ulButton, pulHandles, cMax)`.
- **A file dropped on a program object's button** starts the program with it:
  the bar hands the drag-over and the drop to the program object (`wpDragOver` / `wpDrop`, which start it with the file's name, ADR-0129), as a drop on the object itself does.
  A drop on any other button, or between buttons, adds a button as before.
- **Warpine's own (unverified):** the drawer's look and placement, its eight objects, the arrow strip, the record's layout.
- **Tests:** `wps_object_test`'s LaunchPad group:
  a drawer's objects added, refused, removed, saved and read back, junk records; the arrow's click opening the drawer above the bar and Esc closing it; an object dropped on the arrow going into the drawer; a file dropped on a program's button starting it (460 checks, normal and checked, GCC and clang).


## Addendum 2026-12-13: the logo on the Warpine button

- **Decision** (the maintainer's):
  the Task Bar's Warpine button shows Warpine's logo (`doc/warpine_logo.png`, the maintainer's art, CC-BY-SA-4.0) as a picture instead of drawing its name in IBM Plex Serif Bold Italic, as WarpCenter's main button shows the "OS/2 Warp" wordmark ([os-museum.com's Warp 4 desktop](https://www.os-museum.com/os2warp4/o24desktop.gif), looked at for the look only).
- **How:**
  `assets/src/brand.sh` (ImageMagick, reproducible) cuts the trimmed logo to the button's inner height, 20 pels (76 × 20), into a picture whose soft edges are blended onto the default face (`SYSCLR_BUTTONMIDDLE`, 0xCCCCCC) and black elsewhere, and a mask white where the face shows; both are 24-bit bitmaps bound into `WPSHELL.EXE` (`apps/wpshell/wpshell.rc`, ids 100 / 101).
  The bar loads them at its first paint (`GpiLoadBitmap`) and blits them centred on the raised face, the mask `ROP_SRCAND` and then the picture `ROP_SRCPAINT`, so another scheme's face colour shows around the logo (only the edges' blend assumes the default grey).
  The drawn text stays as the fallback.
- **Elsewhere:**
  the same script cuts the mark (the seed alone, from its own drawing `doc/warpine_brand.png`, scaled in linear light) at 16–512 pels (`assets/brand/`), embedded at 32–128 for the host (`assets::set_window_icon` gives the desktop's and VIO windows their icon; the Workplace Shell's menu entry shows it), the README's wordmarks (one for light and dark themes alike:
  the logo's white outline keeps it readable on both), and the social preview.
- **Left:** at display scale 2 the button's picture is its pels enlarged (a 2× copy would need the program to know the scale).
- **Tests:** `gui_the_shells_task_bar_lists_the_programs` finds the seed's browns and the wordmark's dark grey on the button.

## Addendum (2026-12-16): the Window List window, round eight P6

**Context.** Ctrl+Esc (and a system menu's Window list) showed the Task Bar's Window List menu: the programs to switch to, and nothing else.
OS/2's Window List is a window of its own, from which a program is also hidden or closed and the windows tiled or cascaded.

**Decision.**
For `WM_WRPWINDOWLIST` the Shell opens the Window List window (`apps/wpshell/taskbar.c`, a dialog `ID_WINLIST` in `wpshell.rc`), centred on the screen, or fills it again and activates it when it is open:
a list box of the switch list's visible programs (`WinQuerySwitchList`, the Shell's own left out; refilled on `WM_WRPSWITCHCHANGED`, the selection kept), and the buttons Show (also Enter or a double click:
`WinSwitchToProgram`), Hide (`SWP_HIDE`), Close (`WM_CLOSE` posted), Tile (a grid of as many columns as the smallest square takes, filling the work area below the bar, the first at its top left) and Cascade (three quarters of the work area each, a title bar apart from the top left, starting again at the corner when one would leave the area); each frame is restored before it is placed.
Every button but Hide closes the window, as Esc does.
The Window List button on the bar keeps its menu, and without the Shell Warpine's own pop-up menu (`pm_switch.rs`) stays.

**Warpine's choices (unverified):** the window's layout and buttons, that it closes after an action, the tiling grid and the cascade's sizes, that minimized frames are restored to be arranged.

**Tests.** `gui_the_shells_task_bar_lists_the_programs`: Ctrl+Esc shows the window centred, Tile gives the program's frame the whole work area, Hide hides it so the desktop is reached again (the pictures looked at).
