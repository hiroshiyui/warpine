# ADR-0163: One Warpine session per login, so independent programs share the desktop and the Workplace Shell

- **Status:** Accepted (option 2, chosen by the user on 2026-12-05; implemented the same day, addendum below)
- **Date:** 2026-12-05
- **Amends:** ADR-0022 (the session directory of named pipes), ADR-0052 (one desktop server per session), ADR-0162 (the Workplace Shell process of a session)
- **Sources:** own design; ADR-0111 (Landlock), ADR-0116 (the session's systemd scope), `doc/TODOs.md` ("the Workplace Shell process: the shell for programs started outside its pipe session"; "A Warpine login session, level 2")

## Context

A Warpine *session* is one process tree.
Its first process picks a private directory, `$XDG_RUNTIME_DIR/warpine-pipes-<uid>-<pid>` (mode 0700), and passes it to its children through `WARPINE_PIPE_DIR`.
Everything that is "the session's" lives there:

- the named pipes (ADR-0022);
- the desktop server's socket, `desktop.sock` (ADR-0052);
- the Workplace Shell's pipe, `\PIPE\WARPINE\WPS` (ADR-0162).

So two programs started from two terminals (`warpine a.exe`, `warpine b.exe`) are two sessions:

- they get two desktops;
- they get two shells (or one has none);
- a Workplace object one of them opens is not shown on the other's desktop. The objects themselves are shared, since they live in the user profile on drive C.

On OS/2 there is one session per login: one desktop and one Workplace Shell for every program.
The TODO for the shell ("for programs started outside its pipe session") is really this question.
It cannot be answered for the shell alone, because the shell's views are windows on its own session's desktop.

## Options

1. **Keep sessions per process tree (today).** Simple and well isolated. The user must start programs from one Warpine process (CMD.EXE, the shell) to share a desktop.
2. **A per-login session directory.**
   Every `warpine` process without `WARPINE_PIPE_DIR` joins one directory for the user's login, for example `$XDG_RUNTIME_DIR/warpine-<uid>`, rather than creating its own.
   The desktop server, the pipes and the shell are then shared by every program of the user.
   - The directory's checks (owner, mode 0700, a real directory) stay.
   - Its cleanup changes: today a session's directory is removed when its last process leaves, and stale ones are swept by process start time (`npipe_dir.rs`). A shared directory would need a lock file naming the live processes instead.
   - The systemd scope (ADR-0116) is per process tree, so each tree keeps its own limits; the session's THREADS= accounting (ADR-0032) would become per login.
   - A program that wants its own session asks for one, with `WARPINE_SESSION=private` or by giving its own `WARPINE_PIPE_DIR`; tests always do.
3. **Only the shell per login.** A second, fixed directory holds the shell's pipe alone. This is rejected: the shell's views would open on the desktop of whichever session started it, not on the caller's.

## Recommendation

Option 2, as the first step of "A Warpine login session, level 2". It removes the session split that a user sees (two desktops) and gives every program one shell.

It touches the sandbox (every program of the user can then reach every pipe of the user's Warpine programs, which today only a process tree can) and the cleanup of the session directory. So it needs the user's decision before any work.

## Consequences (if accepted)

- Independent `warpine` runs share one desktop, one set of named pipes and one Workplace Shell, as on OS/2.
- Named pipes stop being private to a process tree. A program can open any pipe of the user's other Warpine programs, as on OS/2, where pipes are system-wide. This is a widening of ADR-0022's isolation, still within one uid.
- Tests and CI keep private sessions (`WARPINE_PIPE_DIR` per test, as now).
- ADR-0022, ADR-0052 and ADR-0162 get addenda; `npipe_dir.rs` gains the shared directory's lifetime rules.

## Addendum (2026-12-05): as implemented

- **The directory.** A process without `WARPINE_PIPE_DIR` joins `$XDG_RUNTIME_DIR/warpine-pipes-<uid>` (`PipeDir::from_env`, `session_dir_in` in `npipe.rs`).
  With `WARPINE_SESSION=private` it makes `warpine-pipes-<uid>-<pid>`, as every process did before. A Warpine parent still passes its directory to its children.
  The directory's checks are unchanged: a real directory of this user, mode 0700.
- **What is shared.** Everything that lives in that directory: the named pipes, the desktop server (`desktop.sock`, `desktop.lock`) and the Workplace Shell's pipe.
- **The desktop moved there.**
  The desktop server first stayed in the THREADS= session directory (`warpine-threads-<uid>-<pid>`, one per process tree), so separate programs still got separate desktops.
  Found while checking a CI leftover on 2026-12-05; `desktop_link` now opens the desktop in the pipe directory (`NamedPipes::session_dir`).
  The pipe directory's sweep takes the desktop's two files as the session's own.
- **What stays per process tree.**
  The shared-memory arena and the shared semaphores (inherited descriptors, ADR-0049 / 0050), the THREADS= accounting (`warpine-threads-<uid>-<pid>`, ADR-0032), the systemd scope (ADR-0116) and the OS/2 process ids.
  So `DosAllocSharedMem` names and shared semaphores of one program are not seen by an independent one.
  Sharing them too would be a later step of the login session.
- **Lifetime.** The sweep of stale sessions matches only names with a process id, so it never removes the login session's directory.
  Instead, a process joining a session directory removes, under the directory's lock, the records of members that are gone, junk records and half-written ones (`npipe_dir::prune`).
  Sockets stay: a stale one is replaced when its pipe is made again. The process that made the directory still removes it once it is empty.
- **Known limit (since lifted for process ids, addendum below).** OS/2 process ids were counted per process tree, so two independent programs on the shared desktop could both be 42.
- **Tests:**
  `npipe.rs`'s `session_directories_are_the_logins_or_a_processs_own`; `npipe_dir.rs`'s `joining_prunes_the_records_of_members_that_are_gone`;
  `workplace_shell_process_carries_out_object_calls` starts a shell without `WARPINE_PIPE_DIR`, which a separate `WPSHELL /Q` reaches and a private session's does not;
  `independent_programs_share_one_desktop` starts two PM programs on their own, which share one desktop server (one start in its log); `npipe_dir.rs`'s `a_dead_sessions_desktop_files_are_swept_with_it`.
  The integration tests keep each test's processes in a runtime directory of their own.
- **Warpine's own (unverified):** the directory's name; `WARPINE_SESSION=private`; which parts stay per process tree.

## Addendum (2026-12-05): process ids unique in the login session

- **What.** OS/2 process ids are now allocated in the login's session directory, so two programs started on their own no longer both get 42, and `WinQuerySwitchHandle` by process id and `WinQueryWindowProcess` name the right program.
- **How.**
  - **The records.** Each member record (`p-<host pid>`) carries the process's OS/2 id (`"<host pid> <start> <id>\n"`; the old two-field form is still read).
  - **A first process** (no `WARPINE_PID`) claims its id under the directory's lock: 42 unless a live member holds it, else the next free id of the directory's counter `os2-pids`.
  - **A child's id** comes from the same counter, skipping live members' ids and the ids the process tree still uses (its live processes, the shared memory's holders); the tree's own counter is the fallback.
  - **The counter** does not keep the directory alive: the directory's creator removes it when it is all that is left.
- **Still per process tree:** shared memory, shared semaphores and THREADS=.
- **Tests:** `npipe_dir.rs`'s `os2_process_ids_are_unique_in_the_login_session`; `independent_programs_get_their_own_process_ids` (a program started while a PM program runs is not 42).
- **Warpine's own (unverified):** the counter's name and format, and 42 for the first program when free.

## Addendum (2026-12-11): shared memory, semaphores and tables for the whole login

- **What.** What stayed per process tree in the first addendum, but for the systemd scope, is now the login's:
  two programs started on their own share named shared memory (`DosAllocSharedMem` / `DosGetNamedSharedMem`, ADR-0049), shared semaphores (ADR-0050), named queues (ADR-0172) and the THREADS= accounting.
  Drag and drop and DDE between the Workplace Shell and an independent program hand over shared blocks, so they need this too.
- **The thread directory.**
  A process without `WARPINE_THREAD_DIR` joins `$XDG_RUNTIME_DIR/warpine-threads-<uid>`; with `WARPINE_SESSION=private`, it makes `warpine-threads-<uid>-<pid>` as before (`SessionDir::from_env`).
  Its tables (`shmem`, `suballoc`, `queues`, `trees`, the user profile's choice) are the login's.
  The named-queue table is now removed with the others when the last member leaves.
  The stale-session sweep matches only names with a process id, so it never removes the login's directory; dead members' records are removed when seen, as before.
- **The segments handed over** (`segment_share.rs`, ADR-0049 / ADR-0050 addenda of the same day).
  Without inherited descriptors, a process in the login's directory receives the arena and the semaphore segment from a process that holds them, over `segments.sock` in `warpine-threads-<uid>-services`; the server holds `segments.lock` there.
  Every other holder outside packages waits for the lock and takes over when the server ends.
  A new process that finds nobody serving makes new segments and serves; when other members live, it first gives them 500 ms to take over.
- **Packages** receive but never serve; their processes normally inherit the segments from their anchor anyway.
- **Security.** Only peers of the same uid, both ways (`SO_PEERCRED`).
  A received descriptor passes the checks an inherited one does (sealed memfds of their size, the semaphores' magic and version; the shared-memory table names its arena by device and inode).
  A hostile process of the same user can only hand over other valid segments, which it could do already by starting the program.
  A package's process maps the login's arena, where before it mapped its tree's; its guest still reaches only the blocks it holds (ADR-0049 addendum).
- **Limits.** If a newcomer cannot get the segments within 2 s, or the only live members are packages' processes, it works with segments of its own.
  Its shared memory is then not shared, and its table use is refused while another arena's blocks live (warned). THREADS= counts the whole login's threads.
- **Tests:**
  `session_threads.rs`'s `the_logins_directory_is_shared_and_never_swept`; `segment_share.rs`'s `the_first_process_serves_and_the_next_receives` and `a_server_sending_other_packets_is_refused`; `independent_programs_share_memory_semaphores_and_queues` (`samples/login_share_test`:
  an owner, a visitor started on its own, and a private session's stranger that finds none of them).
- **Warpine's own (unverified):** the directory's and the files' names; the packet format; the 2-s deadline and the 500-ms grace; packages never serving; a newcomer making its own segments when nobody answers.
