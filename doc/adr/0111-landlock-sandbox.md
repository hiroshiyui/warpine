# ADR-0111: Every Warpine process confines itself with Landlock; crash dumps go to the state directory

- **Status:** Accepted; adds a second layer to ADR-0066 (guests never reach host paths outside their drives)
- **Date:** 2026-11-21
- **Sources:**
  - The Linux kernel's Landlock documentation (`Documentation/userspace-api/landlock.rst`): rulesets, `path_beneath` rules, the access rights per ABI version, inheritance across `fork` and `execve`, best-effort use on older kernels.
  - The `landlock` crate (0.4.7, MIT OR Apache-2.0), the kernel developers' Rust binding.
  - The XDG Base Directory Specification: `XDG_STATE_HOME` (`~/.local/state`) for state such as logs.

## Context

Warpine keeps guests inside their drives in its own code: the VFS resolves every OS/2 path below a drive's root and refuses the rest (ADR-0066).
If a guest ever found a way to run code in Warpine's own process, through a bug in Warpine or in a library it uses, nothing else would stop it reading the user's files:
Warpine runs with the user's full rights.

The "Security Facilities" TODOs proposed confining the process. The user chose Landlock, on by default with a variable to turn it off, and crash dumps in `$XDG_STATE_HOME/warpine`.

## Decision

1. **`src/sandbox.rs` builds a policy and applies it** (`landlock` crate, ABI V5, best effort). It runs before any guest code, in every role:
   - programs: LX after the loader joins the session, NE likewise;
   - CMD.EXE, headless and windowed;
   - the desktop server.

   Landlock is inherited, so the processes a confined process starts are confined too.
