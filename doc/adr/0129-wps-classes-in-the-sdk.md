# ADR-0129: The Workplace Shell classes are guest code in the SDK, built with somidl

- **Status:** Accepted; follows ADR-0127 (the WPS on SOM); extends ADR-0122 (somidl) and ADR-0072 (`somBuildClass`)
- **Amended by ADR-0162:** a Workplace Shell process (`WPSHELL.EXE`) holds the session's objects, and `libwps` also ships as `WPSCLS.DLL` (not yet implemented).
- **Date:** 2026-11-25
- **Sources:**
  - IBM's OS/2 Warp 4 Toolkit *Workplace Shell Programming Reference* (kept in `doc/references/`, cited only):
    the `WPObject` class (its description, method groups, setup keys and menu IDs) and the entries for the methods listed below; the `M_WPObject` class methods `wpclsNew`, `wpclsQueryTitle`, `wpclsQueryStyle`, `wpclsQueryDefaultView`, `wpclsInitData` and `wpclsUnInitData`.
  - The *System Object Model Programming Guide* for the `filestem` modifier.

## Context

ADR-0127 settled that the Workplace Shell is built on SOM. `WPObject` is the root of every Workplace class, with about 130 instance methods and 30 class methods. Programs subclass it in IDL and override its methods.

Warpine's root SOM classes (`SOMObject`, `SOMClass`, `SOMClassMgr`) are implemented in the host.
Their methods are API thunks, and every call to a method a program may override runs as a call chain. `WPObject`'s methods call one another all the time:
- `wpclsNew` calls `somNew` (which calls `wpInitData`), then `wpSetTitle`, then `wpSetupOnce` (which calls `wpSetup`);
- `wpSetup` calls `wpScanSetupString`, `wpSetTitle` and `wpSetStyle`;
- `wpDelete` calls `wpConfirmDelete`, then `wpFree`.

Each of these may be overridden. Written in the host, every such sequence would be a chain of host continuations.

## Decision

1. **`WPObject` and `M_WPObject` are guest code in the SDK.**
   - The class is declared in `sdk/include/wpobject.idl`, with stand-in OS/2 types in `wptypes.idl`.
   - It is implemented in C in `sdk/wps/wpobject.c`.
   - `make -C sdk` runs `somidl` on the IDL (bindings into `$(OS2_BUILD)/include`, which `OS2_CFLAGS` searches) and builds `libwps.a` when `somidl` is built (`make wps`). A program links `$(OS2_LIBWPS)` before `$(OS2_LIBC)`.
   - SOM's ordinary dispatch replaces host chains, the kernel needs no new code for the class, and `somidl` gets a real user.
   - The class lives in each program for now. A shared copy in a Workplace Shell process comes with the shell itself (`WinCreateObject` and the objects of the desktop).
2. **The first part of `WPObject`** follows the Reference's signatures, in the OIDL call style (no `Environment`):
   - **setup:** `wpInitData`, `wpUnInitData`, `wpSetup`, `wpSetupOnce`, `wpScanSetupString`;
   - **title, style, default view, object ID, errors:** `wpSetTitle` / `wpQueryTitle`, `wpSetStyle` / `wpQueryStyle`, `wpSetDefaultView` / `wpQueryDefaultView`, `wpSetObjectID` / `wpQueryObjectID`, `wpSetError` / `wpQueryError`;
   - **memory:** `wpAllocMem` / `wpFreeMem`;
   - **save and restore:** `wpSaveState` / `wpRestoreState`, `wpSaveString` / `Long` / `Data`, `wpRestoreString` / `Long` / `Data`, `wpSaveImmediate`, `wpSaveDeferred`;
   - **lifetime and locking:** `wpFree`, `wpDelete`, `wpConfirmDelete`, `wpIsObjectInitialized`, `wpLockObject`, `wpUnlockObject`, `wpIsLocked`, `wpQueryFolder`;
   - **class methods (`M_WPObject`):** `wpclsNew`, `wpclsQueryTitle`, `wpclsQueryStyle`, `wpclsQueryDefaultView`, `wpclsInitData`, `wpclsUnInitData`.
3. **Behaviour.**
   - `wpInitData` runs from `WPObject`'s `somDefaultInit` and `wpUnInitData` from its `somDestruct`, inside Warpine's initializer protocol (ADR-0122), so each runs exactly once whichever class's `somNew` or `somFree` is used.
     `wpclsInitData` runs from `M_WPObject`'s `somDefaultInit`.
   - `wpclsNew` refuses `WPObject` itself, since the Reference says no object of that class can be created. Otherwise it:
     - makes the object;
     - gives it a title, the class's title when none is given;
     - locks it when asked;
     - runs `wpSetupOnce`, freeing the object and returning NULL when that fails;
     - marks it initialized.
   - A new object's style is its class's `wpclsQueryStyle`.
   - `wpQueryDefaultView` gives the class's view while the object's own is `OPEN_DEFAULT`.
   - `wpSetup` handles `WPObject`'s keys `TITLE`, `OBJECTID`, `DEFAULTVIEW` and the style keys:
     - the style keys are `NOCOPY`, `NODELETE`, `NODRAG`, `NODROP`, `NOLINK`, `NOSHADOW`, `NOMOVE`, `NOPRINT`, `NORENAME`, `NOSETTINGS`, `NOTVISIBLE`, `TEMPLATE` and `LOCKEDINPLACE`, each `YES` or `NO`;
     - the keys for views, icons, help and menus are accepted but not used yet.
   - `wpScanSetupString` finds a key in a `KEY=value;…` string, reading `^;` as a semicolon. Its caller's buffer works like this:
     - with a NULL buffer, it gives only the size needed;
     - with a buffer too small, it returns FALSE and the size needed.
   - `wpSaveString` / `Long` / `Data` keep what they are given with the object, by class name and key, for `wpRestoreString` / `Long` / `Data`.
     `wpSaveImmediate` calls `wpSaveState`, and `wpSaveDeferred` saves at once. Writing to OS2.INI belongs to the storage classes (`WPAbstract`), which come later.
   - `wpAllocMem`'s blocks are freed with the object.
   - `wpDelete` calls `wpConfirmDelete`, which gives `NO_DELETE` for `OBJSTYLE_NODELETE` (there is no confirmation dialog yet), and then calls `wpFree`.
