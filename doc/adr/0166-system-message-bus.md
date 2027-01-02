# ADR-0166: A system message bus on SOM

- **Status:** Accepted (2026-12-06; steps 1 and 2 implemented the same day, addendum below)
- **Date:** 2026-12-06
- **Amends:** ADR-0165 (a package's manifest gains a `[bus]` table, in a new format)
- **Sources:**
  - IBM's *SOM Programming Guide* and *Reference* (Warp 4 Toolkit, `doc/references/`, cited only): IDL interfaces, `oneway` operations, TypeCodes; ADR-0122 (`somidl`), ADR-0128 (TypeCodes), ADR-0145 (the Interface Repository).
  - OMG, *The Common Object Request Broker: Architecture and Specification*, revision 2.x, chapter "General Inter-ORB Protocol", section "Common Data Representation" (CDR): the byte encoding of IDL types, public.
  - freedesktop.org, *D-Bus Specification* (public): the shape this bus follows (a broker per session, well-known names, method calls with replies, signals, activation, a policy per peer). Its wire format is not used.
  - ADR-0052 (the desktop server: a session process started on demand), ADR-0111 / ADR-0124 (confinement roles), ADR-0162 (the Workplace Shell process and its pipe), ADR-0163 (one session per login), ADR-0165 (packages and their grants).

## Context

Warpine's programs talk to one another in OS/2's ways: window messages, DDE, named pipes, shared memory and queues. These are untyped, and none says who the other end is:

- a window message reaches any window whose handle a program finds;
- a named pipe is open to any program that knows its name.

Since the code review of 2026-12-06, a `.WAP` package's processes are kept from almost all of them:
- they send no window messages to other programs but DDE's;
- they make no drags to other programs;
- they cannot reach Warpine's own pipes (`\PIPE\WARPINE\*`).

So a package has no safe way to:
- ask the Workplace Shell to open a file in the program for its type;
- be told that the session's settings changed;
- show a notification;
- offer a service to another package that wants it.

The TODO "A system message bus on SOM" asks for this: notifications, settings changes and "open this file with…" requests as SOM objects between processes, like D-Bus.

OS/2 had no such bus, and DSOM (distributed SOM) has no public specification Warpine could follow beyond its name. So this is Warpine's own design. It is built from what Warpine already has:
- SOM classes and IDL (ADR-0122);
- TypeCodes (ADR-0128) and the Interface Repository (ADR-0145) to describe what travels;
- the session directory and its processes started on demand (ADR-0052, 0162, 0163).

## Decision

1. **One broker per session, a host process.**
   - **How it starts:** `warpine --bus-server <session dir>`, on demand by the first process that opens the bus, as the desktop server is (ADR-0052).
     It listens on a Unix socket `bus` in the session directory and ends some time after its last client leaves.
   - **Its own confinement role,** `Role::BusServer`: no display, no audio, no drives, no network (ADR-0111, 0124).
   - **Why not the desktop server:** programs without windows (VIO and command-line programs, services) use the bus too, and the desktop server should not grow a second job.
   - **Why not the Workplace Shell:** it is a guest program a package must not reach; it becomes one client of the bus among others.

2. **What travels.** Messages follow D-Bus's model; the names and the encoding are Warpine's own.
   - **Bus names** are reverse-DNS names, as package IDs are: `org.warpine.Shell`, `org.example.viewer`. A client also has a unique name the broker gives it, `:<n>`.
   - **Object paths:** `/`-separated, such as `/org/warpine/Settings`.
   - **Interfaces** are IDL interfaces, compiled by `somidl` into the Interface Repository.
   - **Members** are an interface's operations and attributes.
   - **Kinds of message:** a method call, its reply or error, and a signal (an IDL `oneway` operation, sent to every subscriber).
   - **Encoding:** arguments are encoded in CORBA's CDR, little-endian, each message with the TypeCode of its arguments.
     The broker checks that the arguments match the TypeCode before it forwards them, so a receiver never decodes a malformed message.
   - **Limits:** at most 64 KB per message, 256 messages queued per client, and 64 names per client. A method call that gets no reply in 5 s fails, as ADR-0162's calls do.

3. **Who a client is.** The broker decides that, never the client.
   - It takes the peer's host process ID from `SO_PEERCRED` when the socket connects.
   - It takes the package ID from a handshake that Warpine's host code makes before the process confines itself, as `DesktopLink::confine` does today.
   - The broker gives the package's processes the policy their manifest grants (decision 4), and every process they start inherits it.
   - Like the desktop link's confinement, this trusts Warpine's host code in the process, which a guest cannot change short of escaping KVM.
     A host process that escapes its guest could lie in the handshake, so the broker also refuses a second handshake on a connection.
     Landlock keeps the broker's socket out of reach of anything outside the session.

4. **What a package may do on the bus.**
   - Manifest format `"2"` adds a `[bus]` table (format 1 refuses unknown tables, so the new table needs a new format; ADR-0165's whitelist per format):
     ```toml
     [bus]
     own   = ["org.example.viewer"]          # names it may own: its ID and names under it
     talk  = ["org.warpine.Shell", "org.warpine.Settings", "org.example.editor"]
     allow = ["org.example.*"]               # who may call the names it owns
     ```
   - **Without `[bus]`:**
     - a package may own names under its own ID;
     - it may call and subscribe to the system services listed as safe for every package (decision 6);
     - it may call nothing else, and only Warpine's own programs and unconfined programs may call it.
   - **Both ends consent:** a call between two packages needs the caller's `talk` to name the callee and the callee's `allow` to name the caller.
   - **Programs outside packages** may own any name not owned already. The names `org.warpine.*` are kept for Warpine's own services.

5. **The calls.**
   - **In `WARPINE.DLL`** (new ordinals, `os2/warpine.h`):
     - `WrpBusOpen` and `WrpBusClose`;
     - `WrpBusRequestName` and `WrpBusReleaseName`;
     - `WrpBusCall` (synchronous, with a timeout) and `WrpBusCallAsync`;
     - `WrpBusReply`, `WrpBusEmit`, `WrpBusSubscribe` and `WrpBusUnsubscribe`;
     - `WrpBusReceive` (a message at a time, blocking or not).
   - **Delivery:**
     a PM program can have its incoming messages posted to a window as `WM_WRPBUS`, a message number of Warpine's own, which it answers with `WrpBusReceive`.
     A program without windows reads them with `WrpBusReceive` on a thread of its own.
   - **Arguments** are built with the SOM `any` and TypeCode calls the SDK has already. A C program needs no SOM classes.

6. **On SOM.**
   - **Proxies:** `somidl` gets an emitter, `-s bus`.
     For each interface it writes a proxy class, whose methods turn a call into `WrpBusCall` and its reply into the method's result.
     For a service it writes a skeleton, which receives a call and dispatches it to a SOM object.
   - **In use:** a C or C++ program then calls another process's object through its SOM bindings. The Workplace Shell's own objects can be offered this way.
   - **Warpine's first services**, each an IDL interface in the SDK:
     - `org.warpine.Settings`: signals when the session's colours, country or fonts change;
     - `org.warpine.Shell`: open a file with the program for its type, open an object, and `Win*Object` requests for packages, in place of the pipe they are kept from, with the Shell checking the caller's grants;
     - `org.warpine.Notifications`: show a notification, on the desktop now and through the host's portal later.
   - **Safe for every package:** `org.warpine.Settings` and `org.warpine.Notifications`, and the Shell's open-a-file request limited to the files the package can read.

7. **Starting a service on demand (activation).**
   - A package can name the bus names it provides: `[bus] provides = ["org.example.viewer"]`.
   - When a call names a provided name no client owns, the broker starts the package, as `WinOpenObject` starts the Shell (ADR-0162 addendum). It holds the call until the package owns the name, for at most 15 s.
   - The broker finds such packages among those `WPSHELL` already lists in `C:\WARPINE\APPS`.

8. **DDE, pipes and window messages stay** for OS/2 programs. The bus is the way for new programs, and the only typed way for packages.

9. **Steps.**
   1. The broker, its protocol and the C calls, with a sample `samples/bus_test` (ok/FAIL lines: two programs, a call and a reply, a signal to two subscribers, names refused, the timeout).
   2. Packages' policy (manifest format 2, the `[bus]` table, the handshake), with a package sample.
   3. `somidl -s bus` proxies and skeletons.
   4. The services `org.warpine.Settings`, `org.warpine.Notifications` and `org.warpine.Shell`.
   5. Activation.

   Each step comes with its tests, a sample and an addendum here.

## Consequences

- **What packages gain:** a channel to the Shell, the settings and each other that is checked at both ends. The confinement can keep closing the old ways without leaving packages stranded.
- **Cost:** a new host process per session and a new confinement role. The CDR encoder and decoder and the broker's checks are parsers of untrusted input, so each gets a fuzz target (ADR-0112).
- **Compatibility:** nothing changes for OS/2 programs. A program built with Warpine's SDK can use the bus; on a real OS/2 it would not load, as with any `WARPINE.DLL` call.
- **Not decided here:**
  - whether the bus crosses sessions or users (it does not now);
  - a bridge to the host's D-Bus (the XDG desktop portals, TODO "Host drag and drop and portals"), which would be its own ADR;
  - DSOM's API, which stays blocked without a public specification.
- **Warpine's choices (unverified):**
  - the whole design: the names, the broker, the CDR subset;
  - the limits (64 KB, 256 messages, 64 names, 5 s, 15 s; of what waits for a client 8 MB, for a package's 1 MB; 32 services starting at once, 4 for a package);
  - `WM_WRPBUS`;
  - the `[bus]` keys and their defaults;
  - the services and which are safe for every package.
- **Confirmed (2026-12-06):** the broker as a process of its own; the package defaults of decision 4.

## Addendum (2026-12-06): steps 1 and 2, as implemented

- **The broker** (`src/bus/server.rs`):
  `warpine --bus-server <session dir>` listens on `bus.sock` (`SOCK_SEQPACKET`, mode 0600, peers of the same user, as the desktop's socket, ADR-0052), confined by Landlock as the desktop server is, by the seccomp role `BusServer` (no `execve`, no KVM) and by the network filter `none`.
  A client holds `bus.lock` while it connects or starts the broker; the broker stops 10 s after its last client left, under that lock, removing its socket.
  One thread reads each client, one writes to it from a queue of 256 packets (a client that lets it fill is dropped), and the main thread owns the rules (`src/bus/broker.rs`, without sockets).
- **The protocol** (`src/bus/proto.rs`): one tagged message per packet, strictly decoded (names at most 255 bytes, no control characters, nothing left over).
  The first message is `Hello` with the protocol's version and, for a package's process, its policy; the broker answers `Welcome` with the client's unique name (`:<n>`).
  Requests are answered with `Done` and a code; a call is delivered with an id of the broker's and its reply or error goes back under the caller's serial.
  A callee that leaves answers its open calls with `org.warpine.Error.NoReply`; a call unanswered for 30 s is forgotten; a client waits at most 64 calls at once.
- **Values** (`src/bus/types.rs`):
  a signature in Warpine's own compact form (a tag per kind) and a CDR body, little-endian, aligned from the body's start; the broker checks every body against its signature (`check`:
  strings NUL-terminated and within their bound, sequences within their bound and the body, booleans 0 or 1, enums within their members).
  Nesting at most 32, 1,024 members, 64 KB a body.
  The guest's side (`loader/bus_api.rs`) builds the type from the kernel's TypeCode records (ADR-0128), never from the guest's block, reads the value by the i386 C layout and decodes received values into `SOMMalloc` blocks with a new TypeCode (`WrpBusFreeAny` frees them).
  Text travels as UTF-8, from and to each side's process codepage.
- **The calls** (WARPINE.15–27, `os2/warpine.h`):
  `WrpBusOpen`, `WrpBusClose`, `WrpBusRequestName`, `WrpBusReleaseName`, `WrpBusSubscribe`, `WrpBusUnsubscribe`, `WrpBusCall` (0:
  5 s, at most 60 s), `WrpBusEmit`, `WrpBusReceive` (`WRPBUSMSG`:
  kind, call id, sender, path, interface, member), `WrpBusReply`, `WrpBusReplyError`, `WrpBusSetWindow` (`WM_WRPBUS`, 0x0FB0, `mp1` the handle) and `WrpBusFreeAny`.
  One link per process. Waits look every 100 ms whether the thread was killed or the process ends (`ERROR_INTERRUPT`). The errors are OS/2's:
  `ERROR_DUP_NAME` and `ERROR_GEN_FAILURE` were added to the SDK's `os2/errors.h`.
- **Policy** (decision 4, `Broker::may_own` / `may_call` / `may_hear`):
  a package's process owns names under its ID (and its `own`), never `org.warpine.*`; calls what its `talk` lists and Warpine's safe services, never a unique name; is called by programs outside packages and the packages its `allow` names (its own package's processes too).
  It hears a signal only from a client owning a name it may call, as if it called it.
  Programs outside packages own any free name, `org.warpine.*` included (Warpine's services will run as such programs), and call anyone.
  `run_package` sets the policy from the manifest; every process it starts gets it in `WARPINE_BUS_POLICY` (`package|own,…|talk,…|allow,…`), and a process kept from its guest's folders without one is refused the bus.
- **The manifest** (format `"2"`, `src/wap/manifest.rs`):
  `[bus]` with `own`, `talk`, `allow` and `provides`, at most 64 names each; `own` and `provides` under the package's ID; `talk` and `allow` names or `prefix.*` patterns.
  `wap new` still writes format `"1"`, the oldest that holds its template, with `[bus]` as a comment that names format `"2"`.
- **Departures from the decision:** the broker's idle time is 10 s; `provides` is read but nothing uses it yet (step 5, below).
- **Tests:**
  `bus::types`, `bus::proto`, `bus::broker` (calls, signals, policy, limits) and `bus::client` (two links through a running broker); `loader::bus_api` (a struct with a string and a sequence through CDR and back); `bus_grants_read_in_format_2`, `a_bus_policy_passes_to_children`; the fuzz target `bus_proto`; `samples/bus_test` with `programs_talk_over_the_session_bus` (GCC and clang:
  a service started by the program, a call with a long and with a struct, an error by name, a timeout, a signal, the broker stopping by itself; then the program in a format-2 package, kept to its policy, and a program it starts outside the package keeping it too).
- **Next:** step 4 (Warpine's services), step 5 (activation); step 3 below.

## Addendum (2026-12-06): step 3, `somidl -s bus`

- **What it writes:** `<stem>_bus.h`, inline C over the usage bindings (`<stem>.h`), for each interface of the main file (`src/somidl/emit_c/bus.rs`):
  - `<Class>_BUS_INTERFACE`, the bus name: the scoped name with `.` for `::`, or the class modifier `businterface`; it needs two or more dot-separated names;
  - per operation, the struct of its `in` arguments (`<Class>_<op>_BusArgs`) and their TypeCode (`<Class>_<op>_BusArgsTC`: a struct named after the operation, one member per argument); an operation without arguments sends none;
  - **proxies,** `<Class>_BusCall_<op>( hbus, destination, path, timeout, arguments…, &result )`:
    the reply must have the operation's result type (`TypeCode_equal`), else `ERROR_INVALID_DATA`; the result is handed to the caller, whose are its strings and sequences (CORBA's C mapping, freed with `SOMFree`);
  - **signals:** a `oneway` operation gets `<Class>_BusEmit_<op>( hbus, path, arguments… )` in place of a proxy, and the interface `<Class>_BusSubscribe( hbus, sender )`;
  - **the skeleton,** `<Class>_BusDispatch( hbus, &msg, &args, object )`:
    for a message of the interface, it checks the arguments' TypeCode, calls the method on the SOM object, and answers a call with its result, or an error:
    an exception's id with `.` for `::` (`org::warpine::Shell::Denied` is `org.warpine.Shell.Denied`; `org.warpine.Error.Exception` when the id makes no bus name; text:
    the id; changed with step 4), `.InvalidArgs`, `.UnknownMethod`, `.NoMemory`; a signal runs the `oneway` method.
    It frees the arguments and the method's result (boxed in a `SOMMalloc` block for `WrpBusFreeAny`).
- **What travels:**
  the bus's types (integers, `float`, `double`, `char`, `boolean`, `octet`, strings, sequences, structs, enums, typedefs of them) and `in` parameters.
  An operation with `out` / `inout` parameters, `any`, objects, unions or arrays is refused unless marked `nobus`.
- **Departures from the decision:** the proxies are C functions, not a proxy class:
  a SOM class that forwards its methods would need a class built at run time per interface, for little gain over typed functions; the skeleton dispatches to any SOM object of the interface (or a subclass).
  C++ bindings (`xh`) are not written for the bus yet.
- **Fixed on the way:** SOM's C bindings number an enum's values from 1, CDR from 0; `WrpBusCall` sent the C value unchanged, so `bus_api` now converts both ways.
- **Tests:**
  `bus_bindings_carry_an_interface`, `bus_bindings_refuse_what_cannot_travel` (somidl), `enums_count_from_one_in_c` (`loader::bus_api`), `samples/som_bus_test` with `som_interfaces_cross_the_bus_through_somidl_bindings` (GCC and clang:
  a service object in a second process; a long, a struct with a string and a sequence, a struct result, an enum; an exception; a `nobus` method; arguments of another type; a signal into an object of the caller's).

## Addendum (2026-12-06): step 4, Warpine's services

- **The interfaces** are in `sdk/include/wrpsvc.idl` (module `org::warpine`), so callers use the proxies `somidl -s bus` writes; each service owns its interface's name and serves the object `/org/warpine/<Name>`.
- **`org.warpine.Settings`** is the desktop server's, which holds the session's settings (ADR-0154): `oneway ColorsChanged()` after `WinSetSysColors`.
  The desktop server joins the bus at the first change while a broker runs (`BusLink::join` connects without starting one:
  its seccomp role refuses `exec`, and without a broker nobody listens).
- **`org.warpine.Notifications`** and **`org.warpine.Shell`** are `WPSHELL`'s, served through the generated skeleton:
  - `Notify(title, text)`: a small titled window at the desktop's bottom right for 8 s, at most 8 at once; a package's notification has its ID in the title, so it cannot pass for Warpine's or another program's;
  - `OpenObject(id)` and `OpenFile(path)` open the default view; for a package, `OpenObject` is refused (an object can be a program, which the unconfined Shell would start), and `OpenFile` only opens files in the package's own data folder (the full name, `..` resolved) that are not programs or scripts by their extension, else `org::warpine::Shell::Denied`.
- **Who called:** the broker now puts the sender's package ID in every call and signal it delivers (`WRPBUSMSG.szPackage`, empty outside packages), as it knows it from the handshake; a service decides by it, never by what the caller says.
- **Exceptions:** a skeleton answers a SOM exception with the error its id names (`org.warpine.Shell.Denied`), so a caller can tell them apart.
- **Departures from the decision:** the Shell's `Win*Object` requests for packages are not offered:
  a package's own process carries them out (ADR-0165 step 6), and the Shell would need the package's grants to check them; files are limited to the data folder, not the package's read grants, for the same reason.
  Settings signals only colour changes:
  the country and fonts do not change while a session runs; with `WARPINE_DESKTOP=local` each program keeps colours of its own (ADR-0154), so nothing changes for the session and nothing is signalled.
  Notifications are drawn on the desktop; the host's portal is later work (TODO "Host drag and drop and portals").
- **Risks kept:** a file in the data folder opens with the program the session associates with its type; a file's `.TYPE` extended attribute could pick an interpreter's association. Recorded in `doc/TODOs.md`.
- **Tests:**
  `a_package_keeps_to_its_policy` (the callee told the caller's package); `programs_talk_over_the_session_bus` runs `bus_test settings` (a PM program hears `ColorsChanged` after `WinSetSysColors`);
  `workplace_shell_process_carries_out_object_calls` runs `wps_shell_test bus` (a notification, the desktop opened, no object, no file) and `buspkg` from the test's package (its ID in the notification, objects, a file outside its data folder, one through `..`, a script refused, a file of its own opened), and reads the shell's log.

## Addendum (2026-12-06): step 5, activation

- **Who starts a provider:** the caller's process, not the broker:
  the broker's seccomp role refuses `exec` (ADR-0124) and its Landlock rules would bind what it started.
  When `WrpBusCall` from a program outside packages gets "no such name" for a well-known name, Warpine's host code in that process (`bus_api.rs`, `bus_provider` / `bus_activate`) finds the provider and starts it as a session process, as `WinOpenObject` starts the Shell (ADR-0162 addendum), then calls again every 100 ms until the name is owned, for at most 15 s.
- **Providers:**
  the Workplace Shell (`C:\WARPINE\SHELL\WPSHELL.EXE`) for `org.warpine.Shell` and `org.warpine.Notifications`; else the first package in `C:\WARPINE\APPS` by file name (at most 256 looked at) whose manifest's `[bus] provides` lists the name; the package is started by its `.WAP`, under the rules of any start (its signature and key, ADR-0165).
  `org.warpine.Settings` is the desktop server's and never started for a call. A provider this process started is not started again while it runs.
- **Departures from the decision:**
  the broker does not start providers, and the list of packages is read from `C:\WARPINE\APPS` by the caller, not taken from `WPSHELL`.
  A package's own calls start nothing:
  its confinement would keep what it started confined (an unconfined Shell cannot come from it) and keeps other packages unread.
  A package therefore reaches Warpine's services and other packages' only while they run; activation for packages needs an unconfined launcher, an own design left open (`doc/TODOs.md`).
- **Tests:**
  `providers_are_the_shell_or_a_package` (`loader::bus_api`); `programs_talk_over_the_session_bus` runs `bus_test activate` against a package in `C:\WARPINE\APPS` that provides `org.example.calc` (the call started it and was answered; a name nothing provides not found); `workplace_shell_process_carries_out_object_calls` runs `wps_shell_test bus` with no shell running (a bus call started it).

## Addendum: C++ bindings (2026-12-07)

`somidl -s xbus` writes `<stem>_bus.xh`: the same proxies, signal senders and skeleton as `-s bus`, over the C++ usage bindings (`<stem>.xh`).
The skeleton calls the object's member functions (`somSelf->Twice( &ev, in->n )`; without `ev` for an OIDL class), and a class `<Class>_BusProxy( hbus, destination, path, timeout = 0 )` has a member per call (not per signal), each the `_BusCall_` function without its first four arguments.
`samples/som_bus_test` builds `som_bus_cxx.exe` from `calcxx.cpp` and `mainxx.cpp` with `$(OS2_CXX)`, and `som_interfaces_cross_the_bus_through_somidl_bindings` runs it from GCC and clang.
Writing it showed `os2/warpine.h`, `os2/uconv.h`, `os2/pmctl.h`, `errno.h` and `assert.h` declaring their calls without C linkage for C++; they have it now.
Warpine's choices (unverified): the emitter's name, the header's name, the proxy class and its members.

## Addendum (2026-12-08): bounded checks and calls, Warpine's interfaces (code review)

- **Checking a body.** `types::check` refuses a non-empty sequence of elements that take no bytes (`void`, structs of such members:
  `takes_no_bytes`) and visits at most 8 × `MAX_BODY` values per body (`MAX_CHECK_STEPS`), so `seq<seq<struct{}>>` and wide structs of empty members are refused at once; a program's own `WrpBus*` calls (`bus_put`, `bus_free_value`) use the same budget.
- **The event queue** is a `sync_channel` of `MAX_EVENTS` (4096): a flooding client's reader waits instead of growing the broker's memory.
- **Signals on Warpine's interfaces.** A package's process may not emit on an interface under `org.warpine` (`Broker::may_emit`); such a signal reaches nobody. Programs outside packages are unchanged.
- **Calls.** `proto::MAX_CALL_WAIT` (60 s) is the one bound: `WrpBusCall`'s longest timeout, and the broker keeps an unanswered call for it + 10 s (`CALL_LIFETIME`, was 30 s), so a late reply is no longer dropped.
- **Tests:** `bus::types` `large_bodies_of_empty_or_wide_values_are_refused_quickly`, `bus_api` `values_of_empty_elements_are_refused_quickly`, `bus::broker` `a_package_keeps_to_its_policy`, `hello_comes_first_and_limits_hold`.
