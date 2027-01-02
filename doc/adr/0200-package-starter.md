# ADR-0200: The package starter

## Status

Accepted (2026-12-16)

## Context

A package runs in namespaces of its own (ADR-0169). Only those namespaces
close two gaps that Landlock and seccomp leave open:

- Landlock does not mediate `connect`, so a package outside its namespaces
  can reach any Unix socket it can name, such as the host's session bus
  and agents.
- The desktop server knows a package outside its namespaces only by its
  own `Confine` message (ADR-0169 addendum).

A package that a confined Warpine process starts (CMD.EXE, `DosExecPgm`,
`WinStartApp`, the Workplace Shell) inherits that process's seccomp filter
and Landlock domain. Inside that domain no namespace or mount can be made.
Since the ADR-0169 addendum of 2026-12-15, such a package runs without
namespaces rather than being refused. That leaves both gaps open for the
most common way packages are started.

`doc/TODOs.md` asked for an unconfined helper that makes the namespaces
and still gives the starter what `DosExecPgm` gives:

- the exit code and result codes;
- the standard handles and inherited handles;
- `DosWaitChild` and `DosKillProcess`;
- the session.

The session's bus launcher (ADR-0167 step 2) cannot be that helper. Its
starter is often confined, so it inherits that confinement too.

## Decision

1. **A helper per login session.** `warpine --package-starter <services
   dir> <pid>` is started by a Warpine program that the host started (not
   a package, not a child of another Warpine process). It starts before
   that program confines itself, so it runs unconfined, as the services
   manager does (ADR-0186).
   - It holds `package-starter.lock` in the services directory and listens
     on `package-starter.sock` there (mode 0600, peers of its own user
     only).
   - A second helper finds the lock taken and ends.
   - Every such program holds a connection to it while it runs, counted
     once the helper answers the hold (an ending helper answers none, and
     the program starts another). A program that ends says so and waits
     for the answer: when it held the last connection and no package runs,
     the helper removes its socket and lock and ends before answering, so
     the session's directories go with their last process. Otherwise the
     helper ends when no program holds one, no package it started still
     runs, and nothing changed for 5 seconds. None is started with
     namespaces or the sandbox off.
   - `WARPINE_PACKAGE_STARTER=off` starts none.
   - The helper serves no process in a package's namespaces (addendum
     2026-12-17). A package run without namespaces can reach it (Landlock
     does not mediate `connect`), which is the same gap as its other
     sockets (`doc/TODOs.md`).
2. **The relay.** The confined child that would otherwise run the package
   without namespaces hands itself over instead. This is the process the
   starter spawned as usual: its host `Child`, its exit-report pipe and its
   admitted OS/2 identity stay the starter's. It sends the helper:
   - its command line from the package on (no switches);
   - its environment, filtered to Warpine's inherited variables (below);
   - every descriptor it inherited, each with its number, one per packet
     (`SCM_RIGHTS`);
   - an `O_PATH` descriptor of the package file, opened under its own
     Landlock domain;
   - its process group.

   Then it waits:
   - The signals Warpine sends between processes (the request signals,
     the flag signal, `SIGINT`, `SIGQUIT`, `SIGTERM`) are forwarded to the
     helper with their values.
   - At the package's end it ends the same way: the same exit code, or the
     same signal.
   - The package writes its OS/2 exit report into the same pipe, so
     `DosWaitChild` and `WM_APPTERMINATENOTIFY` see its whole return
     code.
3. **What the helper checks and starts.**
   - The first argument must be a host path to a `.WAP` file, and the same
     file (device and inode) as the descriptor the relay opened. So it can
     start only what the relay could read.
   - It starts `warpine <package> <arguments>` on that path, with its own
     environment, which is the session's. It drops the variables a Warpine
     parent passes (the bus launcher's `PROCESS_ENV`) and
     `WARPINE_STARTED_CONFINED`. It adds back only the relay's values of
     those inherited variables, never another setting such as
     `WARPINE_SANDBOX` or `WARPINE_NAMESPACES`.
   - The relay's descriptors are placed at their numbers. The process joins
     the relay's process group where the kernel allows it.
   - The started process is an ordinary anchor: it makes the package's
     namespaces and confines itself by its manifest.
   - When the relay's connection closes (the relay was killed: by
     `WinTerminateApp`, by a `SAF_STARTCHILDAPP` starter's end, or by
     `SIGKILL`), the helper kills the anchor, and the program inside ends
     with it (`PR_SET_PDEATHSIG`).