4. **somidl** gains two features:
   - an interface that is only declared forward (`interface WPFolder;`) is an object type (`WPFolder *`), declared as a `SOMObject` in the usage bindings;
   - a parent or metaclass from an included IDL file whose implementation names a `filestem` has its usage bindings included (`#include <wpobject.h>`, or `.xh` for C++), as SOM's generated headers include their parents'.

   A program includes `<os2.h>` before a WPS class's header, as the Reference's examples do (`wptypes.idl`'s types stand for os2.h's).
5. **The kernel's `somBuildClass`** runs the metaclass's own `somDefaultInit` on the new class object, without a control block and before `somClassReady`, when the metaclass overrides it.
   `somNew` on a metaclass already did this; `somBuildClass` made class objects without it, so a metaclass could not initialize its class objects, and `wpclsInitData` never ran.

## Consequences

- Programs built with GCC or clang and the SDK can subclass `WPObject` in IDL (`samples/wps_object_test`). Open Watcom-built programs cannot yet, as with every SOM class (the SOM samples are built by GCC or clang).
- The rest of `WPObject`, and `WPAbstract` / `WPTransient` / `WPFileSystem`, `WPFolder` and `WPDesktop`, are added the same way.
  They include views (`wpOpen`, `wpClose`, `wpViewObject`), icons, pop-up menus, settings notebooks, drag and drop, OS2.INI persistence, a process-wide object-ID registry (`wpclsQueryObject`) and `WinCreateObject`.
- These classes are not binary-compatible with IBM's: the release order, the constants' values and the instance data are Warpine's. Source-level compatibility is the goal (ADR-0123).

## Warpine's choices (unverified)

The following are Warpine's own choices, not verified against IBM's Workplace Shell:
- the method release order and the instance data;
- the values of the `OBJSTYLE_*`, `CLSSTYLE_*`, `OPEN_*` and `OK_DELETE` / `NO_DELETE` / `CANCEL_DELETE` constants, and `WP_MAX_TITLE`;
- setup keys matched without regard to case;
- `NOSHADOW` as `OBJSTYLE_NOLINK`;
- `DEFAULTVIEW=<digit>` as `OPEN_USER` plus the digit;
- an object ID being `<NAME>`;
- `wpclsNew` refusing `WPObject`, and its order of steps;
- `wpclsQueryTitle` defaulting to the class name;
- `wpclsQueryStyle` defaulting to 0;
- `wpclsQueryDefaultView` defaulting to `OPEN_SETTINGS`;
- the save calls keeping their data with the object, a restore of another kind failing, and the buffer-size rules;
- `wpSaveDeferred` saving at once;
- `wpDelete` without a dialog;
- `wpclsInitData` called from `M_WPObject`'s `somDefaultInit`;
- `somBuildClass` initializing the class object after building it.

## Addendum (2026-11-25): WPAbstract and the user profile

- **`WPAbstract` / `M_WPAbstract`** (`sdk/include/wpabstract.idl`, `sdk/wps/wpabstract.c`) store their objects in the user profile (OS2.INI) through `PrfWriteProfileData`.
  The Reference describes `WPAbstract` as the storage class for such objects but does not give its format, so the format is Warpine's own:
  - application `WrpWPS:Objects` holds the records, each under its handle as eight hex digits;
  - a record is a magic number, a version, the class name and the object's saved values (`wpSaveString` / `Long` / `Data`), one class name, key, kind and data after another;
  - application `WrpWPS:ObjectIDs` maps an object ID to its handle;
  - `WrpWPS:Handles` / `Next` holds the next handle to give, from `0x00020001`;
  - `sdk/wps/wpsint.h` and `pm_winutil.rs` name these the same.
- **Lifetime of a stored object:**
  - it is written when `wpclsNew` has made it, and again whenever `wpSaveImmediate` runs;
  - `WPObject`'s setters (`wpSetTitle`, `wpSetStyle`, `wpSetDefaultView`, `wpSetObjectID`) call `wpSaveDeferred` once the object is initialized, as the Reference says;
  - `wpFree` removes the record and its ID, while `somFree` only makes the object dormant.
  - An object ID names one stored object: `wpSetObjectID` refuses an ID that another stored object has, so `wpclsNew` with such an ID returns NULL.
