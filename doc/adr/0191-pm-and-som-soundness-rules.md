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
2. **One lock for check and action.** A PM handler that validates a handle and then acts does both under one `window_mgr` guard.
   A handle that went away in between is the call's error (`PMERR_INV_HPS`, `PMERR_INVALID_HWND`), never a panic.
   A failure of the host itself, such as SDL or a vCPU's registers, ends at most that frame or that vCPU, never the desktop server's other clients.
3. **Destruction forgets the window everywhere.** `WindowManager::destroy_window` clears every field that can name a doomed window. A window manager field that holds a handle is added there when it is added.
4. **Handles do not alias soon.**
   Window handles are handed out in sequence within a slot's range (`following_hwnd`), so a freed handle comes back only after the whole range, about a million windows, has gone by.
   By then, under rule 3, nothing in the window manager names it; a handle a program kept that long may reach the newer window, as on OS/2.
5. **Invariants are checked.**
   - `WindowManager::check_invariants` covers the tree, the Z-order, focus, capture, owners, presentation spaces and the queues' caps.
   - It runs after each PMWIN / PMGPI call in debug builds, and against seeded random sequences of window operations (`random_window_operations_keep_the_invariants`).
     Region rasterisation and the desktop server's model are fuzzed (`gpi_region`, `desktop_model`).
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
- Release builds pay for the overflow checks, within the noise of `samples/pm_bench`.
  Three runs of each release build, without and with them (2026-12-11, SDL's dummy driver):
  GpiBox 41.9–42.7 against 42.2–44.2 µs, GpiLine 42.5–44.2 against 42.8–45.5 µs, GpiText 33.2–34.8 against 33.7–34.0 µs, WinSendMsg 34.7–34.9 against 34.9–35.4 µs, WinPostMsg 61.1–61.2 against 60.7–61.5 µs, a paint cycle 144.9–151.9 against 144.8–148.5 µs.
- New window-manager fields and new PM handlers carry a duty: clear the handle at destruction; validate under the same lock; set the error.

## Warpine's choices (unverified)

- A freed window handle given out again only after its slot's whole range.
- The error codes picked for failures the PM Reference lists more than one code for.
- `wpFree` of a locked object still frees it, after removing it from every list. The WPS Reference does not say that a lock defers deletion.

## Addendum (2026-12-12): enforcement

The rules held by convention, and the v0.0.35 code review still found breaks of rules 2, 3, 6 and 8. A second round (with ADR-0193 for the Control Program) makes them hard to break:

- **Rule 2:** validation hands over its guard.
  `checked_hwnd` returns the window manager's guard with the handle checked, replacing the bool `pm_check_hwnd`, so a handler cannot check under one lock and act under another without writing a second lock on purpose; `create_ps` refuses a window that is gone.
- **Rule 3:**
  a unit test destructures `WindowManager` with no `..`, so a new field does not compile until its author files it as holding a handle (cleared in `forget_doomed`, covered by `check_invariants`) or not.
  Call chains that carry a window check it again when they end.
- **A thread's end** (as ADR-0193 rule 4):
  the PM maps keyed by thread, vCPU or queue (`track_held`, the last error, `error_infos`, owner drawing, the drag session, pointers, the clipboard) are cleared by one function called from `end_thread`.
- **Rule 6:** a table-driven test calls every PMWIN / PMGPI entry point with bad arguments and asserts that a failure sets an error; the entries exempt are listed with their reason.
- **Rule 5:** `check_invariants` also runs after PMDRAG, HELPMGR, PMWP and PMCTLS calls and when a call chain ends; a seeded two-thread harness drives shared handles.
- **Rule 7:** every SOM dispatch path checks the instance registry; unloading a class marks its instances dead.
- **Rule 8:**
  objects are kept across a call by handle, not pointer (menus, drag items); a dormant object closes its views as a freed one does; a debug-only `wrp_wps_check_invariants` checks the lists, lock counts and views after `wpFree`, `wpUnInitData`, `wpAddToContent` and `wpMoveObject`.
- **Rule 9:**
  the remaining readers of stored data (`.ICONPOS`, trash and location records, saved object data, the shell's pipe) get bad-input modes, and the remaining host parsers (DDE, drag structures, stored window positions, dialog structures, control data, …) a fuzz target.

## Addendum 2026-12-12: serials for objects kept across a call (code review)

libwps keeps a list of the process's live objects (`wpInitData` to the start of `somDestruct`), each with a serial never given to another object of the process.
What keeps an object across a call that may free it keeps its serial and finds it again with `wrp_wps_lock_serial` (locked, or nothing):
a folder view's pop-up menu object, the Trash Bin's Delete after its confirmation box.
A drag item's `ulItemID` stays the object's pointer, as Workplace programs read it for `DRM_OBJECT`, checked against the live list (an object made at a freed one's address during a drag would pass; unverified, Warpine's own design).

## Addendum 2026-12-12: enforcement, part 2 (round three)

- **Rule 2** (check and act under one lock): `checked_hwnd` for every caller whose action takes the window manager again; `pm_check_hwnd` kept only where nothing follows, so marked; `create_ps` refuses a dead window.
- **Rule 3** (a destroyed window forgotten everywhere): the exhaustive `WindowManager` destructure test; call chains that carry a window end through one check with a defined result per kind when it is gone (`finish_chain`).
- **Rule 6** (a failing call sets its error):
  the GPI table, and a PMWIN table built the same way from `os2/pm.h`'s prototypes (a bad handle at each call's first handle parameter must record a `PMERR_*`); the exemptions listed in the test with their reasons.
- **Rule 8** (libwps keeps no object past its life):
  a checked build of libwps (`make -C sdk checked`, `-DWRP_WPS_CHECKED`) runs `wrp_wps_check_invariants` after every change of a list, with each object listed under its own folder and a dying object in none; `wps_object_test` runs against it too, from several threads at once.
  Views on another thread are closed by their own thread (`WM_WRPCLOSEVIEW`).
- **Rule 9** (stored and guest data untrusted): pure decoders and fuzz targets for the session tables (`session_records`) and PM's guest structures (`pm_structs`), junk modes for the LaunchPad's, `WPProgram`'s and the Trash Bin's records.


## Addendum 2026-12-12: Workplace objects' lifetime across threads (rule 8)

What round three's review left open, decided:

1. **One critical section for an object's folder and the lists.**
   - `wrp_wps_move_content` (`wpfolder.c`) takes an object out of every other folder's list (their listing locks given back there), records its folder and lists it in the new one, in one critical section.
   - `wpMoveObject` (`WPObject`'s and `WPFileSystem`'s) and a populate's `wrp_wps_add_located` use it, so a move and a populate of one object on two threads leave it listed once, in the last one's folder.
   - `wrp_wps_add_located` asks nothing of a looked-up object any more: another thread's `wpFree` may have freed it since the look-up, and the list's live check settles that.
2. **An orphaned view asks nothing of its object.**
   `wrp_wps_view_orphaned(hwnd)` walks up from any window of a view (its frame, client, a page) to its frame's record:
   once `wrp_wps_close_view_later` has orphaned it, the folder view's client, the Settings view's client, its pages and their Help ask nothing of the object until the view's own thread destroys the frame.
   - A message the view's thread was already handling when the object was freed is not covered: that would need the freeing thread to wait for the view's thread, which can deadlock when that thread waits for it.
3. **`wpFree` does not wait for other threads' locks.** A lock is not attributed to a thread:
   the class library's look-ups return objects locked, and programs free them without unlocking, so a free deferred until the last unlock would never come.
   A pointer kept across a call on another thread is kept as its serial (`wrp_wps_serial` / `wrp_wps_lock_serial`), as the pop-up menus and drags keep theirs.

Unverified (Warpine's own choices): the move semantics of a populate (the last one wins); `wpFree` not deferred. Tests:
`wps_object_test`'s location check (a populate moving an object located elsewhere out of its old list, and back by `wpMoveObject`) and view-thread check (a view held off its loop is orphaned at its frame, client and a child, and not before), both also under the checked libwps (421 checks).

## Addendum (2026-12-13): an object is taken only once it is whole

- **The race:**
  a file's object (`awake_files`) and an abstract object (the handle table) were listed as awake before their state was restored, and freed if that failed.
  Another thread asking for the same file or handle could find one half made, lock it, and keep using it after the free; and of two threads awakening one handle at once, the second got no object.
- **The decision:** each entry is listed *not ready* and marked ready once its state is restored or set up (`mark_ready`, `wrp_wps_mark_ready`).
  A thread that finds an entry not yet ready waits for it, in steps of 1 ms for at most 2 s (Warpine's choice, unverified), then takes and locks it; one that finds it gone makes its own.
  The thread making an entry may use it before it is ready (its own restore asking for its handle).
  An object freed because its restore failed was never ready, so no other thread holds it.
- **Left open (TODOs):** `wpFree` of an object another thread holds locked still frees it; waiting for the lock, or refusing, needs its own decision (decided below, 2026-12-13: it waits, then refuses).

## Addendum (2026-12-13): wpFree waits for other threads' locks (round five)

- **The races left:**
  `wpFree` freed an object another thread held locked (a lock kept it from going dormant, not from deletion), so that thread used freed memory; a view's thread handling a message could find its object freed under it;
  a populate that looked up a file by its path before another thread moved it listed it in the old folder again; and the threads check populated each folder once only, so it never raced a populate against moves.
- **Lock holders.**
  A lock is counted for the thread that took it (`WPObject`'s `lockTids` / `lockCounts`, four threads by id, the rest in `lockOthers`), or for the folder listing it was handed to (`lockListed`:
  `place_item` turns the caller's lock into the listing's, `drop_item_locked` gives it back), all in the critical section.
  The checked libwps holds the listings' locks to the listings that hold one.
- **`wpFree` waits.** Every class's `wpFree` begins with `wrp_wps_free_begin`:
  once no *other* thread holds a lock (the caller's own and the listings' do not count) the object is marked `dying` in the same critical section, and no look-up hands it out again (`lookup_and_lock`, `wait_awake` wait for it to go; `wrp_wps_lock_serial`, `wrp_wps_lock_if_awake` refuse it).
  Still held after 2 s (1-ms steps), the free is refused: `wpFree` returns FALSE and the object stays as it was.
- **Views hold their object while they handle a message.**
  The view frame subclass and the folder view's client lock their object by serial for each message, so a free on another thread waits for the message to end; an object freed or dying meanwhile is an orphan's.
- **A populate does not re-list a moved object** (`LIST_POPULATE`): the move records the object's new folder in the lists' critical section, and one recorded elsewhere is not listed in the folder being populated.
- **`wpModifyFldrFlags(ulFlags, ulFlagMask)`** (the Workplace Shell Reference) is implemented, in the critical section; the threads check clears `FOI_POPULATEDWITHALL` with it and populates again while the other threads move.
- **Code review (round five), fixed:**
  a free refused after it began (a file that could not be deleted, a folder whose contents refused) left the object marked dying, never to be found again:
  `wrp_wps_free_abort` clears it on every such refusal. `wrp_wps_lock_live_locked` (`wpDeleteContents`, the Trash Bin) handed out a dying object:
  it refuses one now. A lock given back by a thread that holds none was taken off an arbitrary holder, which could let that holder's object be freed:
  it comes off no thread's count now, and other threads' locks are counted as at least the locks held but the caller's own (stale counts can refuse a free, never allow one; they are dropped once no lock but the listings' is left).
  Sixteen holder slots, so a thread's own lock rarely goes uncounted. `wpPopulate` and `wpUnInitData` change the folder flags in the critical section.
- **Warpine's own (unverified):** the 2-s wait and the refusal; sixteen holder slots; a lock given back by a thread that holds none taken off no thread's count.
- **Tests:**
  `wps_object_test`'s "free waits" group (a free refused while another thread holds a lock, done once it is given back, the caller's own lock not counted, a lock given back by another thread leaving the holder's, a refused folder free leaving the folder findable) and the threads check's re-populate, over the checked libwps too (437 checks).

## Addendum (2026-12-13): rule 2 everywhere (round five, P4)

- **Done:**
  of the 88 window checks made under one lock with the action under another (`pm_check_hwnd`), about 47 now act on the guard they were checked under (`checked_hwnd`; `checked_hwnds` checks several windows under one guard for the two-window calls:
  `WinMapWindowPoints`, `WinIsChild`, `WinSetParent`, `WinSetOwner`, `WinPopupMenu`):
  the window queries, `WinSetActiveWindow`, `WinSetCapture`, `WinEnableWindow`, `WinProcessDlg`, `WinStartTimer`, the cursor calls, the update-region calls, the presentation-parameter calls, `WinBroadcastMsg`'s targets, `WinLockWindowUpdate`, `WinBeginEnumWindows`, and `pm_check_window_word` (window and word range under one guard).
- **Kept, each with its reason (`// check only:`):**
  42 checks whose action is a send, a call chain or a post that looks the window up again; steps that create or move windows taking the lock between them; helpers that take the lock themselves and cope with a window gone; message filters; and checks followed by nothing but the answer or the error.
- **Lock order kept:** guest memory is read and codepages are looked up before the guard; the guard is dropped before `pm_fail` and the profile's locks; no call chain, send, desktop call or pointers lock runs under it.
- **Enforced:** `pm_error.rs`'s `every_hwnd_check_is_acted_on_under_its_lock_or_says_why` scans the sources: a `pm_check_hwnd` call without a "check only:" reason fails.


## Addendum (2026-12-16): details chains, round eight R6

- **The gap:**
  `wpclsQueryDetailsInfo` returns a chain of static `CLASSFIELDINFO`s that each call relinks (the last of a class's columns points at a subclass's, or ends the chain), as the Programming Reference's sample links them.
  libwps relinked `WPObject`'s in a critical section, `WPFileSystem`'s outside it, and walked the chain after the call had returned, so two threads asking for two classes' columns could walk each other's links.
- **Decision:** a details lock in libwps (`wrp_wps_details_lock`, a mutex semaphore made at first use, so it nests on a thread):
  `WPObject`'s and `WPFileSystem`'s methods link their columns under it, and libwps's walkers (`class_fields` in `wpfolder.c`, for the details view's columns and a sort class's fields) hold it across the query and copy the columns into a local array linked among itself before using them.
  A program's own class that links its columns after its parent returns does so outside the lock and can still race with a sibling class's query; the TODO keeps that (a per-thread chain would change what the documented method returns).
- **Tests:** `wps_object_test`'s `details thread` group: two threads, each with its own queue, open and close details views ten times at once, each with WPFileSystem's 7 columns, over the checked libwps too.

## Addendum (2026-12-17): each thread's columns, round nine S2

This supersedes the 2026-12-16 addendum's details lock.

- **Context:** that lock was held across a program class's `wpclsQueryDetailsInfo`, while libwps's walker copied the chain. A class whose query waits on another thread then deadlocked, when that other thread asked libwps for columns too.
- **Decision:** libwps's own columns (`WPObject`'s three, `WPFileSystem`'s four) are each thread's (`wpsint.h`'s `WrpThreadFields`).
  A block is made at a thread's first query, and its pointer is held in a thread-local word (`DosAllocThreadLocalMemory`, two words in a WE program).
  Each query links the thread's copy anew. A program class appends its columns to the last of them, so no thread relinks a chain that another thread walks.
  The lock is gone, and no lock is held across a class's code.
- **Consequences:**
  - A thread's block (7 `CLASSFIELDINFO`s) is kept until the process ends, since a thread has no end hook. Without memory for one, the query gives no columns.
  - A program's own sibling classes that link shared statics still share them, as their own code links them.
  - `wps_object_test` checks it with two threads: Note's query waits on another thread asking for `WPFileSystem`'s columns, and both chains come whole. The check fails with the 2026-12-16 lock.

## Addendum (2026-12-23): drag records and the details lock, round fifty-two

- **A drag item names a record, not the object.** `ulItemID` was the object's address, compared with the live objects:
  an object made at a freed one's address during a drag passed for it.
  The Workplace Shell Programming Guide ("Direct Manipulation") has a drop handler read the object with `OBJECT_FROM_PREC(pDragItem->ulItemID)`, which gave nothing sensible either.
  Each object now has one record laid out as a container's (`wpobject.c`'s `WrpDragRecord`), made at its first drag; an item is matched by the record's address, never by following it.
  A record whose object went is emptied, never freed, and used again once more than 1024 others wait:
  no field of the item is left for a serial that programs do not read, and none is needed.
- **Classes are asked for their columns one thread at a time.**
  libwps's own columns are each thread's since round nine S2, but a program's classes link static ones, as IBM's sample does, so two threads asking for two children of one program class relinked each other's chain.
  `wrp_wps_lock_details` is held over the question and the copy. It is round eight R6's lock with a bounded wait:
  a class whose query waits on another thread asking for columns deadlocked that one.
  A thread that waited 500 ms goes on without the lock; after four such waits the process waits no more (each record's data is asked for too, so a wait each time would hold up a folder for minutes), and two threads asking at the same moment may mix up such columns again.
  A holder that ended leaves the lock to the next; one that left its class by `longjmp` or an exception keeps it, and the others go on without it.
- **Left open:** a program that calls `wpclsQueryDetailsInfo` itself takes no lock, so its own threads must agree with each other and with open details views.
- **Tests:** `wps_object_test`: an item refused once its object went, with another object at its address; two threads opening 20 details views of two sibling classes; the older check of a class that waits on another thread.
