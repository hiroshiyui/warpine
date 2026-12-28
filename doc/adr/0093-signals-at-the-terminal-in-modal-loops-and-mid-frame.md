# ADR-0093: Ctrl+Break at a terminal, signals in modal loops, pipe writes cut mid-frame

- **Status:** Accepted; extends ADR-0035 (addendum 2026-12-08: the screen group keyed by process group and package)
- **Date:** 2026-11-21
- **Sources:**
  - IBM's *Control Program Programming Reference* and *Programming Guide*: "Signal Exceptions", `XCPT_SIGNAL`, `DosKillThread`, `DosWrite` and `DosTransactNPipe` on named pipes.
  - *PM Programming Reference*: `WinDlgBox`, `WinProcessDlg`.
  - The Linux man pages `signal(7)` (`SIGQUIT`) and `termios(3)` (`VQUIT`).
  - The code:
    `host_signal.rs`, `signals.rs` (`keyboard_byte_signal`, `signal_waits_for`), `vcpu.rs` (`setup_dlg_dispatch`, `leave_dlg_loop_for_signal`), `npipe.rs` (`send_frame_or_interrupt`, `flush_tail_in_background`), `npipe_api.rs` (`np_transact`).
  - The samples: `samples/kill_test` (modes `kbdbrk`, `brk`), `samples/pm_dlg_signal_test`, `samples/npipe_cut_test`.

## Context

ADR-0035 made the common blocking calls interruptible. Three gaps were left:

1. **Ctrl+Break at a terminal.** A terminal has no Break key. `SIGQUIT`, what Ctrl+\ sends when the terminal is not in raw mode, was not handled, so it ended Warpine with a core dump.
2. **Modal dialog loops.** `WinDlgBox`, `WinProcessDlg` and `WinMessageBox` run their message loop in Warpine, on thread 1's behalf. A signal waited until the dialog ended, and a dialog nobody dismisses never ends.
3. **Pipe writes blocked mid-frame.** A named-pipe message travels as one frame.
   A write blocked partway through could not stop, because cutting the frame would break the stream.
   Neither a signal nor `DosKillThread` could end it before the reader took the data.
   The write half of `DosTransactNPipe` could stop, but not its wait for the reply.

## Decision

1. **Ctrl+\ is Ctrl+Break at a terminal.**
   - `SIGQUIT` arrives as `XCPT_SIGNAL_BREAK`, as `SIGINT` arrives as `XCPT_SIGNAL_INTR`. Warpine now catches it, so it no longer dumps core.
   - In raw mode, the byte Ctrl+\ (0x1C) read by `KbdCharIn` / `KbdStringIn` or a console `DosRead` is the signal, not a character, as Ctrl+C already is.
2. **Modal loops leave for the signal.**
   Between messages, the loop checks whether thread 1 has a deliverable signal or a request to end (`Loader::signal_waits_for`).
   If so, it puts the guest where a message's window procedure would be about to return:
   at `CALLBACK_RET_TRAP` on the message-call stack, under a `DlgRunLoop` frame.
   The vCPU loop then hands the signal to the handlers with that point as its context.
   - **A handler continues:** the trap pops the frame and the loop goes on.
   - **No handler takes the signal:** the process ends as anywhere else, with its exit list.
   - **A held signal** (not yet acknowledged) does not leave the loop.
3. **A pipe write cut mid-frame finishes in the background.**
   - **Interrupted mid-frame:** when a signal or `DosKillThread` interrupts a write after part of a frame went out, the frame counts as written and the call returns.
     The unsent rest is kept as the connection's tail, under the send lock, and a helper thread (one per connection at a time) sends it.
   - **Order:** every later write sends the tail before its own frame, so the reader always gets whole frames in order.
   - **Byte streams:** a write stops after the chunk that was cut, which counts as written.
   - **Unchanged:** a write interrupted with nothing written still fails and is made again (ADR-0035). A process that is ending still gives up at once, since its connections close with it.
4. **`DosTransactNPipe` / `DosCallNPipe`.** Once the message is out, a signal or kill ends the wait for the reply with `ERROR_INTERRUPT`; the call is not made again.

## Warpine's choices (unverified)