- **`WPObject`'s own state:** its `wpSaveState` saves its title, style, default view and object ID (class `WPObject`, keys 1–4). Its `wpRestoreState` restores them through the setters, which save nothing while it does.
- **Handles:**
  - `wpQueryHandle` gives a stored object's handle; an object without storage has none.
  - `M_WPObject::wpclsQueryObject(handle)` gives the awake object first (a list per process), else it wakes the stored one:
    it finds its class by name, which must be registered and descend from `WPAbstract`; makes the object; puts its saved values back; then calls `wpRestoreState`.
  - `WinQueryObject(id)` (PMWP 252, Open Watcom's ordinal) is a host call. It reads the ID map and returns the handle while the record exists, else NULLHANDLE.
- **Method order in C:** a program makes its classes (`<Class>NewClass`) before it calls a class method such as `_wpclsNew( _Card, … )`.
  C leaves open whether the method's token or the class object is read first, and the token is 0 until the class exists.

The following are Warpine's own choices, not verified against IBM's Workplace Shell:
- the record format, application names and handle numbering;
- the ID rule;
- saving on every change at once (there is no background saver);
- the restore not saving;
- awakening only registered classes;
- the dormant/free split (`somFree` keeps the record, `wpFree` removes it);
- `WinQueryObject` checking that the record exists.

## Addendum (2026-11-26): WPTransient, WPFileSystem and WPDataFile

- **`WPTransient`** (`wptrans.idl`) is the storage class without a storage medium: its `wpSaveImmediate` writes nothing, so its objects last as long as the process.
- **`WPFileSystem` / `M_WPFileSystem`** (`wpfsys.idl`, `sdk/wps/wpfsys.c`) is the object of a file or directory, which it knows by its fully qualified name (`DosQueryPathInfo` level 5).
  The awake objects are listed by that name in any case, so a file has one object.
  The Reference says such an object's state lives in its file's extended attributes:
  - its title in `.LONGNAME`, when the title differs from the file's name (a title the filesystem cannot hold as a name);
  - its types in `.TYPE` (`EAT_MVMT` of `EAT_ASCII`); `wpQueryType` joins them with line feeds, as the Reference shows;
  - the rest of its state, the class name and the saved values, in a record of the `WPAbstract` format, kept in Warpine's own EA, `WARPINE.WPSTATE`. IBM's own EA format for this is not public.

  The EAs are written and read through `DosSetPathInfo` level 2 and `DosQueryPathInfo` level 3, so they land wherever the drive keeps EAs.
- **Title, rename and delete:**
  - a title change on an initialized object renames the file (`wpSetTitle` → `wpSetTitleAndRenameFile` → `wpSetRealName`), with characters a name cannot hold as `_`;
  - while the object is being made or restored, the title is only set;
  - `wpFree` deletes the file (or the empty directory) first, as the Reference's "destroys the persistent form" says, then the object.
- **Methods so far:**
  `wpQueryRealName`, `wpQueryFilename`, `wpSetRealName`, `wpQueryAttr` / `wpSetAttr`, `wpQueryFileSize`, `wpQueryEASize`, the three date queries, `wpQueryType` / `wpSetType`, `wpSetTitleAndRenameFile`, `wpQueryEASupport` (`NO_ERROR`:
  every drive keeps EAs) and `wpRefresh`.
- **`wpclsQueryObjectFromPath`** gives the object of a path, or of an object ID:
  - the awake object if there is one, otherwise a new one of the class named in `WARPINE.WPSTATE` (registered, and a `WPFileSystem`);
  - failing that, `WPFolder` for a directory once it exists (no object until then), and `WPDataFile` for a file.

  The object comes back locked, as it does from `wpclsQueryObject` too (both per the Reference). `M_WPFileSystem`'s `wpclsNew` gives NULL until `WPFolder` gives a new file its folder.
- **`WPDataFile`** (`wpdataf.idl`) is the class of a file without another; its `wpclsQueryTitle` is "Data file", the Reference's title for the class's template.
- **Supporting changes in DOSCALLS:** `DosSetPathInfo` level 2 now sets the `FEA2LIST`'s EAs; before, it returned success and set nothing.
  A list that is not well formed sets nothing and gives `ERROR_EA_LIST_INCONSISTENT`, with `oError` naming the bad entry.
  The parser is pure (`ea_list.rs`) and has a fuzz target, `fea2_list`.
  `DosQueryPathInfo` level 5 (`FIL_QUERYFULLNAME`) now gives the qualified name; it used to give `ERROR_INVALID_LEVEL`.

The following are Warpine's own choices, not verified against IBM's Workplace Shell:
- the `WARPINE.WPSTATE` EA;
- an initialized object's title change renaming its file, with `_` for unusable characters;
- `wpQueryEASupport` always giving `NO_ERROR`;
- `wpSetAttr` leaving the dates as they are;
- the class order of `wpclsQueryObjectFromPath`;
- `WPFileSystem`'s `wpclsNew` giving NULL;
- `wpQueryRealName`'s buffer-size rules;
- `oError` counted from the list's start;
- EA names kept as given;
- level 5 keeping the caller's case.

## Addendum (2026-11-26): WPFolder

- **`WPFolder` / `M_WPFolder`** (`wpfolder.idl`, `sdk/wps/wpfolder.c`) is a directory's object, and `wpclsQueryObjectFromPath` now gives it for a directory. Its content list holds objects in the order they came:
  - `wpPopulate` adds the objects of the directory's entries (only its directories when asked), each locked, as the Reference says, and sets `FOI_POPULATEDWITHALL` / `FOI_POPULATEDWITHFOLDERS`;
  - `wpAddToContent` adds an object, and `wpDeleteFromContent` takes one out;
  - `wpQueryContent` walks the list with `QC_FIRST` / `QC_NEXT` / `QC_LAST`;
  - `wpContainsFolders` looks for directories;
  - `wpQueryFldrFlags` gives the population flags.

  An object leaves its folder's list when it is deleted or made dormant; an object `wpPopulate` locked is unlocked then.
- **Deleting:**
  - `wpDeleteContents` deletes every object in the folder (`wpDelete`) and gives `NO_DELETE` when one is refused;
  - `wpFree` calls it first, as the Reference says, then deletes the directory, so deleting a folder deletes the tree under it.
- **New files.** `M_WPFileSystem`'s `wpclsNew(class, title, setup, folder, lock)` now makes a file, or a directory for a `WPFolder` class, in the folder it is given:
  - it is named by the title, with unusable characters as `_`, and is refused when the name is taken or there is no folder;
  - its object is made as `WPObject`'s `wpclsNew` makes one (title, lock, `wpSetupOnce`; the file goes when the setup fails), saved to its EAs and added to the folder's content.

  `WPFolder`'s class title is "Folder", the Reference's title for its template.
- **Queries:**
  - `WPFileSystem`'s `wpQueryFolder` gives the folder of the file's directory, unlocked (NULL for a root);
  - `M_WPObject`'s new `wpclsQueryFolder(location, lock)` gives the folder a path or object ID names, locked only when asked.

  The system folders' object IDs (`<WP_DESKTOP>` …) name no folder yet.

The following are Warpine's own choices, not verified against IBM's Workplace Shell:
- the values of `QC_*` and `FOI_*`;
- the order of the content list;
- what leaves it, and when;
- `wpDeleteContents` going on after a refusal;
- `wpclsNew` naming a new file after its title (a taken name numbered: see the addendum on unique names);
- `wpQueryFolder` returning the folder unlocked;
- `wpclsQueryFolder`'s lock rule.

## Addendum (2026-12-02): views, the in-use list and icons

`WPObject` gains the Reference's view and icon methods:
`wpOpen`, `wpViewObject`, `wpSwitchTo`, `wpClose`, `wpRegisterView`, `wpAddToObjUseList`, `wpDeleteFromObjUseList`, `wpFindUseItem`, `wpQueryConcurrentView` / `wpSetConcurrentView`, `wpSetIcon` / `wpQueryIcon`, and `M_WPObject`'s `wpclsQueryIcon`, appended to the release orders.

- **The in-use list** is the Reference's:
  a chain of the caller's `USEITEM`s, each followed by the structure of its type (`VIEWITEM`, `RECORDITEM`, `MEMORYITEM`, declared in `<os2.h>`'s Workplace section, since `somidl` does not emit `passthru` blocks).
  The list keeps no copies; the caller owns the memory (`wpAllocMem` serves well).
