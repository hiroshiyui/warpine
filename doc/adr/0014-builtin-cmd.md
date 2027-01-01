# ADR-0014: Provide CMD.EXE as a built-in Rust shell

- **Status:** Accepted (addendum 2026-12-08: an asynchronous `DosExecPgm` of CMD.EXE starts a child process; addendum 2026-12-10: a child's keys, implemented, and every `DosExecPgm` of CMD.EXE a child process)
- **Date:** 2026-04-01
- **Sources:** commit 0cf6252 (plan); `src/loader/cmd.rs`; `CLAUDE.md` (Builtin CMD.EXE shell)

## Context

Many OS/2 programs start `CMD.EXE` (or `OS2SHELL.EXE`) through `DosExecPgm` to run commands and `.CMD` scripts. IBM's `CMD.EXE` cannot be shipped (ADR-0004).

## Decision

`DosExecPgm` of `CMD.EXE` or `OS2SHELL.EXE` runs Warpine's own shell (`cmd.rs`, `Loader::run_builtin_cmd`):
built-in commands (DIR, CD, SET, ECHO, CLS, VER, TYPE, MD, RD, DEL, HELP, EXIT), `.CMD` scripts, `/C` and `/K`, redirection and pipelines, and external programs.

## Consequences

- Programs that shell out work without any IBM component.
- The shell's compatibility is Warpine's responsibility; full-featured shells such as 4OS2 run as ordinary guest programs.
- REXX in `.CMD` files needs a separate bridge (`doc/TODOs.md`).

## Addendum (2026-12-08): CMD.EXE started by `DosExecPgm` (code review)

`DosExecPgm` of CMD.EXE always ran the built-in shell synchronously in the caller's process, whatever `execFlag` said, and ignored `pEnv`.
Now `EXEC_SYNC` runs the shell in the caller's process with the given `pEnv` (`run_builtin_cmd(p_arg, p_env, p_res)`), where it reads that process's keyboard (a child would get none of an SDL window's input).
`EXEC_ASYNC`, `EXEC_ASYNCRESULT` and `EXEC_BACKGROUND` start `warpine CMD.EXE` as an ordinary child:
its own process id for `DosWaitChild` and `DosKillProcess`, its environment, current directories and handles, and its command line from `WARPINE_OS2ARGS` (which `WinStartApp` of CMD.EXE now passes too).
Warpine's choice (unverified). Tests: `process.rs` `the_builtin_shell_is_found_by_its_name`, `proc_test`'s CMD.EXE lines.

## Addendum (2026-12-10, accepted, implemented 2026-12-10): keyboard input for a child in a window

A `DosExecPgm` child of a program in an SDL window gets none of its keyboard input: its output is relayed (`relay_pipe_to_vio`), its standard input is the host's. That is why `EXEC_SYNC` CMD.EXE runs in its parent's process.

**Proposed:**
- While such a child runs, with the console as the parent's handle 0, its standard input is a pipe, announced to it by `WARPINE_KBD_RELAY=<fd>`.
- The parent moves the keys of its window's queue (`kbd_queue`) into the pipe, one record per key (12 bytes since ADR-0251, which added its time):
  the character, scan code, shift state and flags of `KBDKEYINFO`. Scan codes and shift state are kept, which terminal bytes would lose.
  The parent's own `KbdCharIn` waits meanwhile.
- The child's `KbdCharIn` and `KbdStringIn` read those records in place of terminal bytes. The end of the pipe is the end of input.
- Then `EXEC_SYNC` CMD.EXE can run as a real child.
- Warpine's own (unverified): the record and the variable.

**Implemented** (2026-12-10):
`src/loader/key_relay.rs` (the record, the parent's relay thread, `take_key` / `peek_key` gating the parent's own reads, the child's `read_record`); `DosExecPgm`'s `EXEC_SYNC` and CMD.EXE's foreground programs start a relay; `VioManager::key_relay` makes the child's `read_key` and console reads take records.
`EXEC_SYNC` CMD.EXE runs as a child process. Asynchronous children keep the host's standard input.

## Addendum (2026-12-13): keys for a child not waited for

- **Asynchronous children too:**
  a child started with `EXEC_ASYNC` or `EXEC_ASYNCRESULT` whose standard input is the console gets the window's keys through the same relay while it runs (it read the host's input before).
  `DosExecPgm` returns at once and the relay is left running (`Relay::detach`); it ends by itself when the child closes its standard input or ends, which the relay thread sees by polling its end of the pipe while it waits for keys, and the parent's own reads take the keys again.
- **One at a time:** a child started while another holds the keys reads the host's input, so no two children split one stream of keys (Warpine's choice, unverified: OS/2 shares a session's keyboard among its readers).
- **Detached processes** (`EXEC_BACKGROUND`) get none: they have no keyboard.
- **Left:** the first programs of a CMD.EXE pipeline still read the host's input (`doc/TODOs.md`).
- **Test:** `kbd_relay_test` types into an `EXEC_ASYNCRESULT` CMD.EXE after the `EXEC_SYNC` one; `key_relay.rs`'s `a_detached_relay_ends_with_its_child`.

## Addendum (2026-12-13): a pipeline's first program, and DosRead of the keys (round five)

- **The gap:**
  a CMD.EXE pipeline's first program reads the console but feeds the next program, so CMD gave it no relay and it read the host's standard input; and a relayed child reading its keys with `DosRead` of handle 0 (rather than the KBD calls) got the raw 8-byte key records.
- **The decision:**
  the first program of a pipeline whose input is the keyboard takes the window's relay too (one relay at a time), held with the pipeline's running programs until the pipeline ends (`Shell::pipeline_relay`).
  `DosRead` of standard input carrying key records decodes them as typed at the console (`dos_read_relayed_keys`):
  one character a call, Enter as CR then LF, Backspace erasing this line's characters, extended keys skipped, the records' end the input's end.
  The typed characters are echoed into the child's output only when that output is shown in the window:
  CMD.EXE and `DosExecPgm` set `WARPINE_KBD_RELAY_NOECHO` for a child whose output feeds another program, a file or the host (on OS/2 the echo goes to the screen; a child here has only its output), and no child inherits it.
- **Warpine's own (unverified):** no echo for an output not shown.
- **Tests:** `kbd_relay_test` runs `C:\KRT.EXE line | C:\KRT.EXE copy > C:\PIPE.TXT` in its first CMD.EXE and types `piped` into it; the file holds the line once (`gui_a_child_gets_its_parents_window_keys`).


## Addendum 2026-12-16: keys beside a standard input of data

A child whose handle 0 is a pipe or a file got no keys: `TYPE file | MORE` in CMD.EXE's window read its "key" from its used-up input and ended at once.
Such a child now gets the window's key records on a descriptor of its own beside its standard input, its number in `WARPINE_KBD_RELAY` (3–1023; `0` still means records on handle 0).
The child reads the data on handle 0 and the keys with `KbdCharIn` and the other KBD calls; it makes the descriptor close-on-exec, so its own children do not share it.
The relay holds the descriptor until the child is spawned (`Relay::spawned`), so the relay sees the child's end.
Separately, a window's program whose host standard input is a regular file or a pipe (`warpine more.exe < file` on a terminal) reads that data on handle 0, where it read the window's keys; a terminal or `/dev/null` still gives the keys (round eight C3).