- Ctrl+\ stands for Ctrl+Break at a terminal; programs never receive the character 0x1C there.
- A signal reaches a modal loop between messages, never during a dialog procedure's own call.
- A message write cut mid-frame reports the whole message as written.
- An interrupted reply wait in `DosTransactNPipe` fails with `ERROR_INTERRUPT`.
- The helper thread keeps sending the tail as long as the connection stays open, even after the program closed its handle.

## Consequences

- **Terminal users** can raise Ctrl+Break, and a stray Ctrl+\ no longer kills Warpine.
- **PM programs** get signals while a dialog is up: Ctrl+C, `DosKillProcess` and the end of the session reach a program waiting in `WinDlgBox`.
- **`DosKillThread`** ends a thread blocked in any pipe write, and pipe streams stay intact.
- **Still not interruptible** (in `doc/TODOs.md`):
  - writes to anonymous pipes;
  - sockets;
  - host files on FIFOs and devices (regular files block only briefly, and Linux does not interrupt them either);
  - `WinSendMsg` to another thread;
  - critical-section waits;
  - CMD.EXE's child waits;
  - 16-bit programs' calls.
- **Tests:**
  - `host_signal.rs` and `signals.rs`: the `SIGQUIT` mapping and the Ctrl+\ byte;
  - `vcpu.rs` `a_signal_leaves_the_modal_loop_for_its_handlers`;
  - `npipe.rs`: a message cut mid-frame arrives whole and before later ones, and a byte stream cut mid-chunk;
  - `tests/integration.rs`:
    - `test_ctrl_backslash_from_the_keyboard_is_ctrl_break`;
    - `test_sigquit_is_ctrl_break`;
    - `gui_pm_dlg_signal_test_signals_reach_a_modal_dialog` (7 checks; it fails without the modal-loop change);
    - `test_pipe_writes_interrupted_mid_message` (15 checks).

## Addendum (2026-12-01): PM programs and the signal focus

The *Control Program Guide and Reference* (`DosSetSignalExceptionFocus`, its notes) says a Presentation Manager program cannot take the signal focus and gets `ERROR_INVALID_PROCID`.
Warpine follows it: a program importing PMWIN or PMGPI (`SharedState::pm_app`, set before its first thread runs) gets 303 and its focus count stays as it was.

Warpine ends a process that has no focus when INTR or BREAK arrives, without running its handlers.
A PM program could then never handle a signal sent to it with `DosSendSignalException`, which the reference allows.
So a PM program's handlers always get INTR and BREAK; when none continues, the process ends as before.
This is Warpine's choice (unverified, `doc/unverified.md`). The focus is still per process, not shared across the session (`doc/TODOs.md`).

## Addendum (2026-12-08): the screen group's signal focus

**Context.**
The Programming Guide ([Handling Signal Exceptions](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/814_L4_HandlingSignalExcept.html)) says a process that calls `DosSetSignalExceptionFocus(SIG_SETFOCUS)` "remains the signal focus for its screen group until it calls DosSetSignalExceptionFocus again with the Flag parameter set to OFF,
or until another process in the screen group makes a call to the same function with Flag set to ON",
and the [function's remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/1760_L2H_DosSetSignalExceptio.html) that it "causes the calling process to become the signal focus for its screen group".
Warpine kept only each process's own count:
Ctrl+C at a terminal, which reaches every process of the terminal's process group, ended each process without a focus, so a program that took the focus could not keep the shell or parent that started it alive.

**Decision.**
- **The screen group** is the host process group (`getpgrp`): a terminal sends Ctrl+C to it as a whole, and `DosExecPgm`'s children share it.
- **Who holds the focus.** A session table, `sigfocus` beside the session records (ADR-0090), names each group's holder by host pid and start time.
  `DosSetSignalExceptionFocus` writes this process there while its count is above 0, taking the focus over from any other, and takes its own entry out when the count returns to 0.
- **Ctrl+C and Ctrl+\\ from the terminal** arrive as their own kind of request (`HostRequest::Terminal`).
  A process drops one when a live other process holds its group's focus; the holder takes it.
  A Ctrl+C read from the keyboard (raw input) by a process that does not hold the focus is sent to the holder. Without a holder, every process takes it as before.
- `DosSendSignalException` names its target and is not redirected; the count still decides whether that process's handlers see it.

**Warpine's choices (unverified):** the screen group as the host process group; the focus held while the count is above 0 (the Guide's single "OFF" read as the count returning to 0); a dead holder (another start time) counting as none.

