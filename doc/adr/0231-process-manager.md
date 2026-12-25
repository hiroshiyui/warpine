# ADR-0231: A process manager in the desktop server

- **Status:** Accepted (2026-12-25); not built
- **Date:** 2026-12-25
- **Deciders:** the maintainer (that there is one, as a PM window and a component of Warpine itself), with Claude (the choices below).
- **Extends:** ADR-0034 (ending a process from outside), ADR-0052 and 0056 (the desktop server and its switch list), ADR-0223 (session services that die)
- **Sources:** IBM's *Control Program Programming Reference* for what a program ended from outside sees (`XCPT_SIGNAL_KILLPROC`, `DosExitList`). The process manager itself is Warpine's own design, unverified: OS/2's Window List showed programs, not processes. Linux `proc_pid_stat(5)`, `pidfd_open(2)`, `pidfd_send_signal(2)`.

## Context

A user who wants to know what runs in the session, or to be rid of a program that hangs, has little to do it with:
- The Window List has the programs with a window. One without a window, or a child left behind, is seen nowhere.
- A window's Close is a request the program carries out. One that hangs does not, and what is left is the host's `kill`, by someone who can tell Warpine's processes apart.

The parts are there: each process has a record in the session's directory with its host process and when that started (`session_threads.rs`), the guarded directory says which package it is of, and ADR-0034 ends a process in order, with its exit list and a time limit.

## Decision

1. **It is part of the desktop server,** not a program. The server draws its window and handles its input itself. So it works while every program hangs or the Workplace Shell is gone, and no guest gets the right to see or end other programs for it. With `WARPINE_DESKTOP=local` there is none: each program has a desktop to itself.

2. **It looks and works like a PM window:** the same frame, colours, fonts and controls, the scale of the session, and every function by keyboard. It is drawn with Warpine's own chrome code on a `Canvas`. The server has no list or buttons of its own yet; it gets only the few this window needs, not a second PM.

3. **What it shows:** each process of the session, with or without a window, under the one that started it: name, OS/2 process ID, state, memory, processor time as a share, threads, and its package. The state is *running*, *not answering* (its message queue has waited for more than five seconds) or *ending*. Warpine's own services are shown greyed. The list is read again each second while the window is open, and not at all otherwise.

4. **Two ways to end a process:**
   - **Close:** a program with a window is asked as its window's Close asks it, so it may offer to save. One without a window gets `XCPT_SIGNAL_KILLPROC` and runs its exit list, as `DosKillProcess` has it.
   - **Force close:** after a question that says unsaved work is lost, the process ends at once by `SIGKILL`. For a package, all its processes end.

   What a process shared with others is taken back as after any process that dies. Children stay, unless the user chooses *Force close with what it started*.

5. **What it may end:**
   - **Only processes of this session.** Programs outside packages can write the session's records, so a record is no proof: a false one could name any process of the user's. The server opens a pidfd, then checks the owner, the start time and that the process runs Warpine's own executable, and signals through that pidfd alone. What does not pass is not listed.
   - **The Workplace Shell** can be ended, after a question of its own: its desktop goes, and in a login session so does the session (ADR-0223).
   - **Warpine's services,** the desktop server among them, cannot be ended here.

6. **Only the user's own input reaches it.** No call, message or service opens it, reads its list or presses its buttons, and programs do not see it among the session's windows. Its window stays above all others, a system-modal box and its veil included, since that may be what hangs.

7. **How to open it:** Ctrl+Shift+Esc, which the server keeps from programs as it does Ctrl+Alt+Esc; an entry in the server's own system menu of a window, below *Window list*. A button in the Shell's Window List and Task Bar menu would need a call that opens it: that call takes no arguments, gives nothing back, and is refused to packages.

The [twelve-factor](https://12factor.net/) principles behind it: processes may end at any moment without harm (IX), and what a process is comes from the session's records and the host, not from state of its own (VI).

## Alternatives

- **A guest program,** such as the Text Editor, with a privileged service behind it. Easiest to draw, since it has all of PM. But it hangs with what it should help against, needs `/dev/kvm` and memory when these may be short, and its service would be a way for any program to end others.
- **A part of the Workplace Shell:** the same, and there is none without the Shell.
- **A host program with the host's toolkit:** another look, another dependency, and nothing in a login session without a host desktop.
- **Only the Window List with a Force close:** small, but it leaves out the processes without windows, which are the hard ones to find.

## Consequences

- A hung program no longer needs the host's tools.
- The desktop server grows by a list, buttons and a question, and by the right to end processes. It is trusted with the session's input already, and it still takes no request to end anything from its clients.
- To tell *not answering*, a program's process reports how long its queue has waited: a change of the desktop's protocol.
- If the desktop server itself hangs, this does not help.
- **To find out when building:** whether common host desktops keep Ctrl+Shift+Esc for themselves (then another key, or a setting); how a process's executable is checked from inside the server's sandbox.
- **Tests:** a program that refuses to close, one that hangs, one with children, one without a window, a package with several processes, the Shell; a false record naming a process outside the session, which must survive; a program that sends the window messages and keys, which must do nothing. Pictures compared with golden ones; `ci/check_desktop.sh` for the key on a real desktop.
- **Left out for now:** suspending a process, priorities, graphs, and which files a process has open.
- **Warpine's own (unverified):** all of it but what a program sees when it is asked to end.
