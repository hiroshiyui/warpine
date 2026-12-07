# ADR-0170: The Workplace Shell's object calls for packages

- **Status:** Accepted (2026-12-07); steps 1, 3 and 4 done, step 2 in part, 2026-12-07
- **Date:** 2026-12-07
- **Amends:** ADR-0165 (a package's object calls, today carried out in its own process), ADR-0166 / ADR-0167 (`org.warpine.Shell` gains methods for packages)
- **Sources:**
  - IBM, *Presentation Manager Programming Reference* and *Workplace Shell Programming Reference* (public): `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject`, `WinOpenObject`, `WinQueryObject`, the setup strings of `WPObject`, `WPProgram`, `WPShadow` and `WPFolder`, and the object IDs `<WP_…>`.
  - Flatpak's portals as a model, public: a sandboxed application asks a service outside it, which decides by the application's identity and the user's choices; no object of the desktop is reached directly. Nothing of their interfaces is used.
  - ADR-0130 (Workplace objects by handle), ADR-0162 (the Workplace Shell process), ADR-0165 (packages), ADR-0167 (`QueryCaller`, grants).

## Context

A package's process is kept from `\PIPE\WARPINE\*` (ADR-0165 addendum): the Workplace Shell runs unconfined, and would carry out any object call for it, including creating a program object that runs anything outside the sandbox. So a package's object calls run in its own process, against its own profile (`C:\WARPINE\DATA\<ID>\OS2.INI`), as when no shell runs. That is safe but useless: an object a package makes, say a program object for its second program or a shadow of a document on the desktop, lives in a profile only that package reads, and no folder of the user's desktop shows it.

ADR-0167 gave the Shell the means to know a caller (`QueryCaller`, by registration, not by claim) and its folders, and opened files for packages by those rules (step 3). Object calls need rules of their own: who owns an object, which classes a package may make, which setup keys it may give.

## Decision

1. **Over the bus, not the pipe.** `org.warpine.Shell` (`sdk/include/wrpsvc.idl`) gains `CreateObject(class, title, setup, location, flags)`, `SetObjectData(id, setup)`, `DestroyObject(id)` and `OpenObject(id)` for packages, objects named by their object ID (`<…>`), never by handle (a handle names any object of the session). In a package's process, `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject` and `WinOpenObject` go there when the Shell is reachable, and run in its own process as today otherwise. Programs outside packages keep the pipe, unchanged.

2. **Every object a package makes is its own.** The Shell records the creating package's ID with the object (an extended attribute of its state, written by the Shell alone). A package may change, open or destroy only its own objects; another's, or the user's, answer `org.warpine.Shell.Denied`. Its object IDs are its own too: `<PKG_<ID>_name>`, the prefix added by the Shell when missing, any other `<…>` refused.

3. **Which classes.** `WPProgram`, whose `EXENAME` is a program of the calling package itself (in its `.WAP`, by path in it; the Shell writes the package's file and `WARPINE_PACKAGE_PROGRAM`), and `WPShadow` of one of its own objects or of a file its grants hold (by the real-name rule of ADR-0167 step 3). No other class: no `WPFolder` (a folder on drive C is a place to write; its data folder is there already), no class registered by a DLL (it would run unconfined in the Shell).

4. **Which setup keys.** Of `WPObject`'s: `TITLE`, `OBJECTID` (decision 2), `ICONFILE` / `ICONRESOURCE` only from its own package, `HELPPANEL`, the `NO…` flags that only take abilities away (`NODELETE` and `NOMOVE` not: the user stays master of the desktop), `DEFAULTVIEW`; of `WPProgram`'s: `EXENAME` (decision 3), `PARAMETERS`, `MINIMIZED`, `MAXIMIZED`, `NOAUTOCLOSE`, `ASSOCFILTER` / `ASSOCTYPE` only as its manifest's `[file-types]`; never `STARTUPDIR` (its data folder, always), `SET=` (its environment is Warpine's to set), `PROGTYPE` (from its program). An unknown or refused key refuses the whole call, so nothing is half made.

5. **Where.** `location` is `<WP_DESKTOP>`, the Programs folder `<WP_PROGRAMSFOLDER>` or a folder object the package owns; the Shell may limit how many objects one package keeps (64) to keep the desktop the user's.

6. **What the user sees.** Each object a package made shows its package in its Settings notebook (the General page), and uninstalling the package (its `.WAP` leaving `C:\WARPINE\APPS`) removes its objects at the Shell's next start, as its program object is removed today.

7. **Steps.** (1) The IDL methods, ownership and object IDs, `WPShadow` of a granted file; (2) `WPProgram` for its own programs and the setup keys; (3) the package's `Win*Object` calls routed to the Shell, with the in-process fallback; (4) the Settings page and removal on uninstall. Each with tests, and an addendum here.

## Consequences

- **What packages gain:** program objects and shadows on the user's desktop, made by the Shell for them, within rules that never run anything outside the package's sandbox.
- **What it costs:** a second object model for packages (by ID, owned) beside the session's (by handle); a list of classes and keys to keep up as the Shell grows; programs ported from OS/2 that make other classes (folders, templates) get `Denied` inside a package and must be adapted or run outside one.
- **Compatibility:** nothing changes outside packages. Inside, a call that used to succeed against the package's own profile may now be refused by the Shell; where the Shell cannot be reached the old behaviour stays.
- **Warpine's choices (unverified):** all of it: the methods, IDs by `<PKG_<ID>_…>`, ownership in an extended attribute, the classes, keys and locations allowed, the 64-object limit, the Settings page's line, removal on uninstall.

## Addendum: step 1 (2026-12-07)

`org.warpine.Shell` has `CreateObject(className, title, setup, location, flags)` (the new object's ID, `""` when not made), `SetObjectData(id, setup)` and `DestroyObject(id)` beside `OpenObject`, which a package may now use on its own objects (`apps/wpshell/wpshell.c`). For a package:

- **Ownership** is recorded in the user profile, application `WrpWPS:Owners`, key the object ID, value the package ID, not in an extended attribute: a shadow or program object is abstract and has no file to hold one, and the user profile is kept from packages' processes (ADR-0169 addendum). A destroyed object's record goes with it.
- **IDs:** an `OBJECTID` `<name>` becomes `<PKG_<ID>_name>`; one already prefixed must carry the caller's own ID; one holding `<`, `;` or `,` is refused. Without an `OBJECTID` the Shell gives the first free `<PKG_<ID>_OBJECT<n>>`. `SetObjectData`, `DestroyObject` and `OpenObject` refuse any ID without the caller's prefix (`Denied`), and an existing object it did not make; an own ID with no object answers `FALSE`.
- **Classes:** `WPShadow` only for now (`WPProgram` is step 2), its `SHADOWID` one of the package's own objects or a file its grants or data folder hold (`WrpBusQueryCallerAccess`, as `OpenFile`), never a program or script.
- **Keys:** `TITLE`, `OBJECTID`, `SHADOWID`, `DEFAULTVIEW`, and `NOCOPY`, `NODRAG`, `NODROP`, `NOLINK`, `NOSHADOW`, `NOPRINT`, `NORENAME`, `NOSETTINGS` with the value `YES` only; any other key, or `NO`, refuses the whole call. `OBJECTID` and `SHADOWID` are refused by `SetObjectData`: an object keeps its ID and what it shadows. `ICONFILE`, `ICONRESOURCE` and `HELPPANEL` wait for step 2, which reads a package's own files.
- **Locations:** `<WP_DESKTOP>` and `<WP_TOOLS>` (Productivity, where the Shell already puts packages' program objects; Warpine has no `<WP_PROGRAMSFOLDER>`). No folder of the package's own yet, as it may make no folder.
- **Flags:** `CO_FAILIFEXISTS`, `CO_REPLACEIFEXISTS`, `CO_UPDATEIFEXISTS`; replacing or updating only an object it owns. At most 64 objects per package.
- **Programs outside packages** may use the same methods unrestricted, as they could the pipe; `CreateObject` then answers the `OBJECTID` they gave.

Tests: `workplace_shell_process_carries_out_object_calls` runs `wps_shell_test buspkg` (15 more checks: shadows of a granted file, of a data-folder file and of its own object; none of a file outside its grants, of a script or of the user's objects; no other class, location, refused key or other package's ID; `SetObjectData` and `DestroyObject` on its own and not on the user's) and reads the shell's log. Warpine's choices (unverified): all of the above.

## Addendum: step 2, in part (2026-12-07)

A package may make a `WPProgram` too, of its **main program** only: `EXENAME` must be its manifest's `program` (by name, any case), and the Shell writes the package's own `.WAP` in `C:\WARPINE\APPS` instead (`package_file`, found as `package_objects` finds packages: a name with `;`, `,` or `>` left out), so the object starts the package as its program object in Productivity does, confined as ever. A package not installed in `C:\WARPINE\APPS` gets `Denied`. Its keys are now per class (`package_keys`): every object takes `TITLE`, `OBJECTID`, `DEFAULTVIEW`, `HELPPANEL` (a number up to 65535, rewritten as one) and the eight `NO…` styles; a shadow `SHADOWID`; a program object `EXENAME`, `PARAMETERS`, `MINIMIZED`, `MAXIMIZED` and `NOAUTOCLOSE` (the three styles `YES` only). `STARTUPDIR`, `SET` and `PROGTYPE` stay refused, and `SetObjectData` refuses `EXENAME` as it does `SHADOWID`: an object keeps its program. The Shell's log shows the setup string it made.

Left for later, in the TODO: a program object of **another** of the package's programs. A program of a package is started by its path in the package's folder (`C:\WARPINE\PACKAGES\<ID>\…`), which only the package's own process mounts; a starter outside it (the Shell, a program object) has no name for it yet, nor a way to read its type from inside the `.WAP`. That needs a name for a program inside a package (an addendum of its own). `ICONFILE` / `ICONRESOURCE` from the package's own files wait for the same reading.

Tests: `wps_shell_test buspkg` (8 more checks: a program object of its own program with its keys; none of another program, none without `EXENAME`, no `STARTUPDIR`, no program key on a shadow; its parameters changed but not its program; destroyed), and the Shell's log in `workplace_shell_process_carries_out_object_calls` (the setup string with the `.WAP`'s path). Opening such an object is the same as opening the package's program object, tested by step 5 of ADR-0165; not again here. Warpine's choices (unverified): the main program only, the keys per class, `HELPPANEL`'s range.

## Addendum: step 3 (2026-12-07)

In a package's process (one with a bus policy), `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject` and `WinOpenObject` go to `org.warpine.Shell` over the process's own bus link (the one it opened before its sandbox closed), in `src/loader/pmwp_objects.rs`. The arguments are the struct the Shell's skeleton takes (named after the method, its members as in `wrpsvc.idl`), the text as UTF-8 from the process codepage. The Shell's object IDs are not handles, so an object made there gets a handle of the process's own class `0x0004xxxx`, recorded with the Shell's ID in the package's own user profile (`WrpWPS:ShellObjects`, handle to ID; `WrpWPS:ShellIDs`, ID to handle): `WinQueryObject("<name>")` finds it as `<PKG_<ID>_name>`, in later runs too. A destroyed object (or one the Shell no longer has) loses its handle.

What the Shell answers decides: a result is the call's; an error (`org.warpine.Shell.Denied`, a bad call) fails the call (NULLHANDLE, FALSE) with no fallback, so a package cannot get by refusal what the Shell would not do; only when no Shell answers (no bus link, no Shell to start, 5 s gone) does the call stay in the process against the package's own profile, as before. Moving, copying and making shadows by handle (`WinMoveObject` …) are not routed: the Shell has no methods for them, and they keep failing in a package.

Writing the test found a hole in step 1: `SetObjectData` with `TITLE` on a package's shadow renamed the shadowed file, as `WPShadow`'s `wpSetTitle` renames its object (the Workplace Shell Programming Reference's behaviour), though the package's grant may be read-only. The Shell now refuses a package's `TITLE` on its shadow after creation (at creation it names the shadow only). Its `OpenObject` of its shadow still opens the file with the user's association, where `OpenFile` allows only programs in `C:\WARPINE\APPS`; whether to hold it to the same rule is in the TODO.

Tests: `pmwp_objects.rs` (the arguments' struct and the answers read back; handles mapped, found by the package's own ID form, unmapped; without a link a call stays in the process and a Shell handle fails), and `wps_shell_test buspkg` (8 more checks: `WinCreateObject` of a shadow through the Shell, `WinQueryObject` finding it, `WinSetObjectData`, a refused class making nothing locally either, `WinDestroyObject`, its ID gone; a shadow's title refused and the granted file keeping its name), with the Shell's log. Warpine's choices (unverified): the handle class and the profile's records, the routing only for processes with a bus policy, no fallback after a refusal, the 5 s wait.

## Addendum: step 4, in part (2026-12-07)

At its start, after reading the packages in `C:\WARPINE\APPS`, the Shell (`package_objects`) removes every object recorded in `WrpWPS:Owners` whose owner no installed package has, and the record with it, counting them among the start line's "removed", as it removes an uninstalled package's program object. A package run from elsewhere, never installed, loses its objects at the Shell's next start too: an object outlives its package only while the package is installed. The Settings notebook's line naming an object's package is still to do (in the TODO): it needs a GUI-script test of a package's object's Settings view.

Tests: `workplace_shell_process_carries_out_object_calls`: the two shadows `wps_shell_test buspkg` leaves are in the profile, and once the package is uninstalled the next start removes them (4 removed with the two program objects) and their IDs and owners' records are gone. Warpine's choices (unverified): removal at the Shell's start, packages never installed included.

## Addendum: opening a package's shadow of a file (2026-12-07)

`OpenObject` of a package's own shadow opened the shadowed file with `open_default`, that is with the program the user associated with it, while `OpenFile` (ADR-0167 step 3) opens a package's file only with a program in `C:\WARPINE\APPS`: a shadow let a package start any associated program on a file it may read. The Shell now opens a package's shadow of a file or directory (`shadowed_file`: a `WPShadow` whose object is a `WPFileSystem`) exactly as `OpenFile` does (`open_for_package`): no program or script, its grant asked again (it may have changed since the shadow was made), and only with a program in `C:\WARPINE\APPS`; a refusal is `org.warpine.Shell.Denied`. Its shadows of its own abstract objects (its program objects) open as before.

Tests: `wps_shell_test buspkg` (3 more checks: a shadow of a granted file no program in `C:\WARPINE\APPS` opens is refused when opened; its shadow of a file of its own type opens with its own program). Warpine's choice (unverified): the same rule as `OpenFile`.

## Addendum: step 4, the Settings line (2026-12-07)

The General page of an object's Settings notebook (`sdk/wps/wpsettings.c`) reads the Shell's owners' record by the object's ID (`WrpWPS:Owners`, the user profile) and, when there is one, shows "Made by package <ID>" below the Template check box (a static text, ID 102). The page is libwps code, in whichever process shows the notebook; the record is the Shell's, which packages cannot write (their processes have profiles of their own). With removal on uninstall (the addendum before), step 4 is done.

Tests: `wps_object_test` (2 more checks: a card whose ID has an owner's record names `org.example.pkg` on its General page; the user's own card has no such line). Warpine's choices (unverified): the line's text and place.

## Addendum: a name for a program inside a package (2026-12-07)

Step 2 left a program object of **another** of a package's programs for later: outside the package's own process nothing could name such a program. A program inside a package is now named through its package's file: **the `.WAP`'s OS/2 path, then the program's path in the package** (`C:\WARPINE\APPS\TOOLS.WAP\BIN\CONV.EXE`). `resolve_program` (`process.rs`, shared by `DosExecPgm`, `WinStartApp` and `DosQueryAppType`) splits a qualified name at its first folder ending in `.WAP` (`split_package_name`); when that names a host file and the rest a file in the package (`vfs_package::program_in_package`: a package path as a manifest's, read from the `.WAP` at most 1 GB), the program is `ProgramFile::InPackage`: started as `warpine <the .WAP>` with `WARPINE_PACKAGE_PROGRAM` naming it, as a package's process starts its own other programs, so it runs under the package's manifest, signature and grants. It starts in the package's data folder, as the main program does: only a program the package itself started (the starter's inherited folders name the same ID) keeps the directories it was given; before, every program named by `WARPINE_PACKAGE_PROGRAM` kept them, and one started from outside began in a directory its package may not reach. Its bytes (the type, `DosQueryAppType`, `WinStartApp`'s check that it is a program) are read from inside the package (`lx_loader::ModuleFile::InPackage`). No drive changes: the `.WAP` stays a file to `DosOpen` and the folders' listings; only the program-starting calls read through it.

The Shell's `CreateObject` for a package takes `EXENAME` naming another of its programs by its path in the package (relative, no `.` or `..` part, no drive, an `.EXE`), checks with `DosQueryAppType` that it is an OS/2 program in the package, and writes that name (`EXENAME=C:\WARPINE\APPS\<file>.WAP\BIN\TOOL.EXE`); the main program is written as the `.WAP` alone, as before. A `WPProgram` whose program lies inside a package shows the package's icon (`wppgm.c`, `package_of`).

Not done: `ICONFILE` / `ICONRESOURCE` from a package's own files. Unlike a program, which a child process reads, an icon file is read by the Workplace classes in the process that shows the object, through the drives (`WinLoadFileIcon`, `DosOpen`): a file inside a `.WAP` would need the drives to read through a package's file, a VFS change of its own (in the TODO).

Tests: `wps_shell_test buspkg` (6 more checks: a program object of `BIN\TOOL.EXE`, opened by the Shell outside the package; none of a program the package does not hold, of a file in it that is no program, of a path with `..`), the Shell's log and the package's data folder in `workplace_shell_process_carries_out_object_calls` (the setup string through the `.WAP`; the tool, run by its object, notes `OPENED.TOOL.SHTEST` there); `process.rs` unit tests of `split_package_name` and of resolving a program inside a package file. Warpine's choices (unverified): the name's form, an `.EXE` only, the 1 GB bound, the data folder as its starting directory, the package's icon on such an object.