- **Views stay the class's business.** `WPObject` opens none of its own yet (settings notebooks and help come later):
  a class overrides `wpOpen`, makes its frame, adds a `USAGE_OPENVIEW` item and calls `wpRegisterView`.
  `wpViewObject` — the Reference's recommended entry — switches to an open view of that kind unless concurrent views are on, else calls `wpOpen`; `wpClose` sends `WM_CLOSE` to each open view's frame, and the view takes itself off the list as it closes.
- **In-use emphasis**: the first open view turns `CRA_INUSE` on for the object's records (its `USAGE_RECORD` items), the last one gone turns it off, as the Reference describes. The container keeps the bit; drawing it is later work.
- **A frame sends `WM_CLOSE` to its client** (PM Reference, "WM_CLOSE (in Frame Controls)"): `WinDefWindowProc` on a frame always posted `WM_QUIT` before, so a view's client never heard `wpClose`.
- Warpine's own (unverified):
  the `USAGE_*`, `VIEWSTATE_*` and `CCVIEW_*` values (the Reference names them without values); `CCVIEW_DEFAULT` behaving as off; `wpSwitchTo` as show, top and activate; the frame title "<object title> - <view title>"; `wpclsQueryIcon` giving the system's file icon; titles of open views not following a later `wpSetTitle`.

## Addendum (2026-12-02): copying and moving

`wpCopyObject` and `wpMoveObject` join `WPObject` (appended to the release order); `WPFileSystem` overrides both.

- **A copy carries the state through the save calls**:
  the original's `wpSaveState` fills its saved values, which are serialized (the same format the storage classes write) into a new object of the class made by `wpclsNew`, then `wpRestoreState` applies them.
  Every class that saves its state is copied without a copy method of its own.
  The object ID is dropped (IDs are unique), and the copy is deletable and movable whatever the original's style, as the Reference says.
- **File objects copy and move the file**:
  `DosCopy` into the target folder under the same name (the EAs, the saved state among them, go along) and `DosMove`; the awake objects under a moved directory follow it.
  A folder is copied with its tree (`copy_tree`); a name the target folder has is numbered (see the addendum on unique names).
- Warpine's own (unverified): the copy's title being the original's (a numbered copy's being its name), the refusals above, and a non-file object's move changing only its folder and the folders' content.

## Addendum (2026-12-02): pop-up menus

`wpDisplayMenu`, `wpFilterPopupMenu`, `wpModifyPopupMenu`, `wpInsertPopupMenuItems` and `wpMenuItemSelected` join `WPObject` (appended to the release order), with the `CTXT_*`, `MENU_*` and `WPMENUID_*` constants (Warpine's values; the Reference names them only).

- **The Reference's order**:
  `wpDisplayMenu` starts from the standard items, lets `wpFilterPopupMenu` remove those the object rules out (a class calls its parent first, then removes more), then `wpModifyPopupMenu` adds the class's own, typically from a menu resource through `wpInsertPopupMenuItems`.
  The menu is a plain PM menu (`WinCreateMenu`) shown by `WinPopupMenu`; the owner gets `WM_COMMAND` and calls `wpMenuItemSelected`, which a class overrides for its own IDs (above `WPMENUID_USER`).
- **Only items that act**: WPObject's menu has Open, Delete and, while a view is open, Close.
  Settings, Copy, Move, Create shadow, Print and Help come with their dialogs (settings notebook, folder picker, help viewer), rather than items that do nothing.
  (Copy, Move and Create shadow came with the folder picker: addendum "the folder picker".)
- Only `MENU_OBJECTPOPUP` is made; `MENU_NODISPLAY` (a flag here) builds it without showing it. `wpInsertPopupMenuItems` copies a resource menu's items, not their submenus (PM's popup menus have none yet).
- The SDK's `MPFROMSHORT`, `MPFROMCHAR` and `MRFROMSHORT` now cast through `ULONG`: a 16-bit value cast straight to a pointer is an error to clang (`-Wint-to-void-pointer-cast`), which `MPFROMSHORT` of a variable hit.

## Addendum (2026-12-02): objects in containers and folder views

`wpCnrInsertObject`, `wpCnrRemoveObject` and `wpQueryCoreRecord` join `WPObject`; `WPFolder` overrides `wpOpen` for its icon (`OPEN_CONTENTS`, its class's default view), tree (`OPEN_TREE`) and details (`OPEN_DETAILS`) views.

- **A record per container.**
  The Reference has every object own one `MINIRECORDCORE` that goes into every container; Warpine's container accepts only records it allocated (`CM_ALLOCRECORD`), so an object gets a record from each container it enters, with the object pointer stored after the `MINIRECORDCORE` (`OBJECT_FROM_PREC`, `<os2.h>`).
  Each record is a `USAGE_RECORD` item on the object's in-use list, which already gives in-use emphasis; `wpSetTitle` / `wpSetIcon` refresh the records, and `wpUnInitData` takes the object out of every container.
  `wpQueryCoreRecord` gives the record of the first container.
- **A view is a frame whose client holds the container** (`CCS_MINIRECORDCORE`), sized with the client:
  Warpine's frame lays out the client of `WinCreateStdWindow`, not a container put in its place,
  so the client is a small window of `libwps` (`WrpFolderView`) that also takes the container's notifications — Enter opens the record's object (`wpViewObject`),
  the context menu is the object's pop-up menu (the folder's off the records) and its command goes to `wpMenuItemSelected`, Close takes the records out and the view off the folder's in-use list.