**Tests:**
`signals.rs` `only_the_screen_groups_focus_takes_ctrl_c_from_the_terminal` and `the_focus_table_reads_what_it_writes_and_skips_the_rest`; `test_ctrl_c_at_the_terminal_goes_to_the_signal_focus` (kill_test's `focus` parent survives a `SIGINT` to its process group while its child, the focus, takes it).

## Addendum (2026-12-08): the screen group's key, and letting go (code review)

**Context.**
The code review of 2026-12-08 found that a package's processes, sharing the host process group of the program that started them, could take the focus and keep Ctrl+C from the terminal's program, as could a detached child; that every `SIG_UNSETFOCUS` took the focus back; and that `DosSendSignalException` to a child could reach a process that had reused its pid.

**Decision.**
- **The key.**
  The focus table keys a screen group by host process group and package (`FocusKey { group, package }`; lines `<group> <package> <pid> <start>`), so a package's processes hold a focus apart from the program that started them.
  Detached processes (`WARPINE_DETACHED`, `signals::DETACHED_ENV`, set for `EXEC_BACKGROUND` and inherited, removed by `WinStartApp`) belong to none and never take the focus.
  *(Round 2: processes outside their terminal's foreground group no longer belong to none; see below.)* Without a terminal the key stays the process group.
- **Letting go.** Only `SIG_SETFOCUS` takes the focus; only the `SIG_UNSETFOCUS` that brings the count to 0 lets it go (`focus_change`); other unsets change nothing.
- **A child's pid.**
  `DosSendSignalException` to a child opens a pidfd (`ProcessHandle::open`) under the process manager's lock, after `try_wait` shows the child is not yet reaped, and signals through it after the lock; without pidfds (Linux before 5.3) it signals at once, under the lock.

**Warpine's choices (unverified):** the package in the key; detached processes in no screen group.

**Round 2 (review of the fixes).**
Testing the terminal's foreground when the key was taken lost a background job's focus (`warpine cmd.exe &`) and its typed Ctrl+C.
The screen group (process group and package) is now taken once per process (`signals::group_key`, kept in a `OnceLock`).
The terminal's foreground is consulted only for a `SIGINT` / `SIGQUIT` that arrives (`in_background`, used by `terminal_signal` alone):
a process in the background takes it itself, since the terminal did not send it. Detached processes still have no screen group.
`record_signal_focus` no longer writes over a focus table it cannot read (a session table that is too large is now an error for every caller of `SessionTables::read`, see ADR-0172's addendum).

**Not yet (`doc/TODOs.md`):** `WinStartApp`'s children share the starter's process group, and so its key.

**Tests:**
`signals.rs` `a_package_takes_no_focus_from_the_terminals_program`, `nested_focus_counts_do_not_take_the_focus_back`, `typed_ctrl_c_goes_on_to_the_focus`, `a_child_is_signalled_through_its_pidfd`, `a_background_job_keeps_its_focus_and_typed_ctrl_c`; `test_ctrl_c_at_the_terminal_goes_to_the_signal_focus` still passes.

## Addendum (2026-12-10): `WinStartApp`'s children in a screen group of their own

`WinStartApp`'s children shared their starter's host process group, so its screen group and signal focus.
A session it starts is the user's own program, not part of the starter.
Its children now start in a process group of their own (`Command::process_group(0)`), so they get a screen group of their own.
The terminal's Ctrl+C is not theirs, and they are background jobs of the terminal (`in_background`).
Their standard input is `/dev/null`, so no read of the terminal stops them; their output stops only where the terminal's `tostop` is set.
`DosExecPgm`'s children keep their parent's group, as OS/2's child processes share its session.

## Addendum (2026-12-27): `START` begins a session as `WinStartApp` does

What CMD.EXE's `START` began stayed in its shell's process group, and detached when the shell was.
It is a session of its own too (ADR-0082), so it now gets both of what `WinStartApp`'s children get: no `WARPINE_DETACHED`, and a process group of its own.
The mark is never removed without the new group: in the group of a detached shell, the program could take the terminal's Ctrl+C from the program that has it.
So Ctrl+C at the terminal no longer ends what `START` began there. What `DETACH` starts is unchanged.

**Tests:** `child_starts::start_begins_a_session_of_its_own`.