2. **The policy** (`sandbox::policy`):
   - **read and write** (every right of the ABI):
     - each drive's host directory, or read only for a read-only drive;
     - the runtime directory (`XDG_RUNTIME_DIR`, else the temporary directory: the session's sockets, lock files and pipe directories);
     - `/dev` (KVM, the GPU, sound; Unix permissions still apply);
     - the crash-dump directory;
     - the directory of `WARPINE_DESKTOP_LOG`, and those of a GUI script's `dump` files;
   - **read:**
     - the system's files: `/usr`, `/etc`, `/sys`, `/proc`, `/run`, `/var/lib/dbus`, `/bin`, `/sbin`;
     - the program's own directory and file (its DLLs are looked for there, ADR-0092), and the GUI script;
     - in the home directory only what the display and sound read: `.Xauthority` (or `XAUTHORITY`), `.icons`, `.local/share/icons`, `.config/pulse`;
   - **execute:** Warpine's own binary (it starts its children and the desktop server) and the library directories (the dynamic loader).
   - A rule for a single file takes only the rights that apply to files, and paths that do not exist are left out.
3. **`WARPINE_SANDBOX=off`** (also `0`, `no`) leaves a process unconfined. A kernel without Landlock, or a failure to set it up, leaves the process unconfined with a warning in the log.
4. **`warpine --sandbox-check <path>`** confines itself as a program with no drives would and says whether the path is still readable. It lets a user see that the sandbox works on their system, and lets the tests check it.
5. **Crash dumps** go to `$XDG_STATE_HOME/warpine` (else `~/.local/state/warpine`, else the current directory), not the current directory, which is often the home directory the sandbox must not write.
   The path is printed on stderr as before (`crash_dump::crash_dir`).

## Warpine's choices (unverified)

- **The display and sound paths** were checked only with SDL's dummy drivers (the test suite).
  Wayland, X11, PulseAudio, PipeWire and GPU drivers on real desktops may read further files.
  `WARPINE_SANDBOX=off` is the way out, and a missing path belongs in the policy.
- **The whole runtime directory** is writable, not only Warpine's own directories in it: the session creates several, at different times and in different processes.
- **`/dev` is writable.** Device files are guarded by their Unix permissions; Landlock's device-ioctl right is granted with it.
- **Executing the library directories** is allowed because the dynamic loader runs from them; programs under `/usr/bin` cannot be run.
- **Unix sockets:** Landlock's filesystem rights do not cover connecting to them by path, so display and sound sockets need no rule; abstract sockets and network access are not restricted.
- **The program's directory is readable,** as its DLLs live there. A program started from the home directory makes the home directory's top level readable, not what lies below it.

## Consequences

- If a guest got control of a Warpine process, the kernel would still keep it out of everything in the home directory but the drives and the few display files: `warpine --sandbox-check ~/.ssh` answers `denied`.
- **Crash dumps** are no longer in the current directory: the stderr line names the file, under `~/.local/state/warpine/`.
- **Tests** set `XDG_STATE_HOME` to their temporary directory, and every integration test runs confined.
- **New dependencies:** `landlock`, `enumflags2` and `thiserror`, all MIT or Apache-2.0, checked by `deny.toml`.
- **Tests:**
  - `sandbox.rs`: the policy's grants, read-only drives, the `off` spellings, a program without a directory;
  - `crash_dump.rs`: the crash directory;
  - `integration.rs`: `--sandbox-check` denying the home directory and allowing the system's files.

## Addendum (2026-11-25): what a real desktop asks for, and what stays out

`ci/check_desktop.sh` ran on a desktop session (Wayland, PipeWire 1.6.9 through its PulseAudio service, NVIDIA's GL driver) with `strace`.
PM and VIO windows, their sound and the desktop server worked the same confined as unconfined; the only calls refused only when confined were two kinds of `openat`:

- **The GPU driver's shader disk cache** (`~/.cache/nvidia/GLCache/…`; Mesa keeps its own under `~/.cache/mesa_shader_cache`).
  The driver loads compiled shaders from it into every GL program the user runs, so a writable cache would let an escaped guest reach those programs.
  It stays out of reach.
  To stop the drivers trying, a confined process runs with their switches off, `__GL_SHADER_DISK_CACHE=0` and `MESA_SHADER_CACHE_DISABLE=true`:
  `sandbox::turn_off_shader_caches`, first in `main`, runs the process again with the switches added when they are missing (the environment cannot be changed in place once threads may read it, and `std::env::set_var` is forbidden), unless `WARPINE_SANDBOX=off` or the user set them.
  Shaders are compiled at each start instead.
- **Naming another thread** (`/proc/self/task/<tid>/comm`, written by a library for threads it starts).
  Allowing it means writing under `/proc/self/task/`, which holds more than names (each thread's `mem` among them); the threads keep their default names, which only debuggers show.

`ci/check_desktop.sh` reports these two as expected refusals rather than differences. X11, native PulseAudio and other GPU drivers are still to be checked.

## Addendum (2026-12-03): the runtime directory's sockets

The code review of 2026-12-03 named a consequence this record left unstated.

- **What is reachable.**
  Landlock does not restrict connecting to Unix sockets, and `XDG_RUNTIME_DIR` is read-write (the session directory, the display and sound sockets live there).
  So code that had already escaped into a Warpine process could connect to the user's D-Bus (`$XDG_RUNTIME_DIR/bus`) and ask the systemd user manager to start a transient unit, as `cgroup.rs` itself does.
  That would run a process outside Landlock, the seccomp filter (ADR-0124) and the session's cgroup.
- **Why it stays for now.** A guest cannot do this by itself: guests have no host sockets (ADR-0066), and the guest's own sockets are refused `AF_UNIX`. Only an escape into the host process could. Closing it means one of:
  - Landlock's socket scoping (ABI 6: abstract sockets and signals only, not path sockets);
  - narrowing the read-write rule to the session's own subdirectory, once the display and audio libraries' sockets are opened before the ruleset applies;
  - a seccomp rule refusing `connect` on `AF_UNIX` after those sockets are open.

  All three need care with SDL3's Wayland, X11 and PipeWire paths. They are recorded in `doc/TODOs.md` under Host confinement.

## Addendum (2027-01-02): a process connects only to its own sockets, and writes neither the runtime directory nor `/dev`

This closes what the addendum of 2026-12-03 left open, and changes two of this record's choices: the whole runtime directory and all of `/dev` are no longer granted.

**Sources:** the kernel's Landlock documentation, *Pathname UNIX sockets (ABI < 9)*: `LANDLOCK_ACCESS_FS_RESOLVE_UNIX` holds a process to the path sockets its rules name, and to those made inside its own domain.

**Decision:**

- **Sockets.** `Policy` has a list `connect`. Where the kernel has ABI 9, a process connects to these only:
  - a program: its session's directories, the sound sockets, and the resolver's (`/run/systemd/resolve`, `/run/nscd`, `/run/avahi-daemon`);
  - a package: its session's, as its namespaces show them, and the sound sockets with that grant;
  - the desktop server: its session's, the display's, the sound sockets and the user's D-Bus (notifications, input methods on X11);
  - the message bus: its session's. The graphics process and the input service: none.
- **The runtime directory.** A process writes only the session's directories in it, made before it is confined, as a rule is for a directory and not for its name.
  Of the runtime directory itself it may remove empty directories, as a session's last process removes the session's.
- **Devices.** KVM, `null`, `zero`, `full`, `random`, `urandom` and `tty`; sound's with sound; the GPU's only for who draws. No input device, no `/dev/uinput`.
- **Who starts the servers.** Landlock's rules are inherited, so a desktop server or a graphics process that a program started had no more than that program.
  The same holds for the message bus, whose launcher starts programs: they had the rules of whoever used the bus first.
  The package starter (ADR-0200), which no sandbox holds, starts all three now, and a program needs neither the display nor the GPU.
  Where the host switched it off (`WARPINE_PACKAGE_STARTER=off`, `WARPINE_NAMESPACES=off`), or a variable names another host file than the starter knows, the program starts them itself.
  It then has what they need, the GPU and the whole runtime directory with its sockets, as before.
  A starter that should answer and does not is no such reason: a program that broke out can see to that, and the next one would have the wide rules. It then has no desktop, and a warning says so.
- **The key to the X server** (`.Xauthority`, `XAUTHORITY`, and `/run`, where some desktops keep it) is read only by who draws.
- **The login's services directory** stays, empty, until the logout: the rule of a program that runs holds to that directory, and would not hold to one made later under its name.

**What it costs:** a program reaches no D-Bus, so PipeWire's library cannot ask RealtimeKit for a real-time thread, and sound may stutter sooner on a loaded machine.
The system's bus would also lead to the services that mount disks and start units, so it stays closed.

**Seen on a desktop** (`ci/check_desktop.sh`, 2027-01-02: Wayland, PipeWire 1.6.12, NVIDIA): the same video and sound drivers as without the sandbox; Vulkan draws on the card, from a program and from a package.

**What stays open:**

- Kernels before ABI 9 do not restrict sockets; the rest holds there.
- Abstract sockets are kept only from packages (the scope of ABI 6), as the message bus and X11 use them. So an escaped program outside packages reaches an X server, where there is one.
- The desktop server reaches the user's D-Bus. It runs no guest code.
- **The process keeper** (ADR-0231) has no Landlock domain: a process in one may not look at processes outside it, which is the keeper's work.

**Warpine's choices (unverified):** the resolver's sockets; the list of devices; NVIDIA's first 32 cards looked for by name.

**Tests:** `a_confined_process_reaches_only_its_own_sockets` (`--sandbox-check connect:PATH ROLE`, `write:PATH ROLE`), `each_kind_of_process_connects_to_its_own_sockets`, `gui_the_starter_starts_the_desktop_server`.