4. **Fallback.** With no helper (`off`, none running, a refusal, or no
   answer within 15 s), the package runs without namespaces as before, and
   says so.
5. **Limits:**
   - 64 arguments, 64 variables and 64 descriptors a request, descriptor
     numbers below 1024, each value one packet (128 KB), 1 MB a request;
   - a request that breaks them, or arrives in any other order, is refused
     and its connection closed;
   - the request reader is pure and fuzzed (`package_starter`).

## Consequences

- **Gains:** packages started by CMD.EXE, `DosExecPgm`, `WinStartApp` and
  the Workplace Shell run in their namespaces. This closes the `connect`
  gap and the server's second-connection gap for them.
- **Costs:** a package start from a confined process costs one more
  process (the relay) and a round trip.
- **Limit of the lifetime rule:** a confined program that outlives every
  program the host started (an `EXEC_BACKGROUND` child) may find no helper
  5 s later. Its packages then run without namespaces, as before.
- **The helper is a new unconfined process.** It trusts only its own
  environment, a `.WAP` path the relay proved it could open, and the
  inherited variables. What it starts confines itself as any package does.
- **Unverified (Warpine's own design):** the protocol, the variable
  allowlist and the lifetime rule.

## Addendum 2026-12-16: hardened after review (round eight K group)

- **The session's directories are the helper's.** A relay's
  `WARPINE_PIPE_DIR` must be the pipe session whose services directory the
  helper serves, and its `WARPINE_THREAD_DIR` a thread directory of this
  user beside it, named as Warpine names them (`warpine-threads-<uid>` or
  `-<uid>-<pid>`), a real directory closed to others; else the request is
  refused. These become the package's grants and binds, so a relay naming
  `$HOME` would have granted it.
- **The package is proved readable.** The relay sends a descriptor opened
  for reading (Landlock checks that, not `O_PATH`), and the helper sets
  `WARPINE_PACKAGE_IDENTITY` itself from it, so a file swapped in before
  the anchor opens the path is refused.
- **The whole exit code.** The helper gives the anchor an exit-report pipe
  of its own (ADR-0090) and sends the code back with the wait status; the
  relay reports it to its parent before it ends the same way.
- **Limits.** At most 64 connections at once, a request whole within 10 s,
  a pause of 100 ms after a failed accept, and the descriptor limit raised
  to the hard limit.
- **The helper's end.** The package's anchor gets `PR_SET_PDEATHSIG`
  (SIGKILL) and inherits nothing but the descriptors placed
  (`close_range` with `CLOSE_RANGE_CLOEXEC`).
- **Hosts without namespaces.** Where they cannot be made, the confined
  child runs the package without them, as before. The helper tries to make
  them in a child of its own (`namespace::can_make`) and refuses the
  request when it cannot; the relay then goes on without them. The host's
  settings alone do not tell: on GitHub's runners
  `kernel.apparmor_restrict_unprivileged_userns` is 1 while the CI
  container may still make them, and a check of that setting sent every
  package there down the fallback (CI of 6ebfb042).

Left open: a package run without namespaces can reach the helper and ask
for a start without its restrictions (`WARPINE_GUEST_READ_ONLY` …), which
the helper cannot tell from a relay outside packages.

## Addendum 2026-12-17: hardened after the full review

- **Who is served.** This record said a package's binds leave the services directory out.
  They do, but a process may hold a way in through what it inherits, and the helper did not look at who asked.
  It now compares the mount namespace of the process at the other end with its own (as the bus's broker does) and closes the connection when they differ, or when the process has ended or cannot be looked at.
  `SO_PEERPIDFD` (Linux 6.5) makes sure the process looked at is the one that connected.
- **Letting go.** A program that ends while children of its own still run only closes its connection:
  the helper then ends 5 seconds after nothing is held or running.
  Before, CMD.EXE's end after `START X.WAP` ended the helper between the relay's start and its request, and the package ran without namespaces.
  A program without children still waits for the helper to clean up.
- **How a package shows itself** comes from the relay:
  `WARPINE_HEADLESS`, `WARPINE_DESKTOP` and the session's title are passed on, where the package got those of the program that happened to start the helper.
  The test aids naming host files (`WARPINE_GUI_SCRIPT`, the host picture dump) are removed from the helper's environment.
- **The helper's standard error** goes to `/dev/null` unless it is a terminal: it outlives its starter, and a reader of the starter's pipe waited for it.

**Warpine's choices (unverified):** all of it; the helper is Warpine's own.

## Addendum 2026-12-17 (round nine K1): the small ends

- **Descriptors placed by the package itself.** The helper placed a relay's descriptors at their numbers in the forked child, before exec.
  One could land on the number of the pipe through which Rust's standard library learns of a failed exec, which then wrote its report into the passed descriptor and took the start for a success.
  Now the child only clears close-on-exec on them, where they sit above every target.
  The started Warpine places them first thing in its `main` (`package_starter::place_passed_fds`), from `WARPINE_PLACE_FDS=<helper PID>:raw=target,...`.
  That value is honoured only when the process's parent is that helper, so the package's own children ignore it.
  It is refused whole unless every raw descriptor is above every target, the targets are distinct and below 1024.
  A raw descriptor no longer open, or one with close-on-exec set, is skipped:
  the process ran again in place after placing them, and every descriptor Warpine opened since has the flag (code review of round nine K).
- **A connection past the limit** (64 at once, or one arriving while the helper ends) gets `N` with a reason, where it was closed without a word.
- **The relay logs every failed hand-over**: a refusal with the helper's reason, no answer, or a package path it could not resolve.
  In each case it runs the package without namespaces, as before. A missing helper stays silent, as it is the usual case where none was started.
- **The host settings and the allowed-starts file are read through a bound**:
  at most 64 KB + 1 and 1024 lines of two IDs, where they were read whole after a look at their size (or, for the allowed-starts file, with no bound at all).
  A line the bound cuts is left out, as its second ID could be another's beginning.

**Warpine's choices (unverified):** all of it.

## Addendum 2026-12-17 (round nine K2): requests from under a package run without namespaces

The helper refused peers in another mount namespace, but a package run without namespaces is in the helper's own.
It could ask for a start without its restrictions (`WARPINE_GUEST_READ_ONLY`, `WARPINE_NO_SOUND`, `WARPINE_CLIENT_NETWORK`).
The helper now looks at the requester's ancestry: its own process, then its parents (`/proc/<pid>/stat`), up to the helper or init, at most 64 steps.
At each step it checks the package records of the session's guarded directories (ADR-0172 addendum part 2), the login's and the request's thread directory's.

- **The requester is a package's own process:** refused. A relay never is one, as it hands over before it writes its record, so such a request was made from inside the package.
- **A process above it is a package's:** the request's restriction variables are dropped.
  In their place come those the requester was started with, read from its `/proc/<pid>/environ` while it still runs (checked through its pidfd).
  Those were set by the Warpine code that started it, which no guest reaches. If they cannot be read, the request is refused.
- **Deeper than 64 steps:** taken as a package's.

Left open: a package started by a confined program without a starter cannot write its record (its process is confined already). Processes under it are not known this way, and keep only what they inherited.

**Warpine's choices (unverified):** all of it.

## Addendum 2026-12-25: the input methods' launcher (round sixty-one)

The starter also starts the launcher of the input methods (ADR-0215, stage 5) for the desktop server, which is in the sandbox of the program that started it.
The request is one packet of its own, `I` and an engine's package ID or nothing, with the descriptor of the launcher's link.
No path and no variable can be given, so what it starts is the same whoever asks: the engines the user chose, or an installed one.
A request from a package's process, or one started from a package, is refused, and no more than four launchers run at once.
A program outside packages whose Warpine process was taken over could ask without being the desktop server.
It could then have learned words deleted, which `WrpClearEngineData` offers it anyway, and question an engine that knows them. That is accepted:
such a process may be the desktop server itself, which every key goes through.

The launcher holds nothing of the starter's life; it ends with its link.

## Addendum 2026-12-25: a package starts another from inside its namespaces (round sixty-four)

A package could not start another one: the other's mount folder cannot be made in the starter's namespaces, and the helper serves no process in them.
Now the package's **anchor** speaks for it, the process outside that started it and waits for it.

A program that took over its Warpine process can send anything over what it holds, so nothing from inside decides what the other package gets.

- **A link in.**
  The anchor passes the package's first process one end of a socket pair (`WARPINE_START_FD`, named with the kernel's number of the socket, by which the child knows it even when its parent has ended meanwhile, as the bus link is now).
  A process that starts another sends the anchor one end of a new pair and gives it the other. At most 256 links a package. The anchor never waits to send on one:
  its package could have filled it.
- **The request.** Warpine, started for a package file inside another package's namespaces, asks over its link for a connection to the helper.
  The anchor makes that connection, brings one end to the helper (`U`) with the restrictions the package passes on, and answers with the other.
  The helper so reads no socket a package's process ever held: one kept there could take away its time limits.
- **What stays inside.** The package's `BEGINLIBPATH` and `ENDLIBPATH` are not passed on: its folders could give the other package a DLL it lacks.
- **What is believed.** The restrictions, and whether there is a desktop server, come from the anchor.
  A request that names them, or says that the package is an input method engine, is refused:
  an engine started so would answer questions about what the user typed, and a desktop of its own would reach the host's display.
  The helper takes `U` only from a process outside every package, and only with the folders kept from the package's guest, by which the started package is known as started by it.
  So all rules for a package started by another hold: its ID the user's to allow or held to a known key, and never asked about on the way.
- **The started package** runs in namespaces of its own, with its own manifest's files.
  Of the network and the sound it gets no more than its starter has, whatever its manifest asks for, and so on down the line.
  Before, the restrictions of a package were passed on but not looked at when the other's sandbox was made.
- **A package's own ID stays inside.** Another program of the same package runs in its sandbox, as before, and the helper's start of one is refused: a file with the same ID could name more grants than the user saw.
- **Limits.**
  A package has at most 8 others running that it started, all packages together half of the helper's 64 connections, as a program outside packages that finds them taken would run its package without namespaces.
  A request has ten seconds in all, not for each of its packets.
- **A package that ends first.** The anchor waits up to two seconds for a process its package left behind to have its request brought. One that asks later starts no other package.
- **The helper still serves no process of a package itself.** What the first addendum of 2026-12-17 says holds. The package records of private sessions are looked at too now, not only the login's.

**Found on the way:** the ten seconds a request may take stayed on the connection afterwards, and killed every package started by a program after them.

Left open: asking on the desktop when a package starts an unsigned one the user has not allowed (`doc/TODOs.md`).

**Warpine's choices (unverified):** all of it.

## Addendum (2026-12-29): the anchor passes requests on

The starter's signals reach the package's anchor, which only waited for the program inside: one to end it killed both, any other was lost.
The anchor now listens as a program does and passes each on (`host_signal::pass_requests_on`), so the program runs its handlers and its exit list. `SIGKILL` and the relay's end still end both at once.
Test: `a_32_bit_program_controls_a_package`, and its WE twin.

## Addendum (2027-01-02): it starts the desktop server, the message bus and the graphics processes too

Landlock's rules are inherited, so what a confined program starts has no more than it. ADR-0111's addendum of this day takes the display and the GPU from programs, and the helper starts who needs them:

- **The desktop server** (`D`) and **the message bus** with its launcher (`B`) for the helper's own session, and **a graphics process** (`V`) with the link the program sends.
  The bus takes nothing from the program: its address lies in the services directory.
- **What is believed.** The program sends settings by name: those of the settings' table, the locale, the desktop's colours, and the display if the helper has none of its own, in its usual form.
  A variable that names a host file (a GUI script, a log, a dump) is not taken from it: the helper serves a program only when these are as the helper was started with, and says so when the program takes hold (`HOLD`).
  A switch that turns a protection off is never taken.
  The thread directory must be this session's by name and place. The log and the bus's address lie where programs write, so they are opened as regular files only, no link followed.
- **The graphics process has the environment the helper was started with,** not the program's: `DRI_PRIME` or `VK_DRIVER_FILES` count when the session's first program has them.
- **Every program of the session holds the helper now,** those that confined programs start too, so it takes 512 connections; requests of packages have 32 beside them.