- **The views' content**:
  the icon view has every entry (`wpPopulate`), arranged; the tree view the folders, each with its own folders under it (two levels, filled at once); the details view the columns of the folder's details class (`WPFileSystem`, and its parents), as the Reference's `wpclsQueryDetailsInfo` / `wpQueryDetailsData` describe them (see the details addendum below).
- Warpine's own (unverified): the per-container records and `OBJECT_FROM_PREC`'s layout, the `OPEN_TREE` / `OPEN_DETAILS` values, the client window, the tree's depth, the details columns and the views' titles.

## Addendum (2026-12-02): WPProgram

`WPProgram` (`wppgm.idl`, in `libwps`) is a `WPAbstract`, so its details are saved state in the user profile like any stored object's.
Its methods are the Reference's `wpQueryProgDetails` / `wpSetProgDetails` and the association filter and type; its setup keys are the Reference's table.

- **Running is a view.** Its default view is `OPEN_RUNNING`:
  `wpOpen` starts the program with `WinStartApp`, notifying an object window of the program object's, and adds a `USAGE_OPENVIEW` item whose handle is the `HAPP` (the Reference's `wpOpen` returns "a handle to either window created or program executed").
  `WM_APPTERMINATENOTIFY` takes the item off; `wpClose` ends the running copies (`WinTerminateApp`), as the Reference says of `wpClose` ("running executables … are terminated").
  A running program is no window to switch to, so `wpViewObject` starts another copy.
- **Session types**: `PM`, `WINDOWABLEVIO` and `FULLSCREEN` map to `WinStartApp`'s categories; the DOS and WIN-OS/2 types are kept as the default category, which Warpine cannot start (no DOS or Windows support).
- Later: the settings pages, using the associations (a data file opened with its program), `wpSetProgIcon`, `NOAUTOCLOSE` and the start state (`WinStartApp` does not apply `SAF_MINIMIZED` / `SAF_MAXIMIZED` yet).

## Addendum (2026-12-02): WPShadow and WPDesktop

`WPShadow` (`wpshadow.idl`, a `WPAbstract`) and `WPDesktop` (`wpdesk.idl`, a `WPFolder`) join `libwps`; `WPObject` gains `wpCreateShadowObject`.

- **A shadow holds a handle, not a pointer.**
  The Reference's shadow stores "the location and identity of the object to which it is linked"; Warpine's stores the object's persistent handle (an abstract object's, or a file object's from `WinQueryObject`) and finds the object through `wpclsQueryObject` whenever it is needed, so it never holds a pointer to an object that may have been freed, and it survives either being made dormant.
  An object without a handle (a `WPTransient`, a plain `WPObject`) cannot be shadowed.
- **Rerouting**:
  opening, the menu's actions and the icon are the linked object's, as the Reference describes; Delete deletes the shadow; `wpSetTitle` renames the object (once the shadow is made, so restoring a shadow never renames its object) and `wpSetShadowTitle` the shadow alone; a shadow of a shadow links to the original.
  Setup key `SHADOWID` (an object ID or a fully qualified name).
- **The desktop** is `C:\Desktop` (the Reference: it "resides in the root directory of the drive containing the user profile", C: here).
  The host maps `<WP_DESKTOP>` to that directory's file handle once it exists; `libwps` makes it, a `WPDesktop`, the first time `wpclsQueryFolder` is asked for `<WP_DESKTOP>`.
  `wpIsCurrentDesktop` is TRUE for it. The lockup, archive and shut-down settings and the desktop's menu items come later, as do the other system folders.
- Warpine's own (unverified): the handle as the link, the refusals, the rerouted items, the desktop's path and when it is made.

## Addendum (2026-12-02): details

`M_WPObject` gains `wpclsQueryDetailsInfo` and `WPObject` `wpQueryDetailsData` and `wpCnrRefreshDetails`, the Reference's protocol:
a class calls its parent, appends its `CLASSFIELDINFO`s (in `<os2.h>`) to the chain and adds its data's size; its `wpQueryDetailsData` writes its part after its parent's.

- **Where the data lives**:
  each record of `wpCnrInsertObject` has room after the object pointer for up to 128 bytes of details data, written when the object enters the container and again by `wpCnrRefreshDetails` (called when its title, icon or name changes).
  A details view's `FIELDINFO.offStruct` points into it.
- **Offsets**: a class's `offFieldData` is within its own data.
  The view finds each class's start by asking every class from `WPObject` down to the details class for its column count and data size, so a subclass's columns land after its parents' data without knowing their sizes.
- **Columns**: `WPObject` the icon, title and class; `WPFileSystem` the name, size and last write date and time.
  A folder's details view shows its details class's columns (`WPFileSystem`; objects of other classes show their own part and blanks).
  The owner-draw, comparison and sort functions are kept in the structure, not called yet.
- Warpine's own (unverified): the 128-byte room, the columns `WPObject` and `WPFileSystem` give, the folder's details class.

## Addendum (2026-12-02): system folders, the tree, sorting

- **System folders**:
  the PM Reference lists the predefined object IDs of system folders — `<WP_NOWHERE>` (the hidden folder), `<LOCATION_DESKTOP>` (the active desktop), `<WP_OS2SYS>`, `<WP_TEMPS>`, `<WP_CONFIG>`, `<WP_START>`, `<WP_INFO>`, `<WP_DRIVES>` — without their places.
  Warpine puts them under the desktop (`System` holding `System Setup`, `Startup` and `Drives`; `Templates`, `Information`) and the hidden folder in the root of C:.
  As with the desktop, the host maps each ID to its directory's file handle once it exists, and `libwps` makes the folder, its parents first, the first time `wpclsQueryFolder` is asked for it; the two keep the same table (`SYSTEM_FOLDER_IDS` in `pmwp_objects.rs`, `system_folders` in `wpdesk.c`).
  The folders are plain `WPFolder`s: the Drives folder lists no drives yet.
