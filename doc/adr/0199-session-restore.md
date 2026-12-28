# ADR-0199: Session restore

## Status

Accepted (2026-12-13)

## Context

Since ADR-0190 the Workplace Shell's desktop ends a session (Shut down: the
pop-up menu of `WPSHELL /DESKTOP`, or the Task Bar's Warpine menu, ADR-0192),
asking every program in the switch list to save and close
(`WM_SAVEAPPLICATION`, then `WM_CLOSE`). OS/2's Workplace Shell started the
programs that were open at the last shutdown again (controlled by
`CONFIG.SYS`'s `RESTARTOBJECTS`); how it kept them is not documented, so
nothing of it is reproduced, `RESTARTOBJECTS` included. `doc/TODOs.md` asked for the same:
reopen the last session's programs where their windows were.

What is needed:

- something that knows how each program was started: its program file,
  parameters and directory. Only the program's own Warpine knows this
  (`exe_name`, the start-up arguments, the current directory); the Shell
  sees only switch-list entries (a window and a process ID);
- a store that outlives the session;
- a check on what gets restarted, as a restart runs a program on the
  user's behalf without being asked again.

## Decision

1. **The records** live in the user profile (`C:\OS2\OS2.INI`), in the
   application `WrpWPS:Session`. The record of key `P<n>` (n < 32, Warpine's
   own bound) is text, Warpine's own format (`src/loader/session_record.rs`):

   ```text
   PROGRAM=C:\APPS\EDIT.EXE
   PARAMETERS=notes.txt
   STARTUPDIR=C:\WORK
   POS=x,y,cx,cy,state
   ```

   - `POS` is the first frame's normal place in PM coordinates. A minimized
     or maximized frame records its restore place (`QWS_*RESTORE`), with
     `state` 1 or 2.
   - The record is bounded: a path or directory of up to 260 bytes,
     parameters of up to 1024, coordinates within `MAX_WINDOW_COORD`.
   - No field may hold a line break or other control character.
   - The decoder refuses anything else (unknown or repeated keys, junk
     numbers). It is pure and fuzzed (`pm_records`).

2. **Recording.**
   - Shut down first calls `wrp_wps_mark_session` (WPSCLS.DLL). It deletes
     the last session's records and writes `Recording` = `1`.
   - Then it posts its messages as before.
   - Each program's Warpine, dispatching `WM_SAVEAPPLICATION` to one of its
     `FCF_TASKLIST` frames (`WinDispatchMsg`), records itself while the mark
     is set (`session_restore.rs`). It takes the profile's write lock and
     records each program once, at most 32 in all.
   - A program's own handler of the message still runs, as before.

3. **Restoring.**
   - `WPSHELL /DESKTOP`, after opening the desktop, first clears the mark,
     so no program of the new session records itself.
   - It then takes every record and deletes it, so a record that fails is
     not tried again.
   - The setting `Restore` (`always`, `ask` (the default), `never`) decides
     what happens next. `ask` shows a Yes / No message box naming the number
     of programs. `WPSHELL /RESTORE ALWAYS|ASK|NEVER` writes the setting.
   - Each program starts with `WinStartApp`: `swpInitial` for its place,
     and `SAF_MINIMIZED` / `SAF_MAXIMIZED` for its state.
   - The Shell's status line says what was done.
   - `apps/wpshell/session.c` applies the decoder's checks again.

4. **What may be restarted** (both sides check it):
   - only a program that is an `.EXE` with an absolute path on a drive. Its
     host file must map back through the drives (`host_to_os2_path`), not
     through `os2_exe_path`'s `C:\<name>` stand-in for programs outside
     them;
   - no `..` part in the path; the path and the start directory in their one plain spelling: no `/`, no empty or `.` part (round six's final review:
     `C:\WARPINE/SHELL\…` or `C:\WARPINE\.\SHELL\…` would otherwise pass the Shell's folder check, as the drives accept those spellings);
   - nothing in `C:\WARPINE\SHELL`. The Shell's own programs are started by
     its service, never by a record;
   - a start-up directory that is empty or on a drive.

5. **Packages are not recorded.** A package's process works in its own
   confined profile (`ProfileTable::confine`) and may not write the user
   profile (Landlock leaves `C:\OS2` read-only to it). So it neither sees
   the mark nor writes a record, and the program skips the step
   (`exe_drive_path`). A record that names a program through a `.WAP` on a
   drive starts as that package (`ProgramFile::InPackage`), never with more
   rights. Restoring packages through the Shell's bus service is left open.

## Consequences

- Programs return without any change to them. Warpine's own applications
  and every PM program with a task-list frame get it.
- A program that refuses to close (it asks the user, who cancels) is
  recorded anyway. It is still running, and the next session starts it
  again.
- Any program outside a package can write the records, as it can write the
  rest of the user profile. It gains nothing it could not do itself: the
  checks keep a record from naming programs off the drives or the Shell's
  own, and the restart runs as an ordinary program of the user.
- Only the first `FCF_TASKLIST` frame's place is kept. A program with
  several frames comes back with one, placed as `WinStartApp` places a
  program's first frame (ADR-0170's start options).
- Tests:
  - `session_record`'s unit tests: round trips and refusals;
  - `session_restore`'s, capturing frames: normal, maximized, not in the
    task list, off the drives, a package, the Shell's, over the bound;
  - the `pm_records` fuzz target;
  - the integration test `gui_the_shell_restores_the_programs_of_the_last_session`,
    over two sessions: Shut down records the program, `/RESTORE ALWAYS`
    sets the setting, and the next desktop starts the program again and
    removes the records and the mark.
  - The `ask` box is not driven by a test.

Unverified (`doc/unverified.md`): the record's format and location, the
32-record bound, recording at `WM_SAVEAPPLICATION`'s dispatch, `ask` as the
default, and not recording packages.

## Addendum (2026-12-16): packages through the Shell (round seven S1)

Decision 5 left packages out: their processes cannot write the user
profile. They now ask the Shell, which can:

1. **`RecordSession(program, parameters, pos)`**, a method of
   `org.warpine.Shell` (`sdk/include/wrpsvc.idl`, last in its release
   order). A package's process calls it as it dispatches
   `WM_SAVEAPPLICATION` to one of its `FCF_TASKLIST` frames, in place of
   writing a record (`session_restore.rs`): `program` is its program's path
   in the package (`exe_drive_path` past the package's folder), `parameters`
   its arguments, `pos` the record's `POS` text. Once a process: after the
   Shell recorded it, or when no Shell answered; a FALSE (no Shut down
   recording) leaves it free to ask at a later one.
2. **The Shell's checks** (`wpshell.c`, `wrpshl_RecordSession`): only a
   package may call it (`WRPBUSMSG.szPackage`; programs outside packages
   record themselves); the package must be installed in `C:\WARPINE\APPS`;
   its main program is recorded as its `.WAP` there
   (`C:\WARPINE\APPS\EDIT.WAP`), another of its programs as its path through
   the `.WAP` (ADR-0170 addendum), checked as `EXENAME` is; the record is
   built and read back with the restore's decoder (`session.c`,
   `session_record`) and written only while the mark is set, with no
   start-up directory (a package starts in its data folder). So a record
   names a package by the file the user installed, never a path inside a
   mounted package, and restarting it gives it its own grants and nothing
   more.
3. **Keys of the Shell's own**, `S0`–`S31`: the programs' own `P<n>` are
   written under the profile's cross-process lock, held across the search
   for a free key; the Shell's profile calls take it only per call, so
   sharing the keys could let one record replace another. The mark clears
   both, and the restore reads both (at most 64 records).
4. **Both checks accept a package**: `allowed_program` (Rust and C) takes,
   beside an `.EXE`, a `.WAP` directly in `C:\WARPINE\APPS`.
5. **Shut down waits for the programs** before the Shell ends: a thread of
   its own (`wrp_wps_quit_after_programs`, `WPSCLS.DLL`) posts `WM_QUIT`
   once no other program has a switch-list entry, or after 10 s, so the
   Shell still answers the calls its programs make as they close. Before,
   it ended at once, and a package's call would have reached no Shell (or
   started a new one through the broker's launcher).

Tests: `a_packages_program_asks_the_shell_once` (the entry, once, nothing
written by the process itself); `session_record`'s refusals with the
`.WAP` cases; `gui_the_shell_restores_the_programs_of_the_last_session`
now runs a package of the same program beside it, and checks its record
(`PROGRAM=C:\WARPINE\APPS\FONTPKG.WAP`) and its restart.

Unverified (`doc/unverified.md`): the method, its once-a-process call, the
`S<n>` keys, recording a package by its `.WAP`, and the 10-s wait.
