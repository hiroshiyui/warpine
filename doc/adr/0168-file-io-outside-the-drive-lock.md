# ADR-0168: File I/O outside the drive manager's lock

- **Status:** Accepted (2026-12-06; implemented the same day, addenda below)
- **Date:** 2026-12-06
- **Amends:** ADR-0009 (the virtual file system: drives mapped to backends)
- **Sources:**
  the Control Program Reference on `DosRead` / `DosWrite` / `DosSetFilePtr` (a file handle is the process's, shared by its threads, with one file pointer; OS/2 does not serialize threads' reads and writes on a handle for them), public; the code review of 2026-12-06 (`doc/TODOs.md`).

## Context

A process's files go through `SharedState::drive_mgr`, a `Mutex<DriveManager>` holding the drives' backends (`Box<dyn VfsBackend>`) and the tables of file, find and pipe handles.
Every file call takes that lock and keeps it for the whole call, I/O included:

- `DosRead` / `DosWrite` on a file hold it across the host read or write and the copy to or from guest memory (up to 64 MB a call);
- `DosCopy`, the copy of a file dropped from the host, and the shell's `< file` (read whole, up to 64 MB) hold it from the first byte to the last.

Below it, the host backend (`HostDirBackend`) holds its own `files` map's lock across each read and write too.

So one thread's long read stalls every other thread of the process that opens, closes, lists, queries or reads any file on any drive:
a PM program whose worker thread copies a large file freezes its window thread's file calls; a thread reading a slow device (a FIFO a host program feeds) blocks the rest indefinitely.
Nothing is wrong, but a program's threads run one file call at a time, which OS/2 never did.

## Decision

1. **The lock guards the tables, not the I/O.** The drive manager's lock is held only to look up, add or remove handles and to resolve paths. Reading, writing, seeking, flushing and sizing an open file happen after it is released.

2. **Backends are shared.** `DriveManager` keeps each drive's backend as `Arc<dyn VfsBackend>` (backends are already `Send + Sync`).
   A new lookup, `DriveManager::io_target(hf) -> VfsResult<IoTarget>`, gives the backend (a clone of its `Arc`), the backend's own handle and what the call needs to know of the OS/2 handle (its access mode, whether it is a device); the call then runs `IoTarget::read` / `write` / `seek` / `set_size` / `flush` without the drive manager.