- **The tree fills in as it opens**: a tree view holds the folder's folders and their folders, one level ahead of what is shown, so each shows whether it expands; `CN_EXPANDTREE` brings in the folders of the expanded record's children.
- **Sorting**: a folder's views set `CNRINFO.pSortRecord` to a comparison of the records' titles without regard to case, so records inserted later keep the order.
- Warpine's own (unverified): the folders' places and titles, the Drives folder as a plain folder, the tree's one level ahead, the sort order.

## Addendum (2026-12-02): icon positions

The Reference's icon-position methods (`wpInitIconPosData`, `wpFreeIconPosData`, `wpStoreIconPosData`, `wpQueryIconPosition`, `wpQueryNextIconPos`, `wpSetNextIconPos`) join `WPFolder`, and `wpIdentify` `WPObject`, with `ICONPOS` as Open Watcom's `pmwp.h` declares it.

- **Where positions live**: the Reference stores them in the folder directory's `.ICONPOS` EA without giving its layout.
  Warpine's value is `EAT_BINARY` holding the `ICONPOS` entries back to back (each a `POINTL`, then the identity and its NUL; no padding between entries).
- **Identity**: the Reference's "CCCCIIII" — the class name, then the class's own part: `WPFileSystem`'s real file name (the Reference's example), `WPAbstract`'s handle in eight hexadecimal digits.
- **When**: the icon view stores every record's position when it closes and places each record when it opens:
  its saved position, else the `ICONPOS=x,y` setup key's place (percent of the view, as the Reference says; kept in memory, not saved), else `CM_ARRANGE`'s.
- Warpine's own (unverified): the EA's layout, `WPAbstract`'s identity part, storing on close only, `CCHMAXSTRING`'s value (256), `ICONPOS=` not saved, the next position kept but not used by the views.

## Addendum (2026-12-02): unique names

A copy (`wpCopyObject`) into a folder that already has an entry of its name, and a new file or folder (`M_WPFileSystem`'s `wpclsNew`) whose title the folder has a name for, no longer fail:
`libwps` takes the first free name of `Name (2).ext`, `Name (3).ext` … (`free_name_in` in `wpfsys.c`).
The Workplace Shell Programming Reference does not say how a copy's name is made unique.

- **The scheme**:
  the number goes before a file's extension (from the last `.` that does not start the name) and at the end of a directory's name; up to 9,999 is tried.
  It is valid for long names and on file systems that keep them; a short-name (8.3) drive is not considered.
- **Titles**:
  a new object's title is numbered the same way (its name is the numbered title with unusable characters as `_`); a numbered copy is titled by its new name (the copied `.LONGNAME` is dropped), a copy under the original's name keeps the original's title.
- Warpine's own (unverified): the `Name (n).ext` form, the number's place, the limit, and the titles.

## Addendum (2026-12-02): the folder picker

Copy..., Move... and Create shadow...
join `WPObject`'s pop-up menu (`CTXT_COPY`, `CTXT_MOVE`, `CTXT_LINK`; `OBJSTYLE_NOCOPY` / `NOMOVE` / `NOLINK` remove them).
The Reference documents the actions (`wpCopyObject`, `wpMoveObject`, `wpCreateShadowObject`), not the dialog that asks where to, so `libwps` has its own (`wppick.c`, not a class):
a frame titled with the action whose client (`WrpFolderPicker`) holds a tree view of the folders under C:\ — the root, its folders one level ahead, filled in as it is expanded, as a folder's tree view is — a "New name" entry field (Copy and Move:
the copy or moved object takes that title when it differs) and OK / Cancel push buttons. It is modeless:
`wpMenuItemSelected` returns at once; OK does the action into the chosen folder and closes the picker; a failure sounds `WA_ERROR` and leaves it open; Cancel or Close only closes it.
The object is locked while its picker is open, and the tree's records are taken out before it goes.

- Warpine's own (unverified): the dialog, its layout and its root (C:\, not every drive), the new name applied as a title, the picker being modeless, the error sound.

## Addendum (2026-12-02): folder and title-bar menus

`wpDisplayMenu` takes two more menu types.
`MENU_TITLEBARPULLDOWN` is the object's own menu (the same items as `MENU_OBJECTPOPUP`), dropped from the top left of the client, as the Reference says the point is ignored for it.
`MENU_OPENVIEWPOPUP` — the Reference's "pop-up menu for an open view", which a folder view's background now shows — exists for folders and holds, as far as `wpFilterPopupMenu` leaves them:
Open with a submenu of the three views (`CTXT_OPEN`), Refresh (`CTXT_REFRESH`), Arrange (`CTXT_ARRANGE`), Sort (`CTXT_SORT`), Select with Select all / Deselect all (`CTXT_SELECT`) and Close while a view is open.
`WPFolder` overrides `wpMenuItemSelected` for them:
a view opened, the views filled again from the directory (new entries come in), `CM_ARRANGE`, `CM_SORTRECORD` by title, every record's selection set or cleared, in the view whose frame is given or the folder's first one.

- Warpine's own (unverified):
  the items and their order, their IDs (`WPMENUID_ICON` … `WPMENUID_DESELALL`), Refresh not removing entries gone from the directory, the title-bar pull-down's place.
  The other types (`MENU_FOLDERMENUBAR`, the pull-downs) are not made yet.

## Addendum (2026-12-03): drag and drop

