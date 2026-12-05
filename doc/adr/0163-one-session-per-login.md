# ADR-0163: One Warpine session per login, so independent programs share the desktop and the Workplace Shell

- **Status:** Proposed (2026-12-05; waiting for a decision — nothing is implemented)
- **Date:** 2026-12-05
- **Would amend:** ADR-0022 (the session directory of named pipes), ADR-0052 (one desktop server per session), ADR-0162 (the Workplace Shell process of a session)
- **Sources:** own design; ADR-0111 (Landlock), ADR-0116 (the session's systemd scope), `doc/TODOs.md` ("the Workplace Shell process: the shell for programs started outside its pipe session"; "A Warpine login session, level 2")

## Context

A Warpine *session* is one process tree. Its first process picks a private directory, `$XDG_RUNTIME_DIR/warpine-<uid>-<pid>` (mode 0700), and passes it to its children through `WARPINE_PIPE_DIR`. Everything that is "the session's" lives there:

- the named pipes (ADR-0022);
- the desktop server's socket, `desktop.sock` (ADR-0052);
- the Workplace Shell's pipe, `\PIPE\WARPINE\WPS` (ADR-0162).

So two programs started from two terminals (`warpine a.exe`, `warpine b.exe`) are two sessions:

- they get two desktops;
- they get two shells (or one has none);
- a Workplace object one of them opens is not shown on the other's desktop. The objects themselves are shared, since they live in the user profile on drive C.

On OS/2 there is one session per login: one desktop and one Workplace Shell for every program. The TODO for the shell ("for programs started outside its pipe session") is really this question. It cannot be answered for the shell alone, because the shell's views are windows on its own session's desktop.

## Options

1. **Keep sessions per process tree (today).** Simple and well isolated. The user must start programs from one Warpine process (CMD.EXE, the shell) to share a desktop.
2. **A per-login session directory.** Every `warpine` process without `WARPINE_PIPE_DIR` joins one directory for the user's login, for example `$XDG_RUNTIME_DIR/warpine-<uid>`, rather than creating its own. The desktop server, the pipes and the shell are then shared by every program of the user.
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
