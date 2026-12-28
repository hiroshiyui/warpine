# ADR-0130: Workplace objects are created through the user profile until a shell holds them

- **Status:** Accepted; extends ADR-0129 (the WPS classes in the SDK, `WPAbstract`)
- **Addenda:** file objects' handles and moves (2026-12-02), the class registry (2026-12-04), abstract objects in folders (2026-12-05).
- **Amended by ADR-0162:** while a Workplace Shell process runs, the `Win*Object` calls go to it; these records stay the path without one (not yet implemented).
- **Date:** 2026-11-26
- **Sources:** IBM's OS/2 Warp 4 Toolkit *Workplace Shell Programming Reference* (kept in `doc/references/`, cited only):
  `WinCreateObject`, `WinDestroyObject`, `WinSetObjectData` and `WinQueryObject`. The PMWP ordinals 250, 251, 252 and 281 are from Open Watcom's import library.

## Context

On OS/2, the Workplace Shell process holds every Workplace object:
- a program calls `WinCreateObject(class, title, setup, location, flags)`, and the shell makes the object, of a class registered with it, in the folder `location`;
- `WinSetObjectData` sends the shell a setup string for an object;
- `WinDestroyObject` deletes an object.

The handles these calls return are good in every process.

In Warpine, the Workplace classes are guest code linked into the programs that use them (`libwps`, ADR-0129), and there is no shell process yet.
The host can't make a guest SOM object of a class it doesn't have.
What every process does share is the user profile, where `WPAbstract` already keeps its objects and their IDs.

## Decision

1. **The host records; a process makes.**
   - **`WinCreateObject` (PMWP 281)** creates no SOM object:
     - it gives a handle, from the same counter `WPAbstract` uses;
     - it writes a record of the class *without saved values*;
     - it maps the object ID found in the setup string to the handle;
     - it queues the title (as `TITLE=`) and the setup string under the handle, in application `WrpWPS:Pending`.
   - **`WinSetObjectData` (PMWP 250)** queues its setup string for an object that is stored.
   - **`WinDestroyObject` (PMWP 251)** removes the record, the queue and every ID that names the handle.
   - **`WinQueryObject` (PMWP 252)** is unchanged.
   - The handle is good at once, in every process.
2. **`libwps` makes or updates when asked.** `wpclsQueryObject(handle)` handles three cases:
   - **A record without saved values** is an object no process has made yet. `libwps` makes it as `wpclsNew` would:
     `somNew`, the class's title, then `wpSetupOnce` with what was queued (the creation ends, and the record goes, when that fails).
     It then saves the object, so the record now has its values.
   - **A stored object being awakened** gets its queue through `wpSetup` after `wpRestoreState`.
   - **An awake object** gets what was queued since, through `wpSetup`.

   The class is checked only then. It must be registered in the asking process and descend from `WPAbstract`; if it isn't, `wpclsQueryObject` gives NULL and the record stays for a process that has the class.
3. **Flags.** When the setup string's object ID already names a stored object:
   - `CO_FAILIFEXISTS`, the default (and any unknown flag), gives NULLHANDLE;
   - `CO_UPDATEIFEXISTS` queues the title and setup for that object and gives its handle;
   - `CO_REPLACEIFEXISTS` destroys it first.

   The Reference gives the names without values. Warpine's values are 0, 1 and 2.
4. **Setup strings queued in parts.** A queue is setup strings joined with `;`, so the later value of a key is the one that counts:
   `wpScanSetupString` (and the host's `wps_setup::scan`) now gives a key's *last* occurrence.
   The title goes first in the queue, so a `TITLE=` in the setup string, which comes later, wins.

   The format has one limit: a value ending in `^` cannot be followed by another item, because the `;` after it would read as the escape `^;`. `WinCreateObject` therefore drops carets at the end of a title.
5. **The location** is accepted and not used, since there are no folders yet.
6. **Parsing.**
   The host's part of the format and the setup-string rules are in `src/loader/wps_setup.rs`, without a `Loader`, and the `wps_setup` fuzz target checks them (ADR-0112).
   In its first minutes it found both setup-string problems above: a queued value ending in an escaped `^;` joining the next item, and a value ending in `^`.

## Consequences

- A program can create, change and delete Workplace objects by handle and ID as on OS/2. Another program that has the class makes them (`samples/wps_object_test`: "save" creates one without making it, and a later "load" makes it).
- An object exists as a SOM object only in a process that asked for it. A change through `WinSetObjectData` reaches a process holding the object awake when that process next asks for the object, not at once.
- When a Workplace Shell process comes, it can make every recorded object at its start, and these calls can then go to it. The record format stays the same.
- Two processes creating objects at the same moment can race on the handle counter. The profile has no cross-process lock yet.

## Warpine's choices (unverified)

The following are Warpine's own choices, not verified against IBM's Workplace Shell:
- deferred creation;
- the `WrpWPS:Pending` queue;
- the `CO_*` values, and an unknown flag failing;
- the title queued as `TITLE=`, with its trailing carets dropped;
- a key's last occurrence winning;
- the class checked only when the object is made;
- an object whose class is missing left recorded;
- the location unused.

## Addendum (2026-12-02): file objects' handles

`WinQueryObject` also takes "the fully qualified filename of any file or directory" (the Reference) and gives that file's object a persistent handle; `WinQueryObjectPath` (PMWP.263, Warp 3 and later) gives the name back.

- The host keeps the map in the user profile beside the abstract objects' (`WrpWPS:FileHandles`: the name, upper case, to its handle; `WrpWPS:FilePaths`:
  the handle to the name as given), so every process of the session sees the same handle, given at the first request for a name that exists.