`WPObject` introduces `wpFormatDragItem`, `wpDragOver`, `wpDrop`, `wpDraggedOverObject` and `wpDroppedOnObject` (WPS Programming Reference; the `RC_DROP_*` values from the Warp 4.5 Toolkit's `wpobject.h`), appended to its release order.
A dragged object is its `DRAGITEM.ulItemID`, so a folder takes only `<DRM_OBJECT,DRF_OBJECT>` items whose drag started in its own process (`DRAGINFO.hwndSource`'s); `WPFileSystem` also offers `<DRM_OS2FILE,DRF_UNKNOWN>` for programs that take files.
`WPFolder` overrides `wpDragOver` / `wpDrop` (move by default, copy, shadow); its views answer `CN_INITDRAG` (one record through `DrgDrag`), `CN_DRAGOVER` and `CN_DROP`, the drop point becoming the folder's next icon position (`wpSetNextIconPos`) for the record shown there.
Abstract objects between processes wait for a cross-process object model. *(2026-12-03:
files cross by their path — a folder takes `DRM_OS2FILE` items of any program as the objects of their files — and a view drags its selection.)*

- Warpine's own (unverified): the details listed in `doc/unverified.md` ("Workplace Shell drag and drop").

## Addendum (2026-12-03): drops on programs and shadows

- **`WPProgram`** overrides `wpDragOver` and `wpDrop`. It takes only file system objects (`DOR_DROP` with `DO_UNKNOWN`).
  Each dropped file starts the program (`WinStartApp`, a running view like an open) with the file's fully qualified name in place of every `%*` of its parameters, or after them when there is none.
  The name is quoted when it holds a space. This is Warpine's reading of the program settings' `%*`, unverified; the `%**P`-style forms are not read.
- **`WPShadow`** passes `wpDragOver` and `wpDrop` to the object it links to, as it does `wpOpen` and the menu.
- Warpine's own (unverified): one copy started per file; `DO_UNKNOWN` as the operation; the quoting. Opening a data file with its associated program (`wpQueryAssociationFilter`) is still open (`doc/TODOs.md`).

## Addendum (2026-12-03): submenus and the Help submenu

Pop-up menus can now open cascades (ADR-0052 addendum), so:

- **`wpInsertPopupMenuItems`** carries a menu resource's submenus as cascades.
  A submenu in Warpine is not a window of its own (`pm_menuitems.rs`), so the resource cannot be copied through `MM_QUERYITEM`.
  libwps therefore reads the `MENUTEMPLATE` itself (`DosGetResource`, bounded by `DosQueryResourceSize`, at most 8 levels deep) and inserts each submenu as a menu made with `WinCreateMenu`, keeping the items' attributes.
- **The Help item** is a conditional cascade:
  Help index (`WPMENUID_HELPINDEX`, `HM_HELP_INDEX` to the object's help library) and General help (`WPMENUID_EXTENDEDHELP`, its default:
  the object's default panel). The Reference's menu ID lists name these items, and the other two it names, Keys help and Using help, but give no values.
  Warpine's values are `0x22`–`0x25`. Keys help and Using help are not offered, since there are no panels for them. All of this is unverified.

## Addendum (2026-12-03): associations

- **`WPDataFile`** introduces `wpQueryAssociatedProgram` (WPS Programming Reference). It searches the program objects stored in the user profile:
  - first by type: a program whose `ASSOCTYPE` list holds one of the file's `.TYPE` types, or the default type `pszDefaultType` names (`-1`: "Plain Text"), sets `*pulHowMatched` 2;
  - then by name: a program whose `ASSOCFILTER` list matches the file's name, sets `*pulHowMatched` 1.
  The matching type or filter goes into `pszMatchString`.
- **Opening.** The class's default view is `OPEN_RUNNING`.
  Opening a data file starts the associated program with the file's name, through the code a file dropped on the program uses.
  A file with no associated program opens its Settings notebook.
- **Not yet:** the Associations menu page (`*pulHowMatched` 0) and `WPProgramFile`.
- **Warpine's own (unverified):** the order of the search, the default type's name, and the Settings fallback (`doc/unverified.md`).

## Addendum (2026-12-03): Open as

`WPDataFile` overrides `wpModifyPopupMenu` and `wpMenuItemSelected`.

- **The submenu.** An Open as submenu (`WPMENUID_OPENAS`) goes right after Open. It lists every associated program, by title:
  matches by type first, then by name filter, at most 16 (`WPMENUID_OPENAS_FIRST` onwards). Choosing one starts that program with the file.
- **Open stays as it was.** Open is still the default view, not a conditional cascade. In Warpine a pop-up menu has one conditional-cascade default, and the Help cascade already uses it.
- **Warpine's own (unverified):** the IDs, the order and the place of the submenu.

## Addendum (2026-12-04): the Drives folder

`WPDrives`, `WPDisk` and `WPRootFolder`, from the *Workplace Shell Programming Reference*:
the Drives folder holds a `WPDisk` (a `WPAbstract`) for every file-system device, and each disk is paired with the `WPRootFolder` of its root directory.

- `<WP_DRIVES>` (the System folder's "Drives", made on first request) is made a `WPDrives`. Its `wpPopulate` adds, to what its directory holds, a `WPDisk` for every drive in `DosQueryCurrentDisk`'s map.
- A `WPDisk` takes `DRIVENUM=n` (the Reference's key), keeps its drive in its saved state, and answers `wpQueryLogicalDrive` and `wpQueryRootFolder`.
  Opening it opens its root folder in the view asked for (`OPEN_DEFAULT` as `OPEN_CONTENTS`); its Settings view stays its own.
- `wpclsQueryObjectFromPath` gives a drive's root directory (`X:\`) the class `WPRootFolder` unless its saved state names another.
- **Warpine's own (unverified)**:
  the disks' object IDs `<WRP_DRIVE_X>`, by which the Drives folder finds a drive's disk again; the titles "Drive X"; the class title "Disk"; a disk's default view `OPEN_CONTENTS`; a disk listed in the folder staying locked while listed.
  Not yet:
  the disks' menu items (Check disk, Format, Eject, Lock) and a disk on the desktop for a removable drive; the Details page, `wpQueryDisk` and the lock and eject methods came 2026-12-05 (addendum below).

## Addendum (2026-12-04): the folder menu bar

The *Workplace Shell Programming Reference*'s Warp 4 folder menu bar:
`wpQueryMenuBarVisibility` / `wpSetMenuBarVisibility` (`MENUBAR_ON`, `MENUBAR_OFF`, `MENUBAR_DEFAULT`), the `MENUBAR=YES|NO` setup key, and `wpDisplayMenu`'s `MENU_FOLDERMENUBAR`, `MENU_FOLDERPULLDOWN`, `MENU_EDITPULLDOWN`, `MENU_VIEWPULLDOWN`, `MENU_SELECTEDPULLDOWN` and `MENU_HELPPULLDOWN`.

- A folder whose menu bar is on gives each view it opens a menu bar (`FID_MENU`, `WM_UPDATEFRAME` with `FCF_MENU`):
  Folder (Open as, Settings, Refresh now, Close), Edit (Select all, Deselect all), View (the three views, Sort, Arrange), Selected (Open, Settings, Delete) and Help (Help index, General help).
  The setting is kept with the folder's state.
- The view's commands go to the folder (`wpMenuItemSelected`), except the Selected pull-down's, which go to every object selected in the view. Those items carry their command plus `0x5000`, so the view tells them apart.
- **Warpine's own (unverified)**:
  the `MENUBAR_*` values (0, 1, 2); `MENUBAR_DEFAULT` meaning off; off as the default (OS/2 Warp 4 follows a system-wide setting, and Warpine keeps Warp 3's views); the pull-downs' items and their order; the Selected items' `0x5000` offset and the bar items' ids from `0x4F00`.

## Addendum (2026-12-05): the disks' Details page and methods

The rest of the *Workplace Shell Programming Reference*'s `WPDisk` methods, and `WPFileSystem`'s `wpQueryDisk`:

- **`wpAddDiskDetailsPage`** adds a Details page, on top of the disk's notebook (`wpAddSettingsPages`):
  the drive letter, its file system (`DosQueryFSAttach`), its label (`DosQueryFSInfo`'s `FSIL_VOLSER`), its total size and free space in kilobytes (`FSIL_ALLOC`).
  Nothing on it can be changed. Help panel 250 in `WPHELP.HLP`.
- **`wpQueryDriveLockStatus`, `wpLockDrive`, `wpEjectDisk`**: Warpine's drives are host directories, never removable media.
  The status is 1 (media present, unlocked) with no locks; locking and ejecting give `NO_ERROR`, which the Reference reads as "the drive does not support lock and eject".
- **`wpSetCorrectDiskIcon`** sets the class's drive icon again.
- **`wpQueryDisk`** (on `WPFileSystem`, typed `WPFileSystem *` as in the Reference although a disk is a `WPAbstract`) gives the disk of the drive the object's real name is on, found or made in the Drives folder; not locked.
- **The SDK** gains `FSAIL_QUERYNAME`, `FSAIL_DEVNUMBER` and `FSAIL_DRVNUMBER` (the *Control Program Reference*'s `DosQueryFSAttach` levels).
- **Not yet**: the menu items (Check disk, Format, Eject, Lock), a removable drive's disk on the desktop. (Check disk since added; Format, Eject and Lock are not for Warpine's drives: addendum below.)
- **Warpine's own (unverified)**: the page's layout and its sizes in kilobytes; the lock status of a host directory; `wpQueryDisk` not locking the disk.
- **Tests**: `wps_object_test`'s drives and disk page checks (328 checks).

## Addendum (2026-12-05): a disk's Check disk item

- **What.** A disk's pop-up menu gains Check disk after Open (`wpModifyPopupMenu`; `WPMENUID_CHKDSK` in `<wpdisk.h>`).
  Choosing it (`wpMenuItemSelected`) shows a message box over the view:
  the drive's total space and space available (`DosQueryFSInfo`'s `FSIL_ALLOC`, in 64 bits), and the size and number of its files and the number of its directories, read through `DosFindFirst` / `DosFindNext` down the whole tree.
- **No repair.** A Warpine drive is a directory of the host, with no file-system structure of its own to check or fix, so the report says the host checks its file system rather than claiming none was found broken.
- **Bounded.** The walk stops after 65536 entries or 32 levels and says so, so a huge host directory cannot hold the menu's thread for long.
- **No Lock, Eject or Format.** On OS/2 these are for removable media and for disks the system can format; a Warpine drive is neither, so its menu has none of them (`wpLockDrive` and `wpEjectDisk` still answer `NO_ERROR`).
- **Warpine's own (unverified)**: `WPMENUID_CHKDSK`'s value (0x27); the report's wording and contents; the bounds; leaving out Lock, Eject and Format.
- **Tests**: `wps_object_test`'s Check disk checks (the item after Open; the report of drive C; two more directories and files counted after making them; no report for a drive that is not there; 332 checks).

## Addendum (2026-12-13): a folder's Find... (round six)

- **The item:** Find...
  in the folder menu bar's Folder pull-down and in a folder's open-view pop-up menu (`WPMENUID_FIND`, 0x0027, Warpine's value; `CTXT_FIND`, the Reference's flag) opens a dialog:
  a name pattern (the drives' wildcards `*` and `?`, no path), a "Search sub-folders" check box, Find and Cancel (`sdk/wps/wpfind.c`, `wrp_wps_find_dialog`; modeless, as the folder picker is).
- **The search** (`wrp_wps_find`) reads the folder's directory through the drives (`DosFindFirst` / `DosFindNext`), the sub-folders too when asked, at most `FIND_MAX_RESULTS` (4096) objects, 16 folders deep and `FIND_MAX_FOLDERS` (4096) folders listed (round six's final review:
  links inside a drive could make a tree of 16 levels huge, on the Shell's thread), and refuses a pattern with a path or `..`.
- **The results** are shown in the "Find results" folder, `C:\WARPINE\FIND`, made when first needed, as shadows of the objects found:
  a folder lists only its own objects (ADR-0191 rule 8), so the objects themselves are not listed there, and opening a shadow opens its object as from its own folder.
  Each search first takes the folder's shadows out (only shadows: a file put there stays). Nothing found leaves it empty, with a message box.
- **Warpine's own (unverified):** the dialog and its layout, the results folder and its place, the bounds; the Reference names the menu item, not where its results go.
- **Tests:** `wps_object_test`'s "find" group: a pattern in the folder only and with sub-folders, the old results taken out, the bound, nothing found, a pattern with a path refused, the Folder pull-down's item, the dialog (457 checks).

