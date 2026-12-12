# ADR-0191: Soundness rules for Presentation Manager and SOM / Workplace Shell

- **Status:** Accepted (2026-12-11; the maintainer asked for "a more robust and sound foundation" for the two topics, and chose overflow checks in release builds).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0031 (the test environment), ADR-0112 (fuzzing), ADR-0129 / 0130 (the Workplace classes and their store).
- **Sources:** own design. It changes no documented OS/2 behaviour. Where it picks an error code, that code comes from the PM Reference's list for the call.

## Context

In December 2026, read-only surveys of the PM host code and of SOM and the Workplace Shell found the bounds sound:
- GPI coordinate caps;
- the desktop protocol's size limits;
- the SOM kernel's `MAX_*` limits and registry-checked objects.

The weak points were structural. Each rule below answers one of them.

**Presentation Manager:**
- checks done under one lock and the action under another (`ps_target`, then `expect`);
- references to destroyed windows kept in the window manager;
- handles that alias a newer window once the counter wraps;
- no invariant checks and lock order by convention only;
- failures that set no `PMERR_*`;
- message pushes past the queue cap.

**SOM / Workplace Shell:**
- dispatch on freed objects;
- double frees racing past the kernel's check;
- `libwps` objects left in folder contents after they are freed;
- unguarded statics and lock counts;
- C parsers of stored data with no test of bad input.

Release builds also wrapped integer overflow silently, while debug builds panicked. The same guest input could therefore behave two ways.

## Decision

1. **Release builds check overflow** (`[profile.release] overflow-checks = true`). An intended wrap is written as such (`wrapping_*`). Arithmetic on guest values uses `checked_*` / `saturating_*` and fails the call, never the process.
2. **One lock for check and action.** A PM handler that validates a handle and then acts does both under one `window_mgr` guard. A handle that went away in between is the call's error (`PMERR_INV_HPS`, `PMERR_INVALID_HWND`), never a panic. A failure of the host itself, such as SDL or a vCPU's registers, ends at most that frame or that vCPU, never the desktop server's other clients.
3. **Destruction forgets the window everywhere.** `WindowManager::destroy_window` clears every field that can name a doomed window. A window manager field that holds a handle is added there when it is added.
4. **Handles do not alias soon.** Window handles are handed out in sequence within a slot's range (`following_hwnd`), so a freed handle comes back only after the whole range, about a million windows, has gone by. By then, under rule 3, nothing in the window manager names it; a handle a program kept that long may reach the newer window, as on OS/2.
5. **Invariants are checked.**
   - `WindowManager::check_invariants` covers the tree, the Z-order, focus, capture, owners, presentation spaces and the queues' caps.
   - It runs after each PMWIN / PMGPI call in debug builds, and against seeded random sequences of window operations (`random_window_operations_keep_the_invariants`). Region rasterisation and the desktop server's model are fuzzed (`gpi_region`, `desktop_model`).
   - Lock order is checked in debug builds by `OrderedMutex`, which keeps the levels of `loader/mod.rs`'s list.
6. **Every failing PM call sets its error**, from the PM Reference's list for that call, through `pm_error.rs`'s helpers.
7. **SOM dispatch refuses dead objects.**
   - Method and data resolution check the kernel's instance registry.
   - `somFree` marks an object as being freed before the guest's uninit chain runs, so a second free fails.
   - Unloading classes gives their tokens back.
8. **`libwps` objects leave every list before they are freed:**
   - a folder's content;
   - the awake list;
   - their children's folder pointer.

   Lock counts, finds-or-makes and the details-field chains run under the class library's critical section, so one file has one object.
9. **Stored data is untrusted input.** Object records, state EAs, `.ICONPOS`, `.TYPE`, `SOMIR` files and the shell's pipe messages are each:
   - read with bounds;
   - tested with broken input by a sample mode;
   - fuzzed where the parser is on the host.

## Consequences

