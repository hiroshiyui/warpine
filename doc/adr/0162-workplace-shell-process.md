# ADR-0162: A Workplace Shell process holds the session's Workplace objects

- **Status:** Accepted (implemented 2026-12-04; started on demand, and moving, copying and shadowing, since 2026-12-05; addenda below)
- **Date:** 2026-12-04
- **Amends:** ADR-0129 (the classes linked into each program), ADR-0130 (objects created through the user profile)
- **Sources:** IBM's OS/2 Warp 4 Toolkit *Workplace Shell Programming Guide* and *Reference* (kept in `doc/references/`, cited only):
  `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject`, `WinOpenObject`, `WinMoveObject`, `WinCopyObject`, `WinCreateShadow`, `WinRegisterObjectClass` ("the Workplace Shell process"; handles "valid in every process"); ADR-0022 (named pipes); ADR-0145 addendum (`SOMIR.DLL`, a library also shipped as a DLL); `doc/TODOs.md` (WPS classes; Text Editor program objects; login session level 2)

## Context

On OS/2 one Workplace Shell process holds every Workplace object of the session.
A program's `WinCreateObject`, `WinSetObjectData`, `WinOpenObject` or `WinDestroyObject` is carried out there, so an object exists once, a change shows at once in its open views, and the desktop and its folders are that process's windows.

Warpine has no such process yet:
- the Workplace classes are guest code, `libwps`, linked into each program (ADR-0129);
- the `Win*Object` calls only record and queue in the user profile, and a program that has the class makes the object when it asks for it (ADR-0130);
- so an object can be awake in several programs at once, a change reaches another program only when it next asks for the object, and two programs creating objects together can race on the profile's handle counter;
- a class DLL derived from a Workplace class cannot load, because it would carry its own copy of `libwps` and rebuild `WPObject` / `WPAbstract` (ADR-0130 addendum, 2026-12-04);
- open TODOs wait for it: program objects for the installed applications, `WinOpenObject`, the desktop as the session's shell (login session level 2).

## Decision

1. **The shell is a guest program built on the SDK.** `apps/wpshell` builds `WPSHELL.EXE`, installed in `C:\WARPINE\SHELL`.
   It is an ordinary OS/2 program on `libwps`, confined like every other (ADR-0111, 0124); the host gains no Workplace code.
2. **`libwps` also ships as a DLL, `WPSCLS.DLL`** (as the Interface Repository ships `SOMIR.DLL`), exporting the SDK classes' `<Class>NewClass` functions and class data.
   The shell and every class DLL derived from a Workplace class link against it, so a process has one `WPObject`.
   Programs may still link `libwps.a` statically; such a program must not load Workplace class DLLs (it would hold two copies), and it is told so in the SDK's documentation.
3. **One shell per session, found by its pipe.** The shell serves the message pipe `\PIPE\WARPINE\WPS` (ADR-0022). Creating the pipe is the claim:
   a second shell finds it taken and ends. No other registry is needed, and a shell that dies frees the name.
