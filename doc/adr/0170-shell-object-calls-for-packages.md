# ADR-0170: The Workplace Shell's object calls for packages

- **Status:** Accepted (2026-12-07); steps 1, 3 and 4 done, step 2 in part, 2026-12-07
- **Date:** 2026-12-07
- **Amends:** ADR-0165 (a package's object calls, today carried out in its own process), ADR-0166 / ADR-0167 (`org.warpine.Shell` gains methods for packages)
- **Sources:**
  - IBM, *Presentation Manager Programming Reference* and *Workplace Shell Programming Reference* (public):
    `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject`, `WinOpenObject`, `WinQueryObject`, the setup strings of `WPObject`, `WPProgram`, `WPShadow` and `WPFolder`, and the object IDs `<WP_…>`.
  - Flatpak's portals as a model, public:
    a sandboxed application asks a service outside it, which decides by the application's identity and the user's choices; no object of the desktop is reached directly.
    Nothing of their interfaces is used.
  - ADR-0130 (Workplace objects by handle), ADR-0162 (the Workplace Shell process), ADR-0165 (packages), ADR-0167 (`QueryCaller`, grants).

## Context

A package's process is kept from `\PIPE\WARPINE\*` (ADR-0165 addendum):
the Workplace Shell runs unconfined, and would carry out any object call for it, including creating a program object that runs anything outside the sandbox.
So a package's object calls run in its own process, against its own profile (`C:\WARPINE\DATA\<ID>\OS2.INI`), as when no shell runs. That is safe but useless:
an object a package makes, say a program object for its second program or a shadow of a document on the desktop, lives in a profile only that package reads, and no folder of the user's desktop shows it.

ADR-0167 gave the Shell the means to know a caller (`QueryCaller`, by registration, not by claim) and its folders, and opened files for packages by those rules (step 3).
Object calls need rules of their own: who owns an object, which classes a package may make, which setup keys it may give.

## Decision

1. **Over the bus, not the pipe.**
   `org.warpine.Shell` (`sdk/include/wrpsvc.idl`) gains `CreateObject(class, title, setup, location, flags)`, `SetObjectData(id, setup)`, `DestroyObject(id)` and `OpenObject(id)` for packages, objects named by their object ID (`<…>`), never by handle (a handle names any object of the session).
   In a package's process, `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject` and `WinOpenObject` go there when the Shell is reachable, and run in its own process as today otherwise.
   Programs outside packages keep the pipe, unchanged.

2. **Every object a package makes is its own.**
   The Shell records the creating package's ID with the object (an extended attribute of its state, written by the Shell alone).
   A package may change, open or destroy only its own objects; another's, or the user's, answer `org.warpine.Shell.Denied`. Its object IDs are its own too:
   `<PKG_<ID>_name>`, the prefix added by the Shell when missing, any other `<…>` refused.

3. **Which classes.**
   `WPProgram`, whose `EXENAME` is a program of the calling package itself (in its `.WAP`, by path in it; the Shell writes the package's file and `WARPINE_PACKAGE_PROGRAM`), and `WPShadow` of one of its own objects or of a file its grants hold (by the real-name rule of ADR-0167 step 3).
   No other class:
   no `WPFolder` (a folder on drive C is a place to write; its data folder is there already), no class registered by a DLL (it would run unconfined in the Shell).

4. **Which setup keys.** Of `WPObject`'s:
   `TITLE`, `OBJECTID` (decision 2), `ICONFILE` / `ICONRESOURCE` only from its own package, `HELPPANEL`, the `NO…` flags that only take abilities away (`NODELETE` and `NOMOVE` not:
   the user stays master of the desktop), `DEFAULTVIEW`; of `WPProgram`'s:
   `EXENAME` (decision 3), `PARAMETERS`, `MINIMIZED`, `MAXIMIZED`, `NOAUTOCLOSE`, `ASSOCFILTER` / `ASSOCTYPE` only as its manifest's `[file-types]`; never `STARTUPDIR` (its data folder, always), `SET=` (its environment is Warpine's to set), `PROGTYPE` (from its program).
   An unknown or refused key refuses the whole call, so nothing is half made.

5. **Where.** `location` is `<WP_DESKTOP>`, the Programs folder `<WP_PROGRAMSFOLDER>` or a folder object the package owns; the Shell may limit how many objects one package keeps (64) to keep the desktop the user's.

6. **What the user sees.**
   Each object a package made shows its package in its Settings notebook (the General page), and uninstalling the package (its `.WAP` leaving `C:\WARPINE\APPS`) removes its objects at the Shell's next start, as its program object is removed today.

7. **Steps.**
   (1) The IDL methods, ownership and object IDs, `WPShadow` of a granted file; (2) `WPProgram` for its own programs and the setup keys; (3) the package's `Win*Object` calls routed to the Shell, with the in-process fallback; (4) the Settings page and removal on uninstall.
   Each with tests, and an addendum here.

## Consequences

- **What packages gain:** program objects and shadows on the user's desktop, made by the Shell for them, within rules that never run anything outside the package's sandbox.
- **What it costs:**
  a second object model for packages (by ID, owned) beside the session's (by handle); a list of classes and keys to keep up as the Shell grows; programs ported from OS/2 that make other classes (folders, templates) get `Denied` inside a package and must be adapted or run outside one.
- **Compatibility:** nothing changes outside packages. Inside, a call that used to succeed against the package's own profile may now be refused by the Shell; where the Shell cannot be reached the old behaviour stays.
- **Warpine's choices (unverified):** all of it: the methods, IDs by `<PKG_<ID>_…>`, ownership in an extended attribute, the classes, keys and locations allowed, the 64-object limit, the Settings page's line, removal on uninstall.

## Addendum: step 1 (2026-12-07)

`org.warpine.Shell` has `CreateObject(className, title, setup, location, flags)` (the new object's ID, `""` when not made), `SetObjectData(id, setup)` and `DestroyObject(id)` beside `OpenObject`, which a package may now use on its own objects (`apps/wpshell/wpshell.c`).
For a package:

- **Ownership** is recorded in the user profile, application `WrpWPS:Owners`, key the object ID, value the package ID, not in an extended attribute:
  a shadow or program object is abstract and has no file to hold one, and the user profile is kept from packages' processes (ADR-0169 addendum).
  A destroyed object's record goes with it.
- **IDs:** an `OBJECTID` `<name>` becomes `<PKG_<ID>_name>`; one already prefixed must carry the caller's own ID; one holding `<`, `;` or `,` is refused.
  Without an `OBJECTID` the Shell gives the first free `<PKG_<ID>_OBJECT<n>>`.
  `SetObjectData`, `DestroyObject` and `OpenObject` refuse any ID without the caller's prefix (`Denied`), and an existing object it did not make; an own ID with no object answers `FALSE`.
- **Classes:** `WPShadow` only for now (`WPProgram` is step 2), its `SHADOWID` one of the package's own objects or a file its grants or data folder hold (`WrpBusQueryCallerAccess`, as `OpenFile`), never a program or script.
- **Keys:**
  `TITLE`, `OBJECTID`, `SHADOWID`, `DEFAULTVIEW`, and `NOCOPY`, `NODRAG`, `NODROP`, `NOLINK`, `NOSHADOW`, `NOPRINT`, `NORENAME`, `NOSETTINGS` with the value `YES` only; any other key, or `NO`, refuses the whole call.
  `OBJECTID` and `SHADOWID` are refused by `SetObjectData`: an object keeps its ID and what it shadows.
  `ICONFILE`, `ICONRESOURCE` and `HELPPANEL` wait for step 2, which reads a package's own files.
- **Locations:** `<WP_DESKTOP>` and `<WP_TOOLS>` (Productivity, where the Shell already puts packages' program objects; Warpine has no `<WP_PROGRAMSFOLDER>`). No folder of the package's own yet, as it may make no folder.
- **Flags:** `CO_FAILIFEXISTS`, `CO_REPLACEIFEXISTS`, `CO_UPDATEIFEXISTS`; replacing or updating only an object it owns. At most 64 objects per package.
- **Programs outside packages** may use the same methods unrestricted, as they could the pipe; `CreateObject` then answers the `OBJECTID` they gave.

Tests: `workplace_shell_process_carries_out_object_calls` runs `wps_shell_test buspkg` (15 more checks:
shadows of a granted file, of a data-folder file and of its own object; none of a file outside its grants, of a script or of the user's objects; no other class, location, refused key or other package's ID; `SetObjectData` and `DestroyObject` on its own and not on the user's) and reads the shell's log.
Warpine's choices (unverified): all of the above.

## Addendum: step 2, in part (2026-12-07)

A package may make a `WPProgram` too, of its **main program** only:
`EXENAME` must be its manifest's `program` (by name, any case), and the Shell writes the package's own `.WAP` in `C:\WARPINE\APPS` instead (`package_file`, found as `package_objects` finds packages:
a name with `;`, `,` or `>` left out), so the object starts the package as its program object in Productivity does, confined as ever.
A package not installed in `C:\WARPINE\APPS` gets `Denied`. Its keys are now per class (`package_keys`):
every object takes `TITLE`, `OBJECTID`, `DEFAULTVIEW`, `HELPPANEL` (a number up to 65535, rewritten as one) and the eight `NO…` styles; a shadow `SHADOWID`; a program object `EXENAME`, `PARAMETERS`, `MINIMIZED`, `MAXIMIZED` and `NOAUTOCLOSE` (the three styles `YES` only).
`STARTUPDIR`, `SET` and `PROGTYPE` stay refused, and `SetObjectData` refuses `EXENAME` as it does `SHADOWID`: an object keeps its program.
The Shell's log shows the setup string it made.

Left for later, in the TODO: a program object of **another** of the package's programs.
A program of a package is started by its path in the package's folder (`C:\WARPINE\PACKAGES\<ID>\…`), which only the package's own process mounts; a starter outside it (the Shell, a program object) has no name for it yet, nor a way to read its type from inside the `.WAP`.
That needs a name for a program inside a package (an addendum of its own). `ICONFILE` / `ICONRESOURCE` from the package's own files wait for the same reading.

Tests: `wps_shell_test buspkg` (8 more checks:
a program object of its own program with its keys; none of another program, none without `EXENAME`, no `STARTUPDIR`, no program key on a shadow; its parameters changed but not its program; destroyed), and the Shell's log in `workplace_shell_process_carries_out_object_calls` (the setup string with the `.WAP`'s path).
Opening such an object is the same as opening the package's program object, tested by step 5 of ADR-0165; not again here. Warpine's choices (unverified):
the main program only, the keys per class, `HELPPANEL`'s range.

## Addendum: step 3 (2026-12-07)

In a package's process (one with a bus policy), `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject` and `WinOpenObject` go to `org.warpine.Shell` over the process's own bus link (the one it opened before its sandbox closed), in `src/loader/pmwp_objects.rs`.
The arguments are the struct the Shell's skeleton takes (named after the method, its members as in `wrpsvc.idl`), the text as UTF-8 from the process codepage.
The Shell's object IDs are not handles, so an object made there gets a handle of the process's own class `0x0004xxxx`, recorded with the Shell's ID in the package's own user profile (`WrpWPS:ShellObjects`, handle to ID; `WrpWPS:ShellIDs`, ID to handle):
`WinQueryObject("<name>")` finds it as `<PKG_<ID>_name>`, in later runs too. A destroyed object (or one the Shell no longer has) loses its handle.

What the Shell answers decides:
a result is the call's; an error (`org.warpine.Shell.Denied`, a bad call) fails the call (NULLHANDLE, FALSE) with no fallback, so a package cannot get by refusal what the Shell would not do; only when no Shell answers (no bus link, no Shell to start, 5 s gone) does the call stay in the process against the package's own profile, as before.
Moving, copying and making shadows by handle (`WinMoveObject` …) are not routed: the Shell has no methods for them, and they keep failing in a package.

Writing the test found a hole in step 1:
`SetObjectData` with `TITLE` on a package's shadow renamed the shadowed file, as `WPShadow`'s `wpSetTitle` renames its object (the Workplace Shell Programming Reference's behaviour), though the package's grant may be read-only.
The Shell now refuses a package's `TITLE` on its shadow after creation (at creation it names the shadow only).
Its `OpenObject` of its shadow still opens the file with the user's association, where `OpenFile` allows only programs in `C:\WARPINE\APPS`; whether to hold it to the same rule is in the TODO.

Tests:
`pmwp_objects.rs` (the arguments' struct and the answers read back; handles mapped, found by the package's own ID form, unmapped; without a link a call stays in the process and a Shell handle fails), and `wps_shell_test buspkg` (8 more checks:
`WinCreateObject` of a shadow through the Shell, `WinQueryObject` finding it, `WinSetObjectData`, a refused class making nothing locally either, `WinDestroyObject`, its ID gone; a shadow's title refused and the granted file keeping its name), with the Shell's log.
Warpine's choices (unverified):
the handle class and the profile's records, the routing only for processes with a bus policy, no fallback after a refusal, the 5 s wait.

## Addendum: step 4, in part (2026-12-07)

At its start, after reading the packages in `C:\WARPINE\APPS`, the Shell (`package_objects`) removes every object recorded in `WrpWPS:Owners` whose owner no installed package has, and the record with it, counting them among the start line's "removed", as it removes an uninstalled package's program object.
A package run from elsewhere, never installed, loses its objects at the Shell's next start too:
an object outlives its package only while the package is installed. The Settings notebook's line naming an object's package is still to do (in the TODO):
it needs a GUI-script test of a package's object's Settings view.

Tests: `workplace_shell_process_carries_out_object_calls`:
the two shadows `wps_shell_test buspkg` leaves are in the profile, and once the package is uninstalled the next start removes them (4 removed with the two program objects) and their IDs and owners' records are gone.
Warpine's choices (unverified): removal at the Shell's start, packages never installed included.

## Addendum: opening a package's shadow of a file (2026-12-07)

`OpenObject` of a package's own shadow opened the shadowed file with `open_default`, that is with the program the user associated with it, while `OpenFile` (ADR-0167 step 3) opens a package's file only with a program in `C:\WARPINE\APPS`:
a shadow let a package start any associated program on a file it may read. The Shell now opens a package's shadow of a file or directory (`shadowed_file`:
a `WPShadow` whose object is a `WPFileSystem`) exactly as `OpenFile` does (`open_for_package`):
no program or script, its grant asked again (it may have changed since the shadow was made), and only with a program in `C:\WARPINE\APPS`; a refusal is `org.warpine.Shell.Denied`.
Its shadows of its own abstract objects (its program objects) open as before.

Tests: `wps_shell_test buspkg` (3 more checks:
a shadow of a granted file no program in `C:\WARPINE\APPS` opens is refused when opened; its shadow of a file of its own type opens with its own program).
Warpine's choice (unverified): the same rule as `OpenFile`.

## Addendum: step 4, the Settings line (2026-12-07)

The General page of an object's Settings notebook (`sdk/wps/wpsettings.c`) reads the Shell's owners' record by the object's ID (`WrpWPS:Owners`, the user profile) and, when there is one, shows "Made by package <ID>" below the Template check box (a static text, ID 102).
The page is libwps code, in whichever process shows the notebook; the record is the Shell's, which packages cannot write (their processes have profiles of their own).
With removal on uninstall (the addendum before), step 4 is done.

Tests: `wps_object_test` (2 more checks: a card whose ID has an owner's record names `org.example.pkg` on its General page; the user's own card has no such line). Warpine's choices (unverified): the line's text and place.

## Addendum: a name for a program inside a package (2026-12-07)

Step 2 left a program object of **another** of a package's programs for later: outside the package's own process nothing could name such a program.
A program inside a package is now named through its package's file:
**the `.WAP`'s OS/2 path, then the program's path in the package** (`C:\WARPINE\APPS\TOOLS.WAP\BIN\CONV.EXE`).
`resolve_program` (`process.rs`, shared by `DosExecPgm`, `WinStartApp` and `DosQueryAppType`) splits a qualified name at its first folder ending in `.WAP` (`split_package_name`); when that names a host file and the rest a file in the package (`vfs_package::program_in_package`:
a package path as a manifest's, read from the `.WAP` at most 1 GB), the program is `ProgramFile::InPackage`:
started as `warpine <the .WAP>` with `WARPINE_PACKAGE_PROGRAM` naming it, as a package's process starts its own other programs, so it runs under the package's manifest, signature and grants.
It starts in the package's data folder, as the main program does:
only a program the package itself started (the starter's inherited folders name the same ID) keeps the directories it was given; before, every program named by `WARPINE_PACKAGE_PROGRAM` kept them, and one started from outside began in a directory its package may not reach.
Its bytes (the type, `DosQueryAppType`, `WinStartApp`'s check that it is a program) are read from inside the package (`lx_loader::ModuleFile::InPackage`).
No drive changes: the `.WAP` stays a file to `DosOpen` and the folders' listings; only the program-starting calls read through it.

The Shell's `CreateObject` for a package takes `EXENAME` naming another of its programs by its path in the package (relative, no `.` or `..` part, no drive, an `.EXE`), checks with `DosQueryAppType` that it is an OS/2 program in the package, and writes that name (`EXENAME=C:\WARPINE\APPS\<file>.WAP\BIN\TOOL.EXE`); the main program is written as the `.WAP` alone, as before.
A `WPProgram` whose program lies inside a package shows the package's icon (`wppgm.c`, `package_of`).

Not done: `ICONFILE` / `ICONRESOURCE` from a package's own files.
Unlike a program, which a child process reads, an icon file is read by the Workplace classes in the process that shows the object, through the drives (`WinLoadFileIcon`, `DosOpen`):
a file inside a `.WAP` would need the drives to read through a package's file, a VFS change of its own (in the TODO).

Tests: `wps_shell_test buspkg` (6 more checks:
a program object of `BIN\TOOL.EXE`, opened by the Shell outside the package;
none of a program the package does not hold, of a file in it that is no program, of a path with `..`), the Shell's log and the package's data folder in `workplace_shell_process_carries_out_object_calls` (the setup string through the `.WAP`;
the tool, run by its object, notes `OPENED.TOOL.SHTEST` there); `process.rs` unit tests of `split_package_name` and of resolving a program inside a package file.
Warpine's choices (unverified):
the name's form, an `.EXE` only, the 1 GB bound, the data folder as its starting directory, the package's icon on such an object.

## Addendum (2026-12-13): a package's own icon file, read through its `.WAP` (round five)

- **The gap:** `ICONFILE` / `ICONRESOURCE` from a package's own files was left out:
  an icon file is read by the Workplace classes in the process that shows the object, through the drives, and the drives read nothing inside a `.WAP`; libwps did not handle `ICONFILE` at all.
- **The drives read inside a `.WAP`.**
  A path whose part before the last names a `.WAP` *file* of the drive (`C:\WARPINE\APPS\X.WAP\ART\APP.ICO`) is read through that package (`DriveManager::package_part`):
  `DosOpen` read-only, `DosQueryPathInfo` and the whole-file reads (`read_plan`).
  The `.WAP` is opened beneath the drive's root and its bytes read from that descriptor (`open_package`, `package_backend`), so a link swapped in leads nowhere outside the drive and what is read is what was opened; every change inside is refused (`ERROR_WRITE_PROTECT`); a junk `.WAP` is no folder (`ERROR_PATH_NOT_FOUND`); a folder named `.WAP` stays a folder.
  An open handle reads through a kept view of the package, a drive number past Z (`PACKAGE_VIEW_BASE + i`) that no path names:
  four views at most (`MAX_PACKAGE_VIEWS`), each package at most 256 MB (`MAX_PACKAGE_VIEW_BYTES`); a view is kept while its file's identity (device, inode, size, modification time) holds, read again once the file is replaced, and given to another package when no handle uses it; with a handle on each, one more is refused (`ERROR_TOO_MANY_OPEN_FILES`).
  A package's confined process still reads only what its Landlock rules allow (its own `.WAP`): another's opens nothing.
- **`WinLoadFileIcon` / `WinFreeFileIcon`** (PMWP.209 / 216, the PM Reference) give a file's icon in the Reference's order as far as Warpine has them:
  its `.ICON` extended attribute (`EAT_ICON`, 0xFFF9 in `<bsedos.h>`), the `.ICO` file of its name in its folder (an `.ICO` file's own), a program's own icon (its first `RT_POINTER` resource, `LxFile::resource_bytes`), then the icon library's folder, program or data file picture;
  a new pointer either way, freed as `WinDestroyPointer` frees it; NULLHANDLE (`PMERR_RESOURCE_NOT_FOUND`) for a file that is not there.
- **libwps `ICONFILE=file`:**
  the object's icon from `WinLoadFileIcon`, its own (`OBJSTYLE_NOTDEFAULTICON`), the file kept with the state (`iconFile`, restored with it).
  **The Shell for a package** (`org.warpine.Shell`) takes `ICONFILE` naming an `.ICO` file by its path in the package (relative, no `..`), checks it is there (through the `.WAP`), and writes it as its path through the package's file in `C:\WARPINE\APPS`.
- **Left:**
  `ICONRESOURCE` (a module's resource; its module inside a `.WAP` would load through the package's DLL search); listing a folder inside a `.WAP` (`DosFindFirst`); `WinLoadFileIcon`'s per-type rules (DOS and Windows programs, associated programs' data icons) and `WinSetFileIcon`.
- **Warpine's own (unverified):**
  the view bounds; every `WinLoadFileIcon` pointer a private copy whatever `fPrivate` asks; the library pictures for the kinds (`folder`, `application-x-executable`, `text-x-generic`); a program known by its extension (`.EXE`, `.COM`, `.CMD`, `.BAT`).
- **Tests:**
  `vfs_package.rs`'s `files_inside_a_wap_of_a_drive_are_read_through_it` (reads, case, whole-file reads, a missing entry, a junk `.WAP`, a folder named `.WAP`, writes refused, a replaced `.WAP` read again, the views' bound and reuse); `pm_pointer.rs`'s `file_icons_come_from_icon_files_inside_packages_too`; `wps_shell_test buspkg` (58 checks:
  a program object with an icon file of its own, none from outside the package or not in it).

## Addendum (2026-12-13): packages read once, outside the lock, within bounds (code review, round five)

- **The findings:**
  every open of a file inside a `.WAP` inflated its own copy of it, with no shared bound, and a guest can write a `.WAP` to its drive (a 1 GB entry of zeros in an 11 MB file, opened eight times).
  Packages were read and parsed, up to 256 MB, under the drive manager's lock (ADR-0168: it guards the tables only), again at each path query or whole-file read.
  Views were kept after their last handle closed (up to 4 × 256 MB). And "create if new" asked the drive, not the package, whether a file inside exists.
- **The decisions:**
  - The opens of an entry share one inflated copy; a package holds at most 256 MB inflated at once (`MAX_INFLATED_BYTES`), each entry counted once; an open past it fails with `NOT_ENOUGH_MEMORY`.
  - A call reaching into a `.WAP` (`DosOpen`, `DosQueryPathInfo`, `WinLoadFileIcon`, whole-file reads) first reads and parses the package with the lock let go (`vfs::ready_package`:
    opened beneath the drive's root under the lock, read from that descriptor after it, kept if no one kept it meanwhile).
    Path queries and whole-file reads use the packages kept for looks (at most 4, 64 MB together, the newest always kept), which a view takes instead of reading again; other callers that find none read it under the lock and keep it.
  - A view whose last handle closes goes back among the looks, within their bounds.
  - Whether a file inside exists, for "create if new", is the package's to say.
- **Warpine's own (unverified):** the 256 MB inflated bound, the 4 looks and 64 MB.
- **Tests:** `vfs_package.rs`'s `the_opens_of_an_entry_share_its_inflated_bytes_within_a_bound` and `packages_are_read_once_and_their_views_let_go`.

## Addendum (2026-12-13, round six): ICONRESOURCE, and listings inside a `.WAP`

- **`ICONRESOURCE=id,module`** (the Workplace Shell Reference's setup key) sets an object's icon from icon resource `id` of `module`.
  Loading the module (`DosLoadModule`, then `WinLoadPointer`) would run its initialisation code in the caller, and the Workplace Shell reads packages' modules unconfined, so Warpine reads the resource from the module's file instead, without loading it:
  **`WrpLoadModuleIcon(PCSZ pszModule, ULONG idIcon)`** (WARPINE.40, `pm_pointer.rs`).
  A plain module name is searched for as `DosLoadModule` searches (`find_dll_path`); a path is read through the drives, a `.WAP` included (the package read with the drive manager's lock let go, `ready_package`); the resource is found by id (`LxFile::resource`) and decoded as `WinLoadPointer` decodes it (a bitmap array's larger and mini entries too).
  A built-in module (no file), a missing module or resource, or an id past 16 bits gives NULLHANDLE (`PMERR_RESOURCE_NOT_FOUND`); at most 16 MB of a module are read.
- **libwps** takes `ICONRESOURCE=` in `wpSetup` and keeps it with the object's state (`iconResource`, restored with it); a module that gives no icon leaves the icon as it was.
- **The Shell for packages** takes `ICONRESOURCE=id,module` from a package when the module is an `.EXE` or `.DLL` path inside the package (no `..`, no drive) that the package holds, and writes it as the module's path through the `.WAP`; any other is refused.
- **Listings inside a `.WAP`:**
  `DosFindFirst` / `DosFindNext` with a path through a `.WAP` of a drive list the package's entries (folders as folders, every file read-only), patterns matched as for host folders, through the package's view (`DriveManager::find_first_at`);
  a search counts as using the view, so it is not given to another package while the search is open, and is let go with the last search or handle (`view_in_use`, `let_go_unused_view`).
- **Tests:**
  `pm_pointer.rs`'s `module_icons_are_read_from_modules_inside_packages`; `vfs_package.rs`'s `a_search_inside_a_wap_lists_the_package`; `wps_shell_test buspkg` (60 checks:
  an icon resource of the package's own module accepted, one of a module outside it, a missing one or no id refused).

**Code review, round six (mid-round).**
`ready_package` let every thread that missed the cache read its own copy of a `.WAP` outside the drive manager's lock at the same time, up to 256 MB each, without bound:
the reads in flight are now reserved by drive, path and identity within `MAX_PACKAGE_BYTES_IN_FLIGHT` (512 MB), a package already being read, or one past that budget, being read by its call under the lock instead (one at a time), and each reservation is given back by a guard however the read ends.
An open that failed inside a package (a missing entry, a change refused, the handle limit) left its view pinned until the slot was reused:
it is let go when nothing else uses it. Tests: `vfs_package.rs`'s `reads_in_flight_are_bounded_and_failed_opens_keep_no_view`.
## Addendum (2026-12-13, round six): CMD.EXE inside a `.WAP`

- **The gap:** CMD.EXE's `TYPE` opened a host file beneath the drive, `COPY` copied host files, and programs were found only as host files, so none reached inside a `.WAP` named by its path through a drive.
- **The decision:**
  - `TYPE` reads a file only the drive reaches (inside a package) through it, whole, up to 64 MB (`TYPE_DRIVE_MAX`, Warpine's own).
  - `COPY` copies out of a package: `DriveManager::copy_plan` reads the source from the package's view, streamed to the target.
    A target inside a package is refused (`ERROR_WRITE_PROTECT`); `copy_file_unlocked` makes the package ready outside the lock first.
  - `DIR` lists inside a package through round six's listings, the package made ready outside the lock.
  - A program named by its path through a `.WAP` is found as `DosExecPgm` finds it: `process::program_in_package_at` (shared by both), its file's identity checked.
    CMD starts it through `ProgramFile` (`command_arg`, and `package_env` set again after `inherit::admit_child`).
- **Tests:** `cmd.rs`'s `type_copy_dir_and_programs_inside_a_wap_file`.

## Addendum 2026-12-16: abstract objects dragged between processes (round eight S8)

A folder view in one process could take only files from another: a dragged object's item names it by its pointer (`ulItemID`), which means nothing elsewhere.
Abstract objects (program objects, shadows, a class's own) live in the user profile, so any process may awaken one by its handle.

**Decision.** `WPAbstract`'s `wpFormatDragItem` saves the object and names its handle in the item's container name (`WRPHOBJECT:` and eight hexadecimal digits).
A folder in another process (the drag's source window not its own, or none) awakens the object by that handle and copies or shadows it. It refuses a move:
the source process keeps its awake copy, which would later save its old folder over the move.

**Left open.** Moving one: the awake object would need one owner, the Shell, reached through `org.warpine.Shell` by the other processes. Its views would then follow changes made elsewhere.

## Addendum 2026-12-18: OS/2 1.x's program list read back in a package

**The gap.** Round nine K5 made `PrfQueryDefinition` and `PrfQueryProgramTitles` read the `WPProgram` objects back from the user profile.
A package's process has a user profile of its own, and its objects are the Shell's (step 3:
its handles `0x0004xxxx` name the Shell's object IDs), so both calls found nothing there. Its `PrfAddProgram` also failed:
it gave the Shell `PROGTYPE`, which step 2 refuses to packages, as it does `STARTUPDIR`.

**The decision.**

- **A new method, `QueryProgram(id)`**, in `org.warpine.Shell` (`sdk/include/wrpsvc.idl`, last in its release order):
  the program object's title, program, parameters, start-up folder, `PROG_*` type (in decimal) and folder (`<WP_DESKTOP>`, `<WP_TOOLS>` or empty), as a `sequence<string>`; an empty one for an object that is no program object.
  A package may ask only of its own objects (`Denied` otherwise).
  The Shell reads them with its own `PrfQueryDefinition`, and the folder by whether its own `PrfQueryProgramTitles` lists the object there, which holds before the folder's directory exists.
- **`PrfQueryDefinition`** in a package's process asks it for one of the package's shell handles.
  **`PrfQueryProgramTitles`** for `SGH_ROOT` (or NULLHANDLE) asks it for each of the package's own objects, at most `MAX_LISTED_PROGRAMS`, and lists those on the desktop.
  Another group lists none, as a package names no folder of the Shell's. The handles are read under the profile's lock, and the Shell is asked after it is let go.
- **`PrfAddProgram` / `PrfChangeProgram`** in a package's process give the Shell no `STARTUPDIR` and no `PROGTYPE`: it sets the package's data folder and takes the type from the program.
- With no Shell answering, the queries find nothing, as before.

**Warpine's choice (unverified):** the method and its answer, and the titles of other groups being none.

Tests: `pmwp_objects.rs`'s `a_shell_string_sequence_is_read_back`; `wps_shell_test buspkg` (77 checks, as a 32-bit and a WE Shell):
`PrfAddProgram` on the desktop through the Shell, its details and its title among the desktop's read back, none for another group, and `PrfRemoveProgram`.
The Shell's log is checked for `bus query program … in <WP_DESKTOP>`.

## Addendum 2027-01-02: what creating again may change

`CreateObject` for an object the package has already (`CO_UPDATEIFEXISTS`) changes its setup but not its title or its class: a shadow's title is the name of the user's file.
A shadow made for a package never stands for another shadow: a chain could hide what is opened, and a circle ended the Shell.
The Shell itself follows at most 16 shadows (`SHD_DEPTH_MAX`) to the object meant.