- A panic that used to need a race or a corrupt input becomes an error code. One that comes from a bug in Warpine shows in debug builds and fuzzing, close to its cause.
- Release builds pay for the overflow checks, within the noise of `samples/pm_bench`. Three runs of each release build, without and with them (2026-12-11, SDL's dummy driver): GpiBox 41.9–42.7 against 42.2–44.2 µs, GpiLine 42.5–44.2 against 42.8–45.5 µs, GpiText 33.2–34.8 against 33.7–34.0 µs, WinSendMsg 34.7–34.9 against 34.9–35.4 µs, WinPostMsg 61.1–61.2 against 60.7–61.5 µs, a paint cycle 144.9–151.9 against 144.8–148.5 µs.
- New window-manager fields and new PM handlers carry a duty: clear the handle at destruction; validate under the same lock; set the error.

## Warpine's choices (unverified)

- A freed window handle given out again only after its slot's whole range.
- The error codes picked for failures the PM Reference lists more than one code for.
- `wpFree` of a locked object still frees it, after removing it from every list. The WPS Reference does not say that a lock defers deletion.

## Addendum (2026-12-12): enforcement

The rules held by convention, and the v0.0.35 code review still found breaks of rules 2, 3, 6 and 8. A second round (with ADR-0193 for the Control Program) makes them hard to break:

- **Rule 2:** validation hands over its guard. `checked_hwnd` returns the window manager's guard with the handle checked, replacing the bool `pm_check_hwnd`, so a handler cannot check under one lock and act under another without writing a second lock on purpose; `create_ps` refuses a window that is gone.
- **Rule 3:** a unit test destructures `WindowManager` with no `..`, so a new field does not compile until its author files it as holding a handle (cleared in `forget_doomed`, covered by `check_invariants`) or not. Call chains that carry a window check it again when they end.
- **A thread's end** (as ADR-0193 rule 4): the PM maps keyed by thread, vCPU or queue (`track_held`, the last error, `error_infos`, owner drawing, the drag session, pointers, the clipboard) are cleared by one function called from `end_thread`.
- **Rule 6:** a table-driven test calls every PMWIN / PMGPI entry point with bad arguments and asserts that a failure sets an error; the entries exempt are listed with their reason.
- **Rule 5:** `check_invariants` also runs after PMDRAG, HELPMGR, PMWP and PMCTLS calls and when a call chain ends; a seeded two-thread harness drives shared handles.
- **Rule 7:** every SOM dispatch path checks the instance registry; unloading a class marks its instances dead.
- **Rule 8:** objects are kept across a call by handle, not pointer (menus, drag items); a dormant object closes its views as a freed one does; a debug-only `wrp_wps_check_invariants` checks the lists, lock counts and views after `wpFree`, `wpUnInitData`, `wpAddToContent` and `wpMoveObject`.
- **Rule 9:** the remaining readers of stored data (`.ICONPOS`, trash and location records, saved object data, the shell's pipe) get bad-input modes, and the remaining host parsers (DDE, drag structures, stored window positions, dialog structures, control data, …) a fuzz target.

## Addendum 2026-12-12: serials for objects kept across a call (code review)

libwps keeps a list of the process's live objects (`wpInitData` to the start of `somDestruct`), each with a serial never given to another object of the process. What keeps an object across a call that may free it keeps its serial and finds it again with `wrp_wps_lock_serial` (locked, or nothing): a folder view's pop-up menu object, the Trash Bin's Delete after its confirmation box. A drag item's `ulItemID` stays the object's pointer, as Workplace programs read it for `DRM_OBJECT`, checked against the live list (an object made at a freed one's address during a drag would pass; unverified, Warpine's own design).

## Addendum 2026-12-12: enforcement, part 2 (round three)

- **Rule 2** (check and act under one lock): `checked_hwnd` for every caller whose action takes the window manager again; `pm_check_hwnd` kept only where nothing follows, so marked; `create_ps` refuses a dead window.
- **Rule 3** (a destroyed window forgotten everywhere): the exhaustive `WindowManager` destructure test; call chains that carry a window end through one check with a defined result per kind when it is gone (`finish_chain`).
- **Rule 6** (a failing call sets its error): the GPI table, and a PMWIN table built the same way from `os2/pm.h`'s prototypes (a bad handle at each call's first handle parameter must record a `PMERR_*`); the exemptions listed in the test with their reasons.
- **Rule 8** (libwps keeps no object past its life): a checked build of libwps (`make -C sdk checked`, `-DWRP_WPS_CHECKED`) runs `wrp_wps_check_invariants` after every change of a list, with each object listed under its own folder and a dying object in none; `wps_object_test` runs against it too, from several threads at once. Views on another thread are closed by their own thread (`WM_WRPCLOSEVIEW`).
- **Rule 9** (stored and guest data untrusted): pure decoders and fuzz targets for the session tables (`session_records`) and PM's guest structures (`pm_structs`), junk modes for the LaunchPad's, `WPProgram`'s and the Trash Bin's records.

