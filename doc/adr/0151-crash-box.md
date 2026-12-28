# ADR-0151: A crash box for programs that end on an error

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

When a program traps and has no exception handler for it, Warpine writes a crash report (`crash_dump.rs`, `$XDG_STATE_HOME/warpine/warpine-crash-<pid>.txt`) to stderr and to a file, and ends the process.
Users who start PM programs from a desktop see only that the windows vanish. The report's path is printed where nobody sees it.

OS/2 showed a hard-error box in this case (the SYS3175 trap screen). That box's look and text are IBM's; Warpine needs its own.

The program cannot show a box itself: its thread is dead, and the program's other threads may be waiting on it.

## Decision

1. **What.** When a CPU exception without a handler ends a PM program, Warpine shows a message box titled "Program ended". It says which program ended and on which error and address, and where the crash report is. It has two buttons:
   - **Close** ends it, as do Alt+F4 and Esc.
   - **Show details** opens a second box with the fault's address, its error code and the registers.

   The process ends once the boxes are closed.
2. **How.** The box is Warpine's own message box (`message_box_spec`), on the PM desktop like any window.
   - **Who runs it.** The thread that trapped runs it on the host before the process ends (`crash_box.rs`).
   - **Its queue.** The box gets a message queue of its own, under a pseudo thread id no vCPU has (`CRASH_BOX_TID`).
   - **The loop.** A loop reads that queue as `WinGetMsg` does (`take_message`) and passes each message to the built-in windows, as a modal dialog's loop does.
   - **Programs.** No guest code runs, and the program's other threads wait.
3. **When not.** The box is not shown:
   - without a PM desktop (text-mode programs in a terminal, headless runs);
   - with `WARPINE_CRASH_DIALOG=off`. The test harness pins it off, so a program that traps on purpose does not wait for a click; the crash box's own test turns it on.

   It waits ten minutes at most.
4. **What stays.** The crash report is written as before, first.

## Consequences

- A program ending on an error says so on the desktop, with the report's path. The report's file name holds the process id, so the box's text varies from run to run (tests check it by its look and timing, not a golden picture).
- A crash of a thread other than the one with the box's queue works the same; a second crash while a box is open is not shown again.
- **Not yet:** a box for traps a program's own handler passes on (`XCPT_CONTINUE_SEARCH` to the end), and for crashes of the desktop server (done, addendum below).
- **Warpine's own (unverified):** the wording, the buttons and details, the ten-minute limit, which crashes show it.

## Addendum (2026-12-03): traps passed on, a desktop server that dies

- **Traps a program's own handlers pass on.**
  When the last handler of the chain answers `XCPT_CONTINUE_SEARCH`, the exception is as unhandled as a trap without handlers.
  Warpine now writes the crash report for it too (`CrashContext::PassedOn`:
  the `XCPT_*` number, the address, the registers from the exception's context record) and shows the same box, which names the exception "passed on" by the program's handlers (`report_passed_on`, `crash_box.rs`).
  - Not for `XCPT_SIGNAL`: a Ctrl+C or a kill the program let through ends it as asked, not on an error.
  - Before, such a process ended without a report.
- **A desktop server that dies.** Its PM programs already ended with it: their link to it is lost, and their GUI loop ends (exit code 1).
  Each now says so on stderr ("the desktop server has ended; …"). A box is impossible: the desktop is gone with the server.
- **Warpine's own (unverified):** the box for passed-on exceptions; leaving `XCPT_SIGNAL` out; the stderr notice.

