# ADR-0014: Provide CMD.EXE as a built-in Rust shell

- **Status:** Accepted (addendum 2026-12-08: an asynchronous `DosExecPgm` of CMD.EXE starts a child process; addendum 2026-12-10: a child's keys, implemented, and every `DosExecPgm` of CMD.EXE a child process)
- **Date:** 2026-04-01
- **Sources:** commit 0cf6252 (plan); `src/loader/cmd.rs`; `CLAUDE.md` (Builtin CMD.EXE shell)

## Context

Many OS/2 programs start `CMD.EXE` (or `OS2SHELL.EXE`) through `DosExecPgm` to run commands and `.CMD` scripts. IBM's `CMD.EXE` cannot be shipped (ADR-0004).

## Decision

`DosExecPgm` of `CMD.EXE` or `OS2SHELL.EXE` runs Warpine's own shell (`cmd.rs`, `Loader::run_builtin_cmd`): built-in commands (DIR, CD, SET, ECHO, CLS, VER, TYPE, MD, RD, DEL, HELP, EXIT), `.CMD` scripts, `/C` and `/K`, redirection and pipelines, and external programs.

## Consequences

- Programs that shell out work without any IBM component.
- The shell's compatibility is Warpine's responsibility; full-featured shells such as 4OS2 run as ordinary guest programs.
- REXX in `.CMD` files needs a separate bridge (`doc/TODOs.md`).

## Addendum (2026-12-08): CMD.EXE started by `DosExecPgm` (code review)

`DosExecPgm` of CMD.EXE always ran the built-in shell synchronously in the caller's process, whatever `execFlag` said, and ignored `pEnv`. Now `EXEC_SYNC` runs the shell in the caller's process with the given `pEnv` (`run_builtin_cmd(p_arg, p_env, p_res)`), where it reads that process's keyboard (a child would get none of an SDL window's input). `EXEC_ASYNC`, `EXEC_ASYNCRESULT` and `EXEC_BACKGROUND` start `warpine CMD.EXE` as an ordinary child: its own process id for `DosWaitChild` and `DosKillProcess`, its environment, current directories and handles, and its command line from `WARPINE_OS2ARGS` (which `WinStartApp` of CMD.EXE now passes too). Warpine's choice (unverified). Tests: `process.rs` `the_builtin_shell_is_found_by_its_name`, `proc_test`'s CMD.EXE lines.

## Addendum (2026-12-10, accepted, implemented 2026-12-10): keyboard input for a child in a window

A `DosExecPgm` child of a program in an SDL window gets none of its keyboard input: its output is relayed (`relay_pipe_to_vio`), its standard input is the host's. That is why `EXEC_SYNC` CMD.EXE runs in its parent's process.

**Proposed:**
- While such a child runs, with the console as the parent's handle 0, its standard input is a pipe, announced to it by `WARPINE_KBD_RELAY=<fd>`.
- The parent moves the keys of its window's queue (`kbd_queue`) into the pipe, one 8-byte record per key: the character, scan code, shift state and flags of `KBDKEYINFO`. Scan codes and shift state are kept, which terminal bytes would lose. The parent's own `KbdCharIn` waits meanwhile.
- The child's `KbdCharIn` and `KbdStringIn` read those records in place of terminal bytes. The end of the pipe is the end of input.
- Then `EXEC_SYNC` CMD.EXE can run as a real child.
- Warpine's own (unverified): the record and the variable.

**Implemented** (2026-12-10): `src/loader/key_relay.rs` (the record, the parent's relay thread, `take_key` / `peek_key` gating the parent's own reads, the child's `read_record`); `DosExecPgm`'s `EXEC_SYNC` and CMD.EXE's foreground programs start a relay; `VioManager::key_relay` makes the child's `read_key` and console reads take records. `EXEC_SYNC` CMD.EXE runs as a child process. Asynchronous children keep the host's standard input.