- File handles have the high word 3 (`0x0003xxxx`), abstract objects' 2, so `libwps`'s `wpclsQueryObject` knows a file handle and awakens its object from the path (`WinQueryObjectPath`, then `wpclsQueryObjectFromPath`); `WPFileSystem`'s `wpQueryHandle` is `WinQueryObject` of its name.
- Warpine's own (unverified): the ranges and the order of handles; matching names without regard to case; how a handle follows its file (the addendum below).

## Addendum (2026-12-02): handles following any DosMove

A file handle now follows its file through every `DosMove`, not only `libwps`'s own moves and renames: the host's `DosMove` (32-bit, and the 16-bit one over it) re-keys the user profile's map after a move that succeeds.

- **Where**: `dos_move` takes both names fully qualified (`DriveManager::qualified_name`:
  the current directory, `.` and `..` resolved, the caller's case) under the drive manager's lock, moves, unlocks, then calls `wps_files_moved` (`pmwp_objects.rs`), which takes the profiles and then the drives (the lock order).
  `libwps`'s `wpMoveObject` and `wpSetRealName` call `DosMove` and so rely on it; they no longer re-key the map themselves, and move only their awake objects.
- **What**:
  every `WrpWPS:FileHandles` key equal to the old name or under it (`OLD\…`, never a sibling whose name only starts the same) moves to the new name, upper case, and its `WrpWPS:FilePaths` entry becomes the new name followed by the rest as it was given.
  A handle the new name had before (a file deleted, or replaced by the move) is dropped from `WrpWPS:FilePaths`, so it names nothing.
- **Cost**: with no file handle under the old name nothing is written; a move reads the user profile once.
- Warpine's own (unverified): the host doing it in `DosMove`; the stale handle dropped; names not normalized when `WinQueryObject` is given them (a key spelled with `.` or `..` is not matched).

## Addendum (2026-12-04): the class registry

`WinRegisterObjectClass` (PMWP 200), `WinDeregisterObjectClass` (201) and `WinEnumObjectClasses` (205), from the *Workplace Shell Programming Reference* (`OBJCLASS` as in Open Watcom's `pmwp.h`).

- **Where**: the user profile, as the objects are: `WrpWPS:Classes`, the class name to its DLL's name (a string). OS/2 keeps the list in `OS2.INI`; Warpine's session has one user profile, which every process already reads.
- **Registering** records the DLL. The Reference says it need not be present yet, so nothing is loaded or checked then; a class registered again takes the new DLL.
- **Loading**: `libwps` finds a class by name in the process first, else loads it from its registered DLL (`wrp_wps_find_class`, through `somFindClsInFile`). Awakening a stored object and choosing a file object's class both use it.
- **The SDK's classes** (`WPObject` … `WPShadow`) are always registered: `WinEnumObjectClasses` lists them first with the module `PMWP`, as OS/2 keeps them in PMWP.DLL, and they cannot be registered or removed.
- **The list** is a chain of `OBJCLASS` followed by the names, all inside the caller's buffer. A NULL buffer gives the size needed (the Reference); too small a buffer gives FALSE and the size needed.
- **Not yet**: a class DLL derived from a Workplace class.
  `libwps` is linked into each program (ADR-0129), so the DLL's own copy would build a second `WPObject` / `WPAbstract`, and the SOM kernel's lookup by name would then give the DLL's.
  A shared copy of `libwps` is for the Workplace Shell process's ADR to decide. A plain SOM class loads (`samples/wps_object_test`, `WPSPLAIN.DLL`).
  `WinReplaceObjectClass` (219) is not implemented.
- **Warpine's own (unverified)**:
  the store and its key; the SDK's classes listed first, as `PMWP`, and refused for registering and removal; a class registered again taking the new DLL; too small a buffer giving FALSE with the size needed; at most 1024 classes, names of at most 259 bytes without control characters.

## Addendum (2026-12-05): abstract objects in folders

The records had no place for the folder an abstract object is in:
`WinCreateObject`'s location was accepted and not used, and a folder listed only its directory's entries.
A program object made for a folder (`WPProgram`) could not be found there.

- **The store**:
  `WrpWPS:Locations` in the user profile maps an object's handle (eight hex digits, as in `WrpWPS:Objects`) to its folder's handle (four bytes, little-endian).
  A folder is a file-system object, so its handle is its path's file handle, which follows the directory through `DosMove` and renames (addenda above).
  A table of its own leaves the records' format (version 1) as it is.
- **Writers**: the host's `WinCreateObject` records the location it is given when it names a folder: a system folder's ID (`<WP_DESKTOP>`, `<WP_TOOLS>` …:
  its path's handle, also before `libwps` has made the directory), an object ID mapped to a folder's file handle, or the fully qualified name of a directory; `WinDestroyObject` removes the entry with the record.
  In `libwps`, `wpclsNew` of an abstract class with a folder records it, `WPAbstract`'s `wpMoveObject` records the new one, and `wpFree` removes the entry.
- **Readers**:
  `WPFolder`'s `wpPopulate` (all objects, not only folders) awakens each object recorded in the folder and adds it to the contents, once; it then answers `wpQueryFolder` with that folder.
  An object not yet listed by any folder has no folder.
- **Not yet**: shadows and copies of abstract objects follow from `wpclsNew` (recorded); a folder deleted leaves its objects' entries, which name no folder then (they show in none).
- **Warpine's own (unverified)**: the table and its format; the location resolved when the object is created (a folder made later under the same path is the same folder, by its file handle).
- **Tests**:
  `wps_object_test`'s location checks (created in a folder, listed when it populates — awakened from the profile, moved, listed once, the entry gone with the object); the host's recording in `create_records_the_folder_its_location_names`; program objects for the installed applications in Productivity (ADR-0150 addendum).

## Addendum (2026-12-11): the profile's lock and one handle allocator

The race this record left (two processes creating objects at once could take the same handle) was wider than the counter:
every `Prf*` write loads, changes and saves the whole file, so two processes writing at once lost each other's keys, whatever they were.

- **The lock.**
  A write of a profile holds an open-file-description lock on the first byte of its lock file, `C:\OS2\LOCKS\<hash>.LCK` (a hash of the profile's drive and path) beside it (`profile::lock`, through the drive's backend, so opened beneath the drive's root), for its whole read, change and save (`ProfileTable::write`).
  It covers every process that writes the file, whatever its session.
  It is re-entrant within a process (`ProfileTable::with_lock`), and `Workplace::with_store` holds it for a whole call, so a handle and its record are one step for every process.
  A writer waits for another's lock up to 5 s, then writes without it (a process hanging with it must not stop the others), and the lock goes when its handle closes, also when the process dies.
- **One allocator.** `libwps`'s `WPAbstract` took its handles with its own read-modify-write of `WrpWPS:Handles/Next`.
  It now calls `WrpWpsReserveHandle(pszClass, phobj)` (WARPINE.36, Warpine's own), which gives out the handle and writes its record (the class, no saved values yet:
  an object no process has made, which the Workplace Shell makes at its start if the caller never completes it) under the lock.
- **Threads.** `libwps`'s lists and caches are read and changed in critical sections (`DosEnterCritSec`), as its icon caches were:
  the awake objects and files, the help instances, the folders' sort table, the views' frames and pages' help, the pickers' count; PM calls stay outside them.
- **Still open (`doc/TODOs.md`):**
  the details views' field chains are statics linked at each `wpclsQueryDetailsInfo`, so two threads asking two classes at once can still cross them; two threads asking for the same file's object at the same instant can each make one.
- **Warpine's own (unverified):** the lock file's name and the 5 s wait; `WrpWpsReserveHandle` and its ordinal.
- **Tests:**
  `concurrent_writers_of_one_profile_lose_no_keys` (two loaders on one drive, 40 writes each; it fails without the lock), `a_reserved_handle_is_recorded_at_once`, and `wps_object_classes_built_by_gcc_and_clang_run`'s two programs making 30 objects each at once, all 60 found under their own handles.