3. **A backend's own maps are held briefly too.**
   `HostDirBackend` keeps each open file as `Arc<OpenFile>` (the host `File` and its sharing record); a call takes its map's lock to clone the `Arc`, then does the I/O without it.
   The lock-range check (`DosSetFileLocks`' ranges, `range_free_of_others_locks`) is made on the same `OpenFile` just before the I/O, as now.
   `MountedBackend` and `PackageBackend` (read-only, in memory) follow the same rule.

4. **Closing during I/O.**
   `DosClose` on one thread while another reads the same handle removes the handle from the tables at once; the read in flight finishes on the `Arc` it holds and the host file closes when the last holder lets go.
   The handle number may be given again only after that (the table keeps it reserved until the backend reports the file closed), so a new open never shares a number with I/O still in flight.
   OS/2 leaves such a race to the program; this keeps it from touching another file.

5. **The file pointer.** A handle's pointer stays the host file's own (one per open, shared by threads, as OS/2's):
   two threads reading one handle at once each move it, as on OS/2. Nothing is serialized for them beyond what the host's file does.

6. **The long operations go in pieces.**
   `DosCopy`, a dropped file's copy and `< file` read and write in chunks of 1 MB through `io_target`, never holding the drive manager between chunks; a copy re-checks its handles between chunks (a closed or replaced handle ends it with the error OS/2 gives for a closed handle).

7. **Lock order.** A backend's internal locks are leaves:
   no backend takes a `SharedState` lock, and no code takes the drive manager while holding one (as today for the window manager and surfaces).
   Guest memory is written after the backend's lock is released.

8. **Steps.**
   1. `Arc` backends, `io_target`, `HostDirBackend`'s `Arc<OpenFile>`; `DosRead`, `DosWrite`, `DosSetFilePtr`, `DosResetBuffer`, `DosSetFileSize` through it; the reserved handle number after a close in flight.
   2. `DosCopy`, the dropped file's copy and `< file` in chunks.
   3. The 16-bit calls (`ne_file16.rs`) the same way.

   Each with tests:
   a thread blocked in a read (a test backend whose read waits on a barrier, and a host FIFO through drive C) while another thread opens, queries and reads another file; a close during a read; two threads reading one handle; a handle number not reused while a read is in flight; and an integration sample whose worker thread copies a large file while the main thread lists a folder within a time bound.

## Consequences

- **What programs gain:** their threads' file calls run side by side, as on OS/2; a slow or blocked file no longer freezes the rest of the process's file system.
- **What it costs:**
  - a handle's I/O and its table can disagree for a moment (a handle closed while its read finishes); decision 4 bounds what that can touch;
  - two locks per call instead of one, briefly each;
  - every backend must keep its I/O outside its own locks: a new backend needs the same care, said in `VfsBackend`'s documentation.
- **Security:** no check moves:
  access modes, sharing, the guest-read-only and hidden folders (ADR-0165) are decided at open time under the lock as now; the buffer checks (`guest_slice_mut` before a read) stay before the I/O.
  A read now runs while other threads change the tables, so the tests above include a close during a read under the debug build's overflow and lock checks.
- **Not decided here:** directory listings (`DosFindFirst` / `Next`) and extended attributes still run under the lock; they are short per call. A listing of a huge folder can be made incremental later.
- **Warpine's choices (unverified):** the 1-MB chunks; the reserved handle number after a close in flight; what a copy does when its handle is closed mid-way.

## Addendum (2026-12-06): step 1, as implemented

- **The drive manager** keeps each drive's backend as `Arc<dyn VfsBackend>` (`mount` still takes a `Box`, `MountedBackend` an `Arc` base).
  `DriveManager::io_target(hf)` gives an `IoTarget`:
  the backend, its handle, and a clone of the OS/2 handle's in-flight token (`FileEntry::busy`, one per handle number: `dup_file`'s new number gets its own).
  `close_file` of a number whose token is still held keeps the number in `closing` until the last `IoTarget` goes; `alloc_handle` skips it meanwhile.
- **Through it:**
  `DosRead` / `DosWrite` on files (the write path `write_handle` serves `DosWrite` and the console's redirections), `DosSetFilePtr`, `DosSetFileSize`, `DosResetBuffer`, and REXX's stream reads and writes (`rexx_vfs.rs`, seek and read on one target).
  Guest memory is checked before the read and written after it, as before; the buffer for a read is still allocated before the I/O (at most 64 MB).
- **`HostDirBackend`** keeps open files as `Arc<OpenFileState>` (`open_file` clones one under the map's lock); read, write, seek, flush, size and the file-info calls run on `&File` after it.
  **`PackageBackend`** (in memory) copies under its map's lock: a memory copy, no host I/O, so it stays.
- **Step 3 needs no own work:** the 16-bit file calls (`ne_file16.rs`) reach the same `dos_read` / `dos_write` / `dos_set_file_ptr`. Left for step 2: `DosCopy`, a dropped file's copy and `< file`.
- **Tests:** `file_io_runs_outside_the_drive_managers_lock` (a backend whose read waits:
  the table is free, another file opens, the waiting handle is closed and its number not given again until the read ends, the read finishes on its own target); `samples/file_thread_test` with `a_threads_slow_read_holds_up_no_other_file_call` (GCC and clang:
  a thread waits in `DosRead` on a host FIFO fed 3 s later while the other thread creates, writes, reads, queries and deletes a file; with the old `DosRead` its timing check fails).

## Addendum (2026-12-06): step 2, as implemented

- **Plans in place of chunks:** a whole copy or read is checked under the lock and made after it, in one go.
  `DriveManager::copy_plan` resolves both paths, checks the destination (`check_guest_change_at`), refuses a copy onto itself and, between drives, finds the host files; `CopyPlan::run` copies (the backend's own copy on one drive, the host's between drives) and carries the attributes and EAs over.
  `DriveManager::read_plan` resolves the path; `ReadPlan::run` keeps the size bound (refused by its stated size, then while it reads).
  `copy_file` and `read_whole_file` are plan-and-run under the lock still, for callers that hold it; `vfs::copy_file_unlocked` and `read_whole_file_unlocked` take it for the plan only.
- **Why not chunks** (decision 6): with nothing held between the plan and the copy, a chunked copy through handles adds only re-checks; the copy runs whole outside the lock instead, and the handle questions of decision 6 do not arise.
- **Through them:**
  `DosCopy`, a file dropped from the host (`pm_drag.rs`), CMD's `COPY` and `XCOPY`, `< file`, CMD scripts, REXX sources and external routines, help libraries, message files, `WrpQueryPackageInfo`'s package, and DLLs read through the drives (`lx_loader::ModuleFile::Drive`).
- **Step 3** needed no work of its own (step 1's addendum): the 16-bit calls reach the same functions.
- **Tests:** `whole_reads_and_copies_run_outside_the_drive_managers_lock` (a backend whose copy and read wait:
  the drive manager is free meanwhile; the read's bound still holds). No sample of its own:
  the step-1 sample covers a thread's I/O beside another's; a copy that waits on a host FIFO is not portable to the backends' own copy.

## Addendum (2026-12-16): extended attributes, round eight R1

- **The gap:**
  EA writes (`ea_put` in `rexx_vfs.rs`, `pm_pointer::set_file_icon`, `apply_eas` for `DosSetPathInfo` / `DosSetFileInfo` level 2) still ran under the drive manager's lock, so a slow host file system (an xattr on a network mount, a sidecar rewrite) held every other drive call meanwhile (code review of round seven's second push).
- **Decision:** a third plan beside `copy_plan` and `read_plan`. `DriveManager::ea_plan(drive, rel)` makes the checks under the lock:
  nothing inside a `.WAP` is written (`ERROR_WRITE_PROTECT`, as `copy_plan`), and the guest may change the file (`check_guest_change_at`).
  It returns an `EaPlan` holding the backend's `Arc`; `EaPlan::set_ea` (and `query_path_info`, for the callers that check the file first) run after the lock.
  The backend keeps its own locks short (this ADR's rule).
- **Tests:** `ea_writes_run_outside_the_drive_managers_lock` (a backend whose EA write waits: another drive call runs meanwhile).
