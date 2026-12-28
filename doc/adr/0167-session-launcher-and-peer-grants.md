# ADR-0167: A session launcher, and a package's grants for the services it calls

- **Status:** Accepted (2026-12-06); amended and the amendment accepted the same day (addendum below: it replaces decision 1 and adds a step before the others)
- **Date:** 2026-12-06
- **Amends:** ADR-0166 (activation moves from the caller to the broker and a launcher; the broker tells services a caller's grants), ADR-0165 (which files a package may ask the Workplace Shell to open)
- **Sources:**
  - freedesktop.org, *D-Bus Specification* (public):
    activation by the bus (`StartServiceByName`, a call held until the service owns its name), and `GetConnectionCredentials`, by which a service asks the bus about a peer instead of trusting it.
    The shape is followed; nothing of the wire format.
  - ADR-0111 (Landlock: a process's rules bind every process it starts), ADR-0124 (seccomp roles:
    a filter is inherited across `exec`), ADR-0162 (the Workplace Shell process), ADR-0165 (packages, their grants, `may_start_from`), ADR-0166 (the bus, its steps 4 and 5).

## Context

ADR-0166 left packages short of two things, both noted in `doc/TODOs.md`.

1. **Nothing starts a service for a package.** In step 5, activation is the caller's: when a call finds no owner, Warpine's host code in the calling process starts the provider. That works only outside packages:
   - a package's process is confined by Landlock and seccomp, and both bind every process it starts, so the Workplace Shell it started would be confined too, and could not do its job;
   - the package may not read other packages, so it cannot find the one that provides a name.

   The broker cannot start programs either: its seccomp role refuses `execve`.
   So today a package reaches Warpine's services, or another package's, only while they already run. There is a second, smaller gap:
   the broker is started by whichever process opens the bus first; when that is a package's process, the broker inherits the package's Landlock rules on top of its own.

2. **A service cannot see what a package may do.** The broker tells a service the caller's package ID (step 4), but nothing more.
   So the Shell keeps to the narrowest safe rule: a package opens only files in its own data folder, never an object.
   A package with `read = ["C:\\DOCS"]` cannot ask the Shell to open one of those documents, and no package can ask for its own program object or a shadow.
   The grants are in the manifest, which only Warpine's host code in the package's process has read; it already sends the package's bus policy in `Hello` before the process confines itself (ADR-0166, decision 3).

3. **The broker believes what a process says about itself.**
   A process's package and grants come from its own `Hello`; that a process kept from its folders sends a policy at all is checked only in that process (`bus_api.rs`, `wrp_bus_open`).
   This trusts Warpine's host code in the package's process. A guest that escaped KVM into it runs that host code itself:
   it is still confined by Landlock and seccomp, but it can connect to `bus.sock` again and send a `Hello` with no policy, be taken for a program outside packages, and ask the unconfined Workplace Shell to open any object or file (step 4's `OpenObject` / `OpenFile`):
   a program object, a script or a `.WAP` then runs outside the sandbox. Landlock, meant as the second wall behind KVM, is lost through the Shell.
   Grants in `Hello` (problem 2) would add another claim to forge.

All three are about what an unconfined helper may trust about a confined caller, so they are decided together.

## Decision

1. **Who a caller is comes from its process, not from its word.** The broker decides a connection's package by facts the process cannot change once confined:
   - **Registration:** a package's process opens its bus link before it confines itself (decision 2), and its `Hello` carries its policy then.
     The broker records that process (its host PID and start time from `/proc/<pid>/stat`, so a reused PID does not match) with the policy.
     A policy is registered once per process; a second `Hello` with another policy from a registered process, or from one descended from it, is refused.
   - **Lineage:**
     for every later connection, the broker takes the peer's PID (`SO_PEERCRED`) and walks its parents (`/proc/<pid>/stat`); if the peer or an ancestor is a registered package process, the connection has that package's policy, whatever its `Hello` says.
   - **A mark that survives:** lineage breaks when a parent ends and its children are re-parented.
     So a package's process also installs, before it confines itself, one more seccomp filter that allows everything, the *package mark*:
     filters cannot be removed and every descendant inherits them, re-parented or not.
     The broker reads a peer's filter count (`Seccomp_filters` in `/proc/<pid>/status`) and compares it with that of an ordinary Warpine process outside packages (its role's filters, ADR-0124), which it learns at its start.
     A peer with the mark is never taken for a program outside packages:
     with a registered ancestor it gets that package's policy, without one a package policy with no ID and no grants (it may call only the safe services, and the Shell refuses it everything a package may be refused).
   - The client-side check in `wrp_bus_open` stays, as a first line, but the broker's is the one that counts. This closes the hole of context 3 for step 4's services as they are today, and comes first in the steps.

2. **Confined processes start nothing session-wide.**
   Before a package's process confines itself (`run_package`, while it is still an ordinary process of the user), Warpine's host code opens its bus link, starting the session's broker and launcher (decision 3) if they do not run, and keeps the link for the process's life, so the broker outlives its idle grace while the package runs.
   Then no session process is ever started from inside a sandbox: the processes a package starts find both running.

3. **A session launcher**, `warpine --bus-launcher <session dir>`:
   - **What it is:** one process per session, started together with the broker by the same unconfined starter (under `bus.lock`), ending with the broker.
     The starter makes a socket pair and gives one end to each at their start (an inherited descriptor):
     that private connection is the launcher's, so no client of `bus.sock` can pass for it.
     The starter closes its own ends at once, and the ends are close-on-exec in the broker and the launcher, so no guest program inherits one.
     A broker started without one (decision 4's fallback) has no launcher.
   - **What it does:** it starts providers, and nothing else. The broker sends it `Start { name }` on their private connection. It finds the provider itself:
     - the Workplace Shell (`C:\WARPINE\SHELL\WPSHELL.EXE`) for `org.warpine.Shell` and `org.warpine.Notifications`;
     - else the first package in `C:\WARPINE\APPS`, by file name, whose manifest's `[bus] provides` lists the name;
     - else it answers that nothing provides it.

     It never takes a path, an argument or an environment from a caller:
     a provider starts with no arguments, in the session's environment, as if opened from the Workplace Shell.
     A package started so goes through the usual checks of a start (its signature and the key kept for its ID, ADR-0165), with no starter.
   - **Limits:** one start per provider at a time, and none again within 15 s of the last unless the provider ended; at most 4 starts in the session in any 15 s, whoever asks; at most 256 packages looked at per request.
   - **Confinement:** none of its own.
     Landlock and seccomp would bind the programs it starts (the guest needs `/dev/kvm`; the Shell needs the drives), so it runs as an ordinary process of the user, like the program that started the session.
     It keeps its attack surface small instead:
     its only input is the broker's `Start` on their private connection, decoded by a strict decoder of the bus protocol's kind (fuzzed, `bus_proto`), and the manifests it reads, through the manifest parser (fuzzed, `wap_manifest`).
     Even a broker taken over could only make it start what the user installed.

4. **Activation is the broker's** (ADR-0166, decision 7, as first decided):
   - A call to a well-known name nobody owns, from a caller that may call that name (the caller's side of `may_call`:
     its `talk` and the safe services), makes the broker send `Start` to the launcher and hold the call, for at most 15 s, until a client owns the name; then it is delivered as any call, with the callee's side of the policy checked then.
   - If the launcher answers that nothing provides the name, a limit refuses the start, or 15 s pass, the caller gets "no such name", as today.
   - Step 5's caller-side activation stays only for a session whose launcher cannot run (no `C:\WARPINE`, a launcher that failed): it is the fallback, for programs outside packages.

5. **The broker knows a package's grants and tells Warpine's services:**
   - **Where they come from:**
     the registered policy (decision 1) gains the package's grants as its host code read them from the manifest before the process confined itself:
     the read and write folders (OS/2 paths), the data folder and the network grant.
     A connection gets the grants of its registered package, never those of its own `Hello`.
   - **Who may ask:**
     a new request, `QueryCaller { call }`, gives the callee of a call it is answering the caller's package ID and grants (an empty answer outside packages).
     Only for a call it was delivered and has not answered, and only to a callee outside packages (Warpine's own services):
     a package serving others learns its callers' IDs, as now, never their folders.
   - **Why not in every delivery:** grants can be long; most services need only the package ID, which deliveries keep carrying.

6. **What the Shell does for a package with them** (`OpenFile`):
   - **Which files:** one in the package's data folder or under a read or write grant, compared folder by folder on its *real* name:
     `DosQueryPathInfo(FIL_QUERYFULLNAME)` resolves `..`, and in step 2 also the host's symbolic links within the drive (the drive layer checks today only that a link stays inside the drive, so a link in a granted folder could lead to another folder of drive C).
   - **Which programs open it:**
     the program associated with the file's *extension* only (the file's `.TYPE` extended attribute, which the package could have written, is ignored for a package's request), and only when that program is itself a package (it then runs under its own manifest) or one of Warpine's own applications installed in `C:\WARPINE\APPS` (the Text Editor); otherwise the request is refused.
     The list of programs and scripts refused by extension stays, as a second check.
   - **The Shell's object calls** (`Win*Object` for packages) are left to a later ADR: they need rules of their own (who owns an object, which classes and setup keys a package may use), a larger policy than this one.

7. **Steps.**
   1. **Identity** (decision 1): the package's bus link and its registration before it confines itself, the package mark, the broker's lineage and mark checks.
      It closes the hole of context 3 for the services already built, so it comes first and alone. Tests:
      a package's process, and a process it starts, that send `Hello` without a policy still get the package's; a process re-parented after its package's process ended keeps the mark and gets no grants; an ordinary program is not marked; a reused PID does not inherit a policy.
   2. **The launcher and activation** (decisions 2–4):
      the launcher and its private connection, the broker's `Start`, held calls, the limits, step 5's code as the fallback. Tests:
      a package's call starts the Shell and another package; a client of `bus.sock` cannot send `Start` or receive one; the broker's and launcher's ends of the pair are not in a started program; a provider not started twice; the session limit.
   3. **Grants** (decisions 5–6):
      grants in the registration, `QueryCaller`, the Shell's `OpenFile` by grants, real names and extension associations to packages and Warpine's applications.
      Tests:
      a package opens a file under its read grant, not one beside it nor one reached through a host link out of the grant; a `.TYPE` attribute does not change the program; a file associated with another program is refused; a package acting as a service gets no answer to `QueryCaller`.

   Each step comes with its tests, samples and an addendum here.

## Consequences

- **What packages gain:** Warpine's services and other packages' are there when called; the Shell can open their documents within their grants.
- **What it secures:** with decision 1, a guest that escapes KVM into a package's process stays a package on the bus:
  Landlock remains a second wall, and the unconfined Shell and launcher are no way around it.
  Without it, the bus's services would be only as strong as the KVM boundary.
- **What it costs:**
  - one more session process, the launcher, and it is unconfined.
    It is the first unconfined Warpine process that serves requests from confined ones, so its inputs stay minimal (a bus name from the broker) and fuzzed, and it decides everything else itself;
  - a package can make the launcher start any installed provider whose name its `talk` lists, even one whose `allow` would refuse it the call:
    that starts an application, nothing more, and the per-provider and session limits keep it from repeating;
  - the broker reads `/proc` for its peers (their parents, start times and seccomp filter counts): its Landlock rules grant `/proc` read-only.
    the package mark needs `Seccomp_filters` in `/proc/<pid>/status` (Linux 5.9 and later). On an older kernel the broker cannot see it, so it fails closed:
    it refuses packages' registrations, and packages get no bus there (programs outside packages keep it);
  - the Shell opens fewer of a package's files than it could: only those a package or Warpine's own application opens.
- **Compatibility:** nothing changes for OS/2 programs or for programs outside packages, which also gain activation from the broker.
  The protocol changes (grants in `Hello`, `QueryCaller`; `Start` is on the launcher's own connection) need the bus protocol's version 2; the broker refuses version 1, which no release carried.
- **Not decided here:**
  - activation of `org.warpine.Settings`: the desktop server is started by PM programs, not for the bus;
  - the host's D-Bus and its portals (their own ADR);
  - a package's network or device grants in services: no service needs them yet;
  - the Shell's object calls for packages (`Win*Object` over the bus), for a later ADR.
- **Warpine's choices (unverified):** the whole design:
  identity by registration, lineage and the package mark (an allow-all seccomp filter counted in `/proc/<pid>/status`); the launcher as an unconfined session process on a private socket pair with the broker;
  a package's bus link kept open for its life; `Start`, `QueryCaller` (to callees outside packages only) and their limits (15 s, 4 starts a session in 15 s, 256 packages, one start at a time per provider);
  the Shell's rules for packages (files under the grants by real name, extension-only associations to packages and Warpine's applications).
- **Confirmed (2026-12-06):**
  the unconfined launcher, and the Shell's object calls left to a later ADR; then, after a security review the same day, identity from the process (decision 1, first step), the session-wide start limit, `QueryCaller` for Warpine's services only, the socket pair's ends closed and close-on-exec, real names for files, and associations limited to packages and Warpine's applications.
  The launcher is a host process, outside KVM and outside Warpine's sandboxes:
  what keeps it safe is that it takes nothing from callers but a bus name relayed by the broker, and decides the rest itself.
  The programs it starts run their guests under KVM and confine themselves as any Warpine process does.

## Addendum (2026-12-06): amendment (accepted) — the broker's sockets out of packages' reach, and links in place of claims

Work on step 1 found that decision 1 cannot hold as written, and found a second, more basic hole. This addendum replaces decision 1 and the steps; decisions 2–6 stand, with the changes said here.

### What was found

1. **A package can pose as the broker.** Every Warpine process, a package's included, may read and write all of `$XDG_RUNTIME_DIR` (`sandbox::policy`, ADR-0111).
   The session directory with `bus.sock` and `bus.lock` lies in it, and so does the desktop server's socket.
   A guest that escaped KVM into a package's process can close its link, let the broker stop after its idle grace, and bind its own `bus.sock`:
   Warpine's unconfined services (the Workplace Shell) then connect to it, and a false broker delivers any call with an empty package.
   The same right lets it put a false desktop server in the real one's place for the programs that start after it.
   Identifying callers does not help while the broker itself can be false.
2. **The package mark cannot be counted.** Decision 1 compared a peer's seccomp filter count with an ordinary Warpine process's.
   A container runtime adds filters of its own (CI runs in one), so the ordinary count is not known in advance; the broker could learn it only from its starter, and an escaped package can be that starter after the broker stopped, and say what it likes.
   Other marks were considered and do not hold either:
   a cgroup per package (a process may ask the user's systemd over D-Bus to move it), a session or process group of its own (it cuts the program off its terminal's input and Ctrl+C), lineage alone (a child outlives its package's process and is re-parented to init, indistinguishable from an ordinary program).

### Decision (replaces decision 1)

1. **Warpine's service sockets live where packages cannot make files.**
   A *services directory* beside the session directory, `$XDG_RUNTIME_DIR/warpine-services-<uid>` (or `-<pid>` for a private session, ADR-0163; mode 0700, checked as the session directory is), holds the bus's lock and address, the launcher's lock, and the desktop server's socket and lock.
   A package's Landlock rules no longer grant the runtime directory:
   they grant its session directory (its named pipes) and nothing in the services directory, so it can neither make, replace nor remove a file there.
   Connecting to a socket needs no Landlock right, so a package's process still reaches the desktop server's socket by its path.
   Programs outside packages, the broker, the launcher and the desktop server keep their rights there.
   Starting the desktop server or the broker needs those rights, so a package starts neither from inside its sandbox:
   `run_package` makes sure the broker runs (decision 2) and, for a PM program (its module's flags), the desktop server, before the process confines itself.

2. **The broker is reached by a secret address that packages are kept from.**
   The broker listens on an abstract Unix socket named `warpine-bus-<128 random bits>`, written in the services directory (`bus.address`), which only processes outside packages can read.
   A package's Landlock ruleset adds the abstract-socket scope (`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`, Landlock ABI 6, Linux 6.12):
   its processes cannot connect to an abstract socket bound outside their domain, so they cannot reach the broker by its address even if they learn it (`/proc/net/unix` lists abstract names).
   A false broker cannot take the address either: it is chosen at random by the starter, a process outside packages, each time a broker starts.
   The same scope keeps a package from signalling processes outside its domain (`LANDLOCK_SCOPE_SIGNAL`, also ABI 6), which `DosKillProcess` already refuses at the API level.

3. **A package's processes use links the broker made, never claims.**
   - The package's process opens its link before it confines itself (decision 2 of the ADR), with its policy and grants in `Hello`, from its host code at a moment no guest code has run. The broker binds that policy to the connection.
   - A process the package starts gets its own link from the broker:
     the parent asks over its link (`NewLink`), the broker makes a socket pair, keeps one end bound to the same package's policy, and passes the other to the parent (`SCM_RIGHTS`), which passes it to the child at its start (an inherited descriptor named in `WARPINE_BUS_FD`, as other inherited handles are).
     The child's `Hello` on that link is answered with the bound policy; what it says of itself is ignored.
   - So every connection from inside a package's sandbox was made by the broker for that package; nothing a guest that escaped KVM writes can change which package it is. `WARPINE_BUS_POLICY` goes away.
   - The broker stays while any link, a package's included, is open, so a package cannot make it stop while it holds a link; when it does stop, the next starter (outside packages) picks a new address.

4. **Kernels without Landlock ABI 6** (before Linux 6.12): the scope of 2 cannot be set, so a package's process could reach the broker if it learned the address.
   Warpine then fails closed for packages:
   `run_package` gives a package no bus (no registration, no links), says so once in its log, and the Workplace Shell answers no package; programs outside packages keep the bus.
   The release notes name the kernel version.

5. **What goes:** decision 1's registration by PID, its lineage walk and its package mark.

### Steps (replace decision 6's)

0. **The services directory** (1):
   the bus's lock and the desktop server's socket and lock move there; a package's Landlock rules lose the runtime directory and gain only its session directory; `run_package` starts the desktop server for a PM program before it confines itself.
   Tests:
   a package's process can make no file in the services directory and still reaches the desktop server; ordinary programs and the existing bus and desktop tests unchanged.
1. **Identity by links** (2–4): the abstract address and its file, the scope in a package's ruleset, `NewLink` and the inherited link, the fallback without ABI 6.
   Tests:
   a package's process cannot connect to the broker's address (with ABI 6); a child started by a package has the package's policy whatever its `Hello` says; a package's `Hello` without a policy on a fresh connection is impossible (no connection); without ABI 6 a package gets no bus.
2. **The launcher and activation** (decisions 2–4 of the ADR), as before; its lock in the services directory.
3. **Grants** (decisions 5–6 of the ADR), as before; the grants travel with the bound policy.

### Consequences of the amendment

- **What it secures:**
  a guest that escapes KVM into a package's process can neither pose as the broker or the desktop server nor make the bus take it for anything but its package; Landlock stays a second wall behind KVM for the bus and its services.
  The impersonation hole of "what was found" 1 is closed for the desktop server too.
- **What it costs:** a second session directory; packages need Linux 6.12 for the bus (older kernels:
  no bus for packages, everything else as before); a PM package's process starts the desktop server itself before it confines itself; the transport passes a descriptor at a process's start.
- **Warpine's choices (unverified):**
  the services directory and its name; the abstract address with 128 random bits and its file; links made by the broker for a package's children (`NewLink`, `WARPINE_BUS_FD`); no bus for packages without Landlock ABI 6.
- **Sources:** the Linux kernel's Landlock documentation (`Documentation/userspace-api/landlock.rst`, "Scoping":
  `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`, `LANDLOCK_SCOPE_SIGNAL`, ABI 6), `unix(7)` (abstract socket addresses, `SCM_RIGHTS`, `SO_PEERCRED`), public.

## Addendum (2026-12-06): step 0, as implemented

- **The directory:**
  `npipe::services_dir(session)` is the session directory's path with `-services` appended (`$XDG_RUNTIME_DIR/warpine-pipes-<uid>-services`, a private session's `…-<uid>-<pid>-services`); `ensure_services_dir` makes it (0700) and refuses one that is not a private directory of the user, as the session directory is; `NamedPipes::services_dir` gives it to a process.
  The stale-session sweep (`npipe_dir.rs`) never takes it for a session (its name's last part is not a number).
  The desktop server removes it when it leaves it empty, as before the session directory.
- **What moved:**
  the bus's `bus.sock` / `bus.lock` (`bus_api::open_bus_link`) and the desktop server's socket and `desktop.lock` (`desktop_link`, the server's own directory) into it.
  The desktop server's `org.warpine.Settings` link follows (it joins the bus in its own directory).
- **Reaching a socket without rights:**
  sockets are reached through `/proc/self/fd/<dir>/<name>` (`transport::short_path`); the directory is now opened with `O_PATH`, which Landlock does not check, so a package's process connects though its rules leave the directory out.
  `BusLink::open` and `DesktopLink::open` try a running server first and take the lock only to start one (`DesktopLink::open` on a lock it may not open joins without it), so a package's processes join servers that run and start none.
- **A package's rules:**
  `sandbox::policy` no longer grants `$XDG_RUNTIME_DIR` for `Program::Package`; `run_package` grants the package's session directory (its named pipes) among its drives.
  The programs a package starts stay inside its Landlock domain, so they keep that too.
- **Joined before the sandbox closes:**
  `run_package` opens the bus link (`Loader::join_bus_early`, the policy already set) when the manifest's `[bus]` names anything, and, for an LX program that imports PMWIN or PMGPI, a desktop link (`EARLY_DESKTOP`, taken by `desktop_link`), each starting its server if none runs.
  A package without `[bus]` that calls the bus finds it only while it runs.
- **Departure:** decision 1 of the amendment named `$XDG_RUNTIME_DIR/warpine-services-<uid>`; the name follows the session directory instead (`WARPINE_PIPE_DIR` and private sessions included).
- **To check on a real desktop:**
  a package's process without the rest of `$XDG_RUNTIME_DIR` (sound through PipeWire's socket, a local desktop with `WARPINE_DESKTOP=local`):
  connecting needs no rights, reading files there does (`doc/TODOs.md`).
- **Tests:**
  `a_package_makes_no_file_in_the_services_directory` (a process confined as a package binds no socket and makes no file in the services directory or elsewhere in the runtime directory, binds a pipe's socket in its session directory), `a_package_gets_its_session_directory_not_the_runtime_directory` (`sandbox`), `the_services_directory_is_beside_the_session_and_private` (`npipe`);
  `programs_talk_over_the_session_bus`'s package and the program it starts join the bus from inside their sandbox; the Workplace Shell's and the packages' tests unchanged.

## Addendum (2026-12-06): step 1, as implemented

- **The address:**
  `BusLink::open` reads `bus.address` in the services directory and connects to that abstract socket (`Conn::connect_abstract`); with none, or none answering, it takes the bus lock, picks a new address (`warpine-bus-` and 32 hex digits from `/dev/urandom`), writes it (whole:
  written aside and renamed, mode 0600) and starts `warpine --bus-server <dir> <address>`, which listens there (`Listener::bind_abstract`) and removes the file when it stops.
  `bus.sock` is gone; the protocol is version 2.
- **The scope:** `sandbox::Policy::scoped`, set for `Program::Package`, adds `Scope::AbstractUnixSocket` to the Landlock ruleset (best effort:
  left out before ABI 6). `run_package` checks the kernel's ABI (`sandbox::landlock_abi`, the `LANDLOCK_CREATE_RULESET_VERSION` query):
  from ABI 6 it opens the package's link before the sandbox closes (`Loader::join_bus_early`) for every package, `[bus]` or not, as it cannot later; before ABI 6 it drops the package's policy, so its `WrpBusOpen` fails (`ERROR_ACCESS_DENIED`, the check for a process kept from its folders).
  `WARPINE_SANDBOX=off` keeps the bus for packages, unconfined as everything then is.
- **Links:** `ClientMsg::NewLink { serial }`:
  the server makes a socket pair, the broker adopts one end with the asking client's policy (`Broker::adopt`; the adopted link's one `Hello` is welcomed without being read), and the other end goes back with `Done` as a descriptor (`SCM_RIGHTS`; `BusLink::new_link`).
  `admit_child`, in a process kept from its guest's folders (a package's tree) with a link, asks for one and passes it to the child alone (`WARPINE_BUS_FD = <fd>:<parent pid>`, close-on-exec cleared in the forked child by `pre_exec`); the child takes it (`inherit::inherited_bus_link`:
  its parent's PID, a socket) when its loader is made. `WARPINE_BUS_POLICY` is gone.
- **Found on the way:**
  the link's arrival hook held a reference to the loader's shared state; a package's link now opened before `--gdb` attaches its state (`Arc::get_mut`) made that fail, so the hook is installed at the guest's first `WrpBusOpen` (`bus_notify`).
- **Departures:** the address is not secret from packages:
  everyone's Landlock rules read `/run` (`sandbox::SYSTEM_READ`), which holds `$XDG_RUNTIME_DIR`, so a package can read `bus.address`; the scope, not the file, keeps it off the broker.
  The signal scope (decision 2) is not set:
  Warpine's session signals between its processes (`DosKillProcess`, the desktop server's shutdown) need a review first (done and set the same day:
  ADR-0169's addendum).
- **Tests:**
  `a_new_link_keeps_its_packages_policy` (a link from `new_link` has the package's policy, not what its `Hello` says; a malformed address file is refused), `a_bus_link_is_taken_only_from_the_parent` (`inherit`); `a_package_makes_no_file_in_the_services_directory` now also connects to an abstract socket:
  refused to a process confined as a package (ABI 6), allowed with the sandbox off; `programs_talk_over_the_session_bus`'s package starts `C:\TOOLS\BUS_TEST.EXE probe`, which reaches the bus only through the link its parent passed, and keeps the package's policy.

## Addendum (2026-12-06): step 2, as implemented

- **The launcher:** `warpine --bus-launcher <services dir>` (`src/bus/launcher.rs`).
  `BusLink::open`'s start (`start_broker`) makes a socket pair and starts the broker and the launcher with one end each, named in `WARPINE_BUS_LAUNCH_FD` (`<fd>:<starter's pid>`, taken only from the parent, a socket, then made close-on-exec); the starter's copies close at once.
  Both start without the variables a Warpine parent passes its child (`launcher::PROCESS_ENV`: command line, handles, shared memory, links, a package's limits).
- **The broker** (`Broker::with_launcher`) holds a call to a well-known name nobody owns when the caller's side of the policy allows it (`may_ask`:
  a package's `talk` and the safe services), answers it `DONE_STARTING` at once (an interim code:
  the caller's link stretches its wait to the hold, 15 s, and a second), sends `Start { name }` once per name until the launcher answers, and delivers the held calls when a client owns the name, the callee's side of the policy checked then.
  The launcher's `Result` other than "started", the 15 s hold passing, or the launcher's end closing (no call is held after that) answer "no such name".
  Held calls count toward a caller's 64 unanswered calls. The protocol stays version 2 (no release carried it):
  `Welcome` says whether the broker activates (`activates`), and only then does a caller outside packages leave its own activation (`bus_api`, step 5's code) unused.
- **What it starts:**
  the Shell for its services, else the first `C:\WARPINE\APPS\*.WAP` (by file name, at most 256, `launcher::provider_in`, now shared with the fallback) whose manifest `provides` the name; as `warpine <host path>` with `WARPINE_OS2ARG0` the OS/2 path and `WARPINE_PIPE_DIR` the session directory, no arguments.
  Drive C is the user's (`$XDG_DATA_HOME`), mounted by the launcher itself, the apps folder looked up at each request.
- **Limits:** a provider still running is not started again (answered "started": the broker waits for it); at most 4 starts in any 15 s window in the session (`launcher::Limits`).
- **A provider that ends** tells the broker (`LAUNCH_ENDED`, from the launcher's reaper); while calls are still held for its name, the broker asks for it again, within those limits.
  Found by CI:
  a Workplace Shell started while the one before it still quits finds its pipe taken and ends at once, and the call waited out its hold (the caller-side fallback restarts an ended provider the same way).
- **Departures:** the launcher has no lock of its own: it lives exactly as long as its pair with the broker, which the bus lock already serialises.
  It is confined by nothing of its own, but it inherits the starter's:
  a program outside packages that opens the bus after confining itself starts a launcher inside its own Landlock domain and seccomp filter, as caller-side activation did (what it starts needs that program's drives and `/dev/kvm` anyway); a package's process starts it before it confines itself (`join_bus_early`).
  `WARPINE_BUS_LAUNCHER=off` starts no launcher (the fallback, tests).
- **Tests:** `a_call_waits_for_its_provider_to_start` (`broker`:
  held, asked once, delivered on ownership, refused starts, a package's `talk`, the hold, a lost launcher), `the_launchers_limits_hold`, `providers_are_found_by_name`, `nothing_is_started_for_a_name_nobody_provides` (`launcher`), the launcher's messages in `messages_round_trip_and_junk_is_refused` and the fuzz target `bus_proto`; `programs_talk_over_the_session_bus`:
  `bus_test activate` through the launcher and again with `WARPINE_BUS_LAUNCHER=off`, and `bus_test pkgcall`, a package whose call starts the provider (a package allowing it) through the broker, which no package's process could before.
  Added 2026-12-07: `bus_test relaunch`, against `LATE.WAP` whose provider ends at its first start (it leaves a file in its data folder) and serves at the second:
  the waiting call is answered, so `LAUNCH_ENDED`'s new start is tested end to end.

## Addendum (2026-12-07): step 3, as implemented

- **Grants in the registration:** `Policy` gains `grants` (`proto::Grants`:
  the manifest's `read` and `write` folders as OS/2 paths, at most 256 of 260 bytes each), set by `run_package` with the rest of the policy before the sandbox closes; a link made for a child (`NewLink`) keeps them as it keeps the policy.
  The data folder follows from the ID, and the network grant is not sent: no service needs it yet.
- **`QueryCaller { serial, call }`:**
  answered with `Caller { serial, package, grants }` only to a client outside packages that was delivered call `call` and has not answered it; `DONE_DENIED` to a package, `DONE_INVALID` for any other call.
  A caller outside packages gives an empty package and no grants.
- **The guest's side, a departure:** decision 5 had the broker give a service the grants and the service compare them.
  A guest program cannot see the host's links, which decision 6 asks to follow, so the comparison is made by Warpine's host code in the service's process:
  `WrpBusQueryCallerAccess(HBUS, ULONG ulCall, PCSZ pszPath, PULONG pflAccess)` (WARPINE.28) asks the broker, then answers `WRPBUS_ACCESS_READ` / `_WRITE` for the path (`vfs_package::package_access`):
  the file and every folder resolved through the drives and then `canonicalize`d on the host, the file inside the data folder (both), a `write` grant (both) or a `read` grant (read); nothing else of `C:\WARPINE`; `C:\OS2` and `CONFIG.SYS` only read (the drives keep them from a package); 0 for a file that does not exist.
  A program outside packages calling for a package's call learns its folders only as this answer, never as a list.
- **The Shell's `OpenFile` for a package:**
  its full name (`DosQueryPathInfo`), no program or script by extension, `WRPBUS_ACCESS_READ` from the call above, then the program associated with the file's *name* alone (`wrp_wps_program_by_name`, the `ASSOCFILTER` search of `wpQueryAssociatedProgram`, the file's `.TYPE` ignored), allowed only when its executable is in `C:\WARPINE\APPS` (a package there runs under its own manifest;
  Warpine's applications are installed there), started with the file (`wrp_wps_start_with_file`, as a drop).
  Both helpers are exported from `WPSCLS.DLL` for `WPSHELL` (Warpine's own names).
  Refusals answer `org.warpine.Shell.Denied` with the reason, and the Shell's log names it.
- **Departures:**
  "the program associated with the file's extension" is read as its name filters (`*.EXT`, the form packages' `[file-types]` take), so a user's own filter such as `README*` counts too; "Warpine's own applications" are any program in `C:\WARPINE\APPS`, which only the user (or `make -C apps install`) fills, as a package can write nothing in `C:\WARPINE` but its data folder.
- **Tests:** `a_service_asks_who_called_it` (`broker`:
  the caller's package and grants for an unanswered call, refused for another's, an answered or unknown call, a package serving others, a caller outside packages), `a_package_may_open_only_within_its_grants` (`vfs_package`:
  data folder, write and read grants, another package's data under a `C:` grant, `C:\OS2` read only, a missing file, beside the grant, `..`, a host link out of it), `messages_round_trip_and_junk_is_refused` (the new messages, a grant too long); `workplace_shell_process_carries_out_object_calls`:
  the test's package, with `read = ["C:\\DOCS"]`, opens a file of its type in its data folder and in `C:\DOCS` (its program, started by the Shell with each, notes them), and is refused one in `C:\OTHER`, one through a host link `C:\DOCS\LINK` to `C:\OTHER`, and a file no program in `C:\WARPINE\APPS` opens.
  Not tested end to end:
  a `.TYPE` attribute set on a granted file (the Shell no longer reads it for a package, by construction), and a file whose associated program lies outside `C:\WARPINE\APPS` (the sample installs none).

## Addendum (2026-12-07): a session directory elsewhere

The amendment's services directory sits beside the session directory, and Landlock granted processes outside packages `$XDG_RUNTIME_DIR` only:
with `WARPINE_PIPE_DIR` naming a directory elsewhere, a confined program could neither read the bus's `bus.address` nor start a broker there, and the broker and the desktop server could not use their own directory.
A program outside packages (and CMD.EXE) whose session directory lies outside the runtime directory now makes it and its services directory before it confines itself and is granted both by name (`session_dirs` in `main.rs`;
under the runtime directory nothing is made early, so a session leaves nothing behind); the broker and the desktop server are granted the services directory they are started with.
A package's process still gets its session directory alone. Test:
`the_bus_works_with_a_session_directory_elsewhere` (`bus_test`, 17 checks, with the session in a directory outside the runtime directory; 1 of 17 passed before).

## Addendum (2026-12-07): a choice of program for a package's file

Step 3's `OpenFile` opens a package's file with the program its name is associated with, as opening it in a folder does; on OS/2 a file's pop-up menu also offers "Open as", every program associated with it.
A package may now choose among them too:

- **`QueryOpeners(in string path)` → `sequence<string>`**:
  the object IDs of the program objects that may open the file, in the order the associations are found (`wrp_wps_programs_by_name`, by name filters, `.TYPE` ignored, at most 16, exported from `WPSCLS.DLL`), only those with an ID.
  For a package the same checks as `OpenFile` (`package_may_open`:
  no program or script, a file its grants or data folder hold, asked of the bus) and only programs in `C:\WARPINE\APPS` (`program_for_packages`); for a program outside packages every associated program.
- **`OpenFileWith(in string path, in string program)` → `boolean`**: opens the file with `program` when it is among the file's openers for that caller, else `Denied`.
- **Found on the way:** `OpenFile` took the first program associated with the file and refused it when that one was outside `C:\WARPINE\APPS`, though a later one was inside; it now takes the first of the caller's openers.
- **Not done:** asking the user, in a dialog listing them, which program opens the file; the package chooses itself, among programs the user installed (done: the addendum of 2026-12-16 below).
- **Tests:** `wps_shell_test buspkg` (5 more checks) against a second package `org.warpine.tests.shell2` opening `.SHTEST` too:
  both listed for `C:\DOCS\D.SHTEST`, the file opened with the second (whose program notes `OPENED.D.SHTEST` in its own data folder), refused with an object that does not open it, and no openers of a file outside its grants.
  Warpine's choices (unverified): the two methods, IDs as names, the order, programs without an ID left out.

## Addendum (2026-12-16): the user's choice of program (round seven S3)

The last addendum's open item: the user, not the package, choosing which program opens a package's file, as a file's "Open as" offers on OS/2.

- **`ChooseOpener(in string path)` → `boolean`** on `org.warpine.Shell`:
  the same checks as `QueryOpeners` (for a package `package_may_open`, and only programs in `C:\WARPINE\APPS`), made while the call is served (the caller's grants are asked of the bus then);
  then the Shell shows a window of its own, "Open with (`<package ID>`)" (the caller named, so one package cannot pass for another;
  "Open with" for a program outside packages), listing the openers by title, the first selected, with Open and Cancel.
  TRUE when it is shown; `Denied` for a file the caller may not open or when 4 choosers are open; FALSE when no program may open the file.
  The caller is not told what the user chose or whether they cancelled: the choice is the user's, and what it starts is the chosen program's business.
- **The choice:**
  Open, or Enter in the list (`LN_ENTER`), starts the selected program with the file (`wrp_wps_start_with_file`), its object found again by the ID kept with the window and, for a package, checked again to be a program in `C:\WARPINE\APPS`; Cancel or the system menu's Close shows nothing.
  The window is modeless, so the Shell's thread serves the bus and its pipe meanwhile (a modal dialog would serve bus calls inside its loop, where the call being answered is the Shell's global state).
- **Tests:** `workplace_shell_process_carries_out_object_calls` runs a shell under a GUI script and `wps_shell_test buschoose` as the test's package (3 checks):
  its file of its type in `C:\DOCS` gets a window listing both packages' programs, the script's Down and Enter pick the second listed, which the Shell's log names and which notes the file in its own data folder (the test fails without the Down), and a file outside its grants is refused.
  Warpine's choices (unverified): the method, its answer, the window and its caption, the limit of 4, Enter as Open, the caller not told.

