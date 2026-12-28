# ADR-0223: Session services that die

- **Status:** Accepted (2026-12-23); built (round fifty)
- **Date:** 2026-12-23
- **Deciders:** the maintainer (the round), with Claude (the choices below).
- **Extends:** ADR-0162 (the Workplace Shell process), ADR-0166 / 0167 (the message bus and its launcher), ADR-0186 (the service manager)
- **Sources:** none: OS/2 has none of these services. Warpine's own design, unverified. Linux `pidfd_open(2)` and `proc_pid_stat(5)`.

## Context

A session's services are ordinary host processes: the bus's broker and its launcher, the service manager, the Workplace Shell, the desktop server.
Any of them may crash or be killed while a program waits for its answer. The desktop server's end was decided and tested before (ADR-0151, ADR-0190):
it ends the session's PM programs. For the others, a survey found that a caller gets an error, but that not everything came back:

- After the **broker** died, the service manager and the Shell stayed off the bus for good. A new broker then found nobody owning their names, and starting them again did not help, as the ones still running held the lock and the pipe.
- A new broker counted its calls and clients from 1 again.
  A program that took a call from the old broker and answered it over a new link could answer another caller's call.
  For the Shell's file dialog that is one package's file given to another.
- After the **launcher** died, no call started a provider while its broker lived.
- After the **Shell** died, a program that had started it could wait 15 s and fail, although the next one served:
  it told the new pipe from the old by its inode, which file systems give out again. A call made before the Shell's end was seen failed too.
- A session begun by the Shell itself, as a login session is (ADR-0206), started **two Shells**: that program and the service manager's, from `WPSHELL.SVC`.
  Whichever came second to the pipe ended; when that was the first program, the login ended with it (8 of 240 fresh sessions here).
- After the **service manager** died, its services went on without it. The next manager knew nothing of them: it said "stopped" of a running service, and started a second copy when asked. Nothing started a manager again but a call to it.

## Decision

1. **A caller gets an error, at once.**
   A call that waits when the broker dies ends with `ERROR_BROKEN_PIPE`, as does `WrpBusReceive`; one whose callee dies ends with `ERROR_GEN_FAILURE` and the error `org.warpine.Error.NoReply`.
   A call the Shell was carrying out ends as the call does when it fails; one it had not taken yet is carried out by the next Shell.
   Warpine does not send a call again by itself, nor carry it out in the caller's process instead: it may have been carried out.
2. **A program takes a lost bus up again itself:** `WrpBusOpen` gives a new link, starting a broker when none runs. Its names and subscriptions are asked for again by the program.
3. **Warpine's own services do so by themselves.** The service manager and the Shell go back on the bus at once and own their names again.
   When two buses in a row last less than ten seconds, or one cannot be opened, they wait 1 s, doubled up to 60 s, so a broker that cannot live is not started in a loop.
4. **A broker's numbers start at random:** its calls' and its clients' unique names. What was kept from an earlier broker then names nothing.
5. **Without its launcher the broker says so** in its answer, and a program outside packages starts the provider itself, as it does with `WARPINE_BUS_LAUNCHER=off`. The broker cannot start a launcher: its system call filter refuses `exec`.
6. **The service manager keeps a record** of what it runs (`services.running` in the services directory:
   each process and when it started) for as long as there is something to run. A new manager takes those services on.
   The end of one of them is read from its pidfd (`PIDFD_GET_INFO`, Linux 6.15).
   One that ended meanwhile, or ends on an older kernel, gives no exit code to a process that is not its parent:
   it counts as failed, so `on-failure` starts it again. The record says which are not to be started again (`last`): those whose stop was asked for.
7. **A session whose manager died gets a new one** when the next program starts from outside Warpine, or at the next call to `org.warpine.Services` or to a name one of its services provides.
8. **The Shell starts again at the next call that needs it,** as it does when none runs (ADR-0162).
9. **A program started from outside with a session service's own command line is that service.**
   The manager it starts is told so (`--services DIR --runs NAME PID`) and takes it on:
   it is running, for `Status` and for the services that need it, and is not started again when it ends, as whoever started it sees that.

## Alternatives

- **A watchdog process for all of them:** one more process that may die, for services that are nearly always asked for by somebody who can start them.
- **The broker ends when its launcher dies,** so that a new pair starts: every program would lose its names, and a package its bus, for a loss most would not notice.
- **The manager's services end with it** (`PR_SET_PDEATHSIG`): simple, but a manager's crash would stop work that has nothing wrong.

## Consequences

- **Packages:** a package's process cannot take a lost bus up again. Its sandbox may start no broker, and its namespace is registered with the old one. It gets errors until it is started again.
- **While the broker has lost its launcher,** a package's call starts no provider, and nobody's call starts a service of `C:\WARPINE\SERVICES`: a program can start only the Shell and packages itself.
- A service whose exit code nobody could read may be started once more than its `on-failure` asks for. On a kernel before 6.15 that includes the Shell: shut down after its manager had died, it comes back once.
- **The Shell's desktop:** a Shell that dies takes its desktop window along, and the one started at the next call serves without it. In a login session (ADR-0206) the session ends. Bringing the desktop back is left open (`doc/TODOs.md`).
- A service started in the instant before the manager dies, and not yet recorded, is not known to the next one.