4. **The `Win*Object` calls go to the shell when it runs.**
   The host's `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject`, `WinOpenObject` (new), and later `WinMoveObject`, `WinCopyObject` and `WinCreateShadow`, open the pipe and send one request; the shell carries it out with `libwps` (`wpclsNew`, `wpSetup`, `wpFree`, `wpViewObject`) and answers with the handle or the result.
   Requests and answers are Warpine's own message format, one message each, with every string bounded and checked by the host before it is sent and by the shell when it is read.
   - **A timeout** (5 s, as an unresponsive program's input, ADR-0052) ends a call with failure; the call does not block the caller for ever.
   - **Without a shell**, the calls work as now: ADR-0130's records and queues. The records keep one format, so a shell started later finds everything recorded before it.
   - `WinQueryObject` and `WinQueryObjectPath` stay in the host, reading the profile: they need no object.
5. **The shell is the only writer of Workplace records while it runs.**
   Every create, change and destroy passes through it, so the handle counter is no longer raced between programs.
   A program's own `libwps` objects (a program linked with `libwps.a` that makes objects itself) still write the profile as now; that remaining race stays recorded in the TODOs.
6. **Start.** The shell starts on demand:
   a `Win*Object` call that needs it (`WinOpenObject`) and finds no pipe starts `WPSHELL.EXE` as a detached process (`DosExecPgm`'s `EXEC_BACKGROUND` path) and waits for the pipe, up to the timeout.
   A session can also start it at once (the configuration program, and later the login session's shell).
   At its start the shell makes every recorded object that no process has made yet (ADR-0130's records without saved values) and applies what is queued.
7. **Registered classes.** At its start, and after each `WinRegisterObjectClass` / `WinDeregisterObjectClass` (the host tells it with a request), the shell loads the registered class DLLs through `WPSCLS.DLL` (`wrp_wps_find_class`).
8. **Not decided here:**
   the desktop folder as a full-screen window behind every other (the session's shell, login session level 2); objects other than files crossing between programs in drag and drop; replacing classes (`WinReplaceObjectClass`).
   Each comes with its own ADR or addendum.

## Consequences

- An object exists once, in the shell, and a change through `WinSetObjectData` shows at once in its open views; `WinOpenObject` opens a view from any program.
- Workplace class DLLs work, through `WPSCLS.DLL`; the class-DLL gap of ADR-0130's addendum closes for programs and DLLs that use it.
- The handle counter's race between programs is gone while the shell runs.
- A call to the shell costs a pipe round trip, and a hung shell makes the calls fail after 5 s instead of hanging the caller.
- Two paths stay: with the shell and without (ADR-0130's). Both keep the same records, and the tests run both.
- Tests:
  a scripted session where one program creates an object and the shell's open view shows it; a class DLL derived from `WPAbstract` loaded in the shell; a second shell refused; the timeout with a shell that does not answer; the calls without a shell, as today.
- **Warpine's choices (unverified):**
  the program's name and place (`WPSHELL.EXE`, `C:\WARPINE\SHELL`); `WPSCLS.DLL`; the pipe `\PIPE\WARPINE\WPS` and its message format; the 5-s timeout; starting on demand; making every unmade recorded object at the start.

## Addendum (2026-12-04): as implemented

- **Who writes**:
  in the shell's process the host knows it is the shell (it created `\PIPE\WARPINE\WPS`, `SharedState::wps_shell`) and carries the `Win*Object` calls out itself on ADR-0130's records.
  The shell answers a request by making that call, then making, updating, freeing (`wpFree`) or opening (`wpOpen` / `wpViewObject`) the object with `libwps`.
  So every record write while the shell runs happens in one process, and the records keep one format with or without a shell.
- **Threads**:
  the pipe's thread posts each request to the main thread's object window and waits on an event semaphore for the answer, so objects and their views live on the thread that reads the shell's messages.
  (Warpine runs a `WinSendMsg` to another thread's window on the sender's thread, which would have given the views to the pipe's thread.)
  An instance is disconnected only after the client closed its end, as `DosDisConnectNPipe` throws away an answer not yet read.
- **The session** is the pipes' directory (ADR-0022): a program's children share it, and independent processes only when given the same `WARPINE_PIPE_DIR`. A program outside the shell's session works without it.
- **Classes** (decision 7) need no message: `libwps` loads a registered class when an object of it is first asked for (`wrp_wps_find_class`).
- **Not yet**: starting the shell on demand (decision 6; done 2026-12-05, addendum below). `WinMoveObject`, `WinCopyObject` and `WinCreateShadow`, and a test with a shell that never answers (done 2026-12-05, addendum below).
- **Tests**:
  `samples/wps_dll_test` (a `WPAbstract` subclass in its own DLL over `WPSCLS.DLL`) and `samples/wps_shell_test` with `workplace_shell_process_carries_out_object_calls` (create, change, open, destroy through the shell; an object recorded before it started; a second shell refused; `/Q`).

## Addendum (2026-12-05): the shell started on demand

Decision 6 needed a start that makes the shell no program's child: a `DosExecPgm` child would be the caller's, seen by its `DosWaitChild`, ended by a `DosKillProcess(DKP_PROCESSTREE)` of it, and its output relayed to it.

- **Who starts it**: `WinOpenObject`, the one call that cannot be carried out without a shell.
  When it finds no shell, the host starts `C:\WARPINE\SHELL\WPSHELL.EXE` (where `make -C apps install` puts it) and makes the call once the shell serves its pipe.
  `WinCreateObject`, `WinSetObjectData` and `WinDestroyObject` start none:
  without a shell they work on the profile's records, as before, and the shell makes those objects at its start.
- **How** (`Loader::start_session_program`, `process.rs`):
  the same `warpine` program, given what a `DosExecPgm` child gets from the session — the pipes' directory, the shared arena and semaphores, an OS/2 process id and a slot of the session's threads (`admit_child`), the caller's environment and current directories — but the null device for its standard handles, and no place in the caller's child table.
  A thread of the caller reaps it if it ends first; after the caller's end it is the host's.
  It stays in the caller's systemd scope and confines itself as every process does.
- **Waiting**: one start at a time in a process (a lock); a thread that waited for it first tries its call again, since another thread's shell may serve by then.
  Then the start, and the call is made once the pipe's socket is a new one — not one a shell that ended left behind, which the new shell replaces (ADR-0022) — for up to 15 s; after that, or when the shell is not installed or cannot start, `WinOpenObject` gives FALSE.
  While the shell a process started still runs, that process starts no other: a later call waits only until the first start's deadline (code review 2026-12-05:
  a shell that ran without ever serving its pipe was started again at every call, and the copies piled up). Two programs starting a shell at once are safe:
  the second shell finds the pipe taken and ends (decision 6).
- **Not here**: a session that starts its shell with itself belongs with the login session (TODO "A Warpine login session, level 2"); a shell's log (its output goes nowhere).
- **Warpine's choices (unverified)**: only `WinOpenObject` starts the shell; the path `C:\WARPINE\SHELL\WPSHELL.EXE`; the 15-s bound; the shell's output discarded.
- **Tests**: `wps_shell_test ondemand` in `workplace_shell_process_carries_out_object_calls` (the shell installed on drive C, none running:
  `WinOpenObject` starts it and opens the view, `WinDestroyObject` reaches it, and it outlives the program until `WPSHELL /Q`); `without_a_shell_the_calls_stay_here` (none installed:
  FALSE at once).

## Addendum (2026-12-05): moving, copying and shadowing through the shell

- **The calls**:
  `WinMoveObject`, `WinCopyObject` and `WinCreateShadow` (PMWP 287–289, Open Watcom's import library; `(HOBJECT hObjectofObject, HOBJECT hObjectofDest, ULONG ulReserved) -> HOBJECT`, the *PM Reference*) go to the shell as requests 6, 7 and 8, the object's handle and the destination's in the two numbers.
  Like `WinOpenObject` they need the shell, which they start when none runs (addendum above); in the shell's own process they give NULLHANDLE, as its program calls the methods itself.
- **In the shell**: the object and the destination are made or awakened by handle; the destination must be a folder.
  `wpMoveObject`, `wpCopyObject(…, FALSE)` and `wpCreateShadowObject(…, FALSE)` do the work (`libwps`:
  a file moves or is copied on disk; an abstract object's folder is recorded, ADR-0130 addendum).
  The answer is the handle of the object moved — a file's handle is its path's, so it changes — of the copy, or of the shadow; NULLHANDLE when the method refuses (`OBJSTYLE_NOMOVE`, a name in use …) or the destination is no folder.
- **The timeout** is tested: a pipe that takes the request and never answers makes the call fail after 5 s, without starting another shell (`a_shell_that_does_not_answer_fails_the_call_in_time`).
- **Warpine's choices (unverified)**: the request numbers; the moved object's handle as the answer (the Reference gives the new handle without saying when it changes); `ulReserved` ignored.
- **Tests**: `wps_shell_test` (a file moved, copied and shadowed into folders through the shell; a destination that is no folder refused) in `workplace_shell_process_carries_out_object_calls`, which reads the shell's log.

## Addendum (2026-12-05): known limit — who may be the shell

A code review noted that the shell is whichever process creates `\PIPE\WARPINE\WPS` first. Any program of the session can therefore pose as the shell:
it receives the other programs' object requests (class, title, setup strings, location) and may answer them with any handle.
A program that created the pipe also counts as the shell for its own calls from then on.

- **Accepted for now.** It stays inside one user's session, among programs that already share its pipes, shared memory and drives (ADR-0022, ADR-0049):
  no host access or confinement is gained, and a program that wants another's objects can read the user profile directly.
  It is no escape from the guest (ADR-0111, ADR-0124).
- **Revisit** with the login session (TODO "A Warpine login session, level 2"), when the shell becomes the session's own:
  the host could let only the program installed as `C:\WARPINE\SHELL\WPSHELL.EXE`, or a process the session starts as its shell, create the pipe, and refuse the name to others.
- **Recorded** in `doc/unverified.md` as Warpine's choice.

## Addendum (2026-12-05): one shell per login (ADR-0163)

The shell's pipe is in the login session's directory by default, so programs started independently (from different terminals) share one Workplace Shell.
The known limit above (any program of the session can create the pipe first) now spans the user's login.

## Addendum (2026-12-11): the remaining race (decision 5)

The race decision 5 left to programs that make objects with their own `libwps` is closed by ADR-0130's addendum of the same day:
the user profile's writes hold a lock every process shares, and `WPAbstract` takes its handles from the host's allocator (`WrpWpsReserveHandle`).

## Addendum (2026-12-11): only the installed shell serves the pipe

The known limit above (whichever program creates `\PIPE\WARPINE\WPS` first is the shell) is closed.

- `DosCreateNPipe` of the shell's pipe is refused (`ERROR_ACCESS_DENIED`) unless the program is `C:\WARPINE\SHELL\WPSHELL.EXE` (`os2_exe_path`, compared without case; a package's program has another path, and is kept from Warpine's pipes besides).
- No guest may change `C:\WARPINE\SHELL` or what is beneath it, whatever the drive or case it names it by (`DriveManager::keep_from_guest`, the check `protect_from_guest` uses, without making the folder, which need not exist:
  a guest cannot make it either). Warpine's installers write it from the host (`make -C apps install`, the tests, `ci/check_desktop.sh`).
- So the program that serves the pipe is the one the user installed. A host process of the user can still replace it, which no guest confinement covers.
- **Warpine's own (unverified):** the rule and the folder kept.
- **Tests:**
  `wps_shell_test pose` in `workplace_shell_process_carries_out_object_calls` (the pipe refused to another program, a write into the folder and a folder made inside it refused); every shell the tests start runs from `C:\WARPINE\SHELL`.

## Addendum (2026-12-11): the desktop

Decision 8's first point is decided by ADR-0190:
`WPSHELL /DESKTOP` shows `C:\Desktop` as the screen's background, a frame the host keeps below every other (`WrpSetDesktopWindow`, WARPINE.37, the installed shell's alone), started with the session by `WPSHELL.SVC`; its pop-up menu's Shut down closes the session's programs and ends the shell.

## Addendum (2026-12-11): only a shell stops the shell

- **Status:** Accepted (the PM / WPS plan after ADR-0191, move L1).
- **Context.** `WPSHELL /Q` stops the shell by sending `OP_QUIT` on its pipe, but any program of the login could send the same request and stop it, and the pipe told the shell nothing about its client.
- **Decision.**
  1. **The open request names the client's program.** A client's open request carries its OS/2 program path.
     Warpine's host code writes it (`Loader::os2_exe_path`), never the guest, and the server's Warpine keeps it with the connected instance (`InstState::client_program`).
  2. **The server end can ask for it.** `WrpQueryPipeClient(hpipe, pszProgram, cb)` (WARPINE.38) returns it:
     `ERROR_BAD_PIPE` for a handle that is no server end, `ERROR_PIPE_NOT_CONNECTED` without a client, `ERROR_BUFFER_OVERFLOW` when it does not fit.
  3. **Only the shell may stop the shell.** The shell honours `OP_QUIT` only from `C:\WARPINE\SHELL\WPSHELL.EXE`, the program `/Q` runs as; any other client gets 0, and the shell serves on.
- **Consequences.** A host process of the same user that bypasses Warpine can still write any request (outside the threat model, as ADR-0066 has it). `samples/wps_shell_test`'s `quit` mode checks the refusal.
