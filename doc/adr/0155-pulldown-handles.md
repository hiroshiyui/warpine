# ADR-0155: Pull-down menus have handles of their own

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

In the PM Reference, an item with a submenu names the submenu's window in `MENUITEM.hwndSubMenu`.
Programs get it with `MM_QUERYITEM` and send item messages to it.
That is how a program adds, removes or renames items in one pull-down at run time, for example a File menu's recent files.

Warpine's pull-downs are not windows: an item's submenu is its `children` list. Until now `MM_QUERYITEM` gave the menu's own handle as `hwndSubMenu`.
A program could still reach the pull-down's items through `fIncludeSubmenus`, but `MM_INSERTITEM` and `MM_QUERYITEMCOUNT` sent to that handle acted on the menu bar.
Inserted items landed in the bar, and the Text Editor needed fixed placeholders for its recent files (ADR-0148 addendum).

Making pull-downs real windows would change how menus are drawn and how they take input (`pm_menubar.rs`, the renderer). That is far more than the item messages need.

## Decision

1. **A handle for each pull-down.** `MM_QUERYITEM` on an item with a submenu gives the handle of an invisible `#Menu` window that stands for that submenu.
   - The window is made the first time it is asked for, as a child of the menu (`WindowManager::pulldown_handle`), so it is destroyed with the menu.
   - It records `pulldown_of: (menu, item id)`, has the item's id as its window id, and is never drawn.
   - The same item always gives the same handle. A cascade's handle refers to the same menu window.
2. **Item messages sent to it act on the submenu's items.**
   These are `MM_QUERYITEMCOUNT`, `MM_ISITEMVALID`, the attribute and text messages, `MM_ITEMPOSITIONFROMID` / `MM_ITEMIDFROMPOSITION`, `MM_QUERYITEM`, `MM_INSERTITEM`, `MM_DELETEITEM` / `MM_REMOVEITEM`, `MM_SETITEM` and `MM_SETITEMHANDLE`.
   They go through `menu_list` / `menu_list_mut`, which find the item in its menu by id at any depth. The menu bar is not changed.
3. **What stays with the menu.** The menu window still holds the items, the drawing and the menu mode. `MM_SELECTITEM`, `MM_QUERYSELITEMID` and `MM_QUERYITEMRECT` sent to a handle act on its menu, finding the item at any depth.
4. **Conditional cascades.** A program sets `MS_CONDITIONALCASCADE` on the handle (`WinSetWindowBits(hwndSubMenu, QWL_STYLE, …)`).
   So `MM_SETDEFAULTITEMID` and `MM_QUERYDEFAULTITEMID` check the style of the window they are sent to.
   The menu keeps one default, as before, and its cascades follow the style when the menu or one of its handles has it (`menu_cascade_style`).
5. **Copying a submenu.** `MM_INSERTITEM` / `MM_SETITEM` with a handle in `hwndSubMenu` copy that pull-down's items, as they copy a menu window's.
6. **When the item is gone,** its handle holds nothing: counts are 0 and inserts fail with `MIT_ERROR`.

## Consequences

- Programs can build and change pull-downs through `hwndSubMenu`, as the reference describes. The Text Editor inserts its recent files after Save as, with no placeholders.
- `samples/pm_menukey_test` inserts and deletes an item through the Edit pull-down's handle. Unit tests cover the counts, insertion, deletion and a deleted item.
- A handle is a window record of the process, at most one per submenu item that was asked about.
- **Warpine's own (unverified):** handles made on demand as children of the menu, never drawn; a handle answering for its item at any depth of its menu; one conditional-cascade default per menu; an empty handle after its item is deleted.

## Addendum (2026-12-03): bounds

The code review of 2026-12-03 found two ways to misuse the handles:
- copying a menu into its own pull-down (`MM_INSERTITEM` to a handle, with the menu as `hwndSubMenu`) doubled the menu on each call;
- copying small menus into ever deeper pull-downs nested without end.

Now:
- `hwndSubMenu` may not be the menu itself or one of its handles.
- An insert or set that would make the menu deeper than 16 levels (`MAX_MENU_DEPTH`, the resource limit) or larger than 4096 items (`MAX_MENU_ITEMS`) fails (`MIT_ERROR`, FALSE).
- A handle whose item is deleted, or loses its submenu, is destroyed (`prune_pulldown_handles`).
- `WinPopupMenu` given a handle pops up that pull-down's items.

**Unverified:** the limits.

## Addendum 2026-12-30: a menu given is the submenu (ADR-0249)

Decision 5 no longer holds in general: a menu window given as `hwndSubMenu` is not copied, it becomes the submenu.
- What the program changes in it later shows. `MM_QUERYITEM` gives its handle back, `MM_REMOVEITEM` leaves it to the program, `MM_DELETEITEM` destroys it.
- A submenu stays while its item does, also empty, so that `WM_INITMENU` can fill it.
- An item without a submenu is a command, on the menu bar too.

**Still copied (unverified):** a menu that is another item's submenu already, and one for an item whose id occurs twice in the menu.
