# ADR-0169: Namespaces for packages

- **Status:** Accepted (2026-12-06)
- **Date:** 2026-12-06
- **Amends:** ADR-0165 step 6 (how a package's process is confined), ADR-0167 and its amendment (how the bus and Warpine's services know a package's processes)
- **Sources:**
  - Linux `user_namespaces(7)`, `mount_namespaces(7)`, `network_namespaces(7)`, `pid_namespaces(7)`, `namespaces(7)` (`/proc/<pid>/ns/*`), `unshare(2)`, `mount(2)` (bind mounts, `MS_RDONLY`), `path_resolution(7)`; public.
  - Flatpak's sandbox as a model, public: bubblewrap (`bwrap(1)`) building a mount namespace from bind mounts, a private `$XDG_RUNTIME_DIR` with only the sockets an app may use, and portals telling apps apart by their namespace (`/.flatpak-info`). Neither Flatpak's format nor its runtimes, D-Bus proxy or portals are used.
  - ADR-0111 (Landlock), ADR-0124 (seccomp), ADR-0165 (packages), ADR-0166 / 0167 (the bus, its launcher and grants).

## Context

A package's process is confined today by Landlock (paths), seccomp (system calls, its network) and Warpine's own checks. ADR-0167's amendment showed what that leaves hard:

1. **Who a process is.** Landlock and seccomp give nothing a service can read to tell a package's process from another; the amendment had to make the bus hand out links, because a seccomp "mark" cannot be counted and lineage breaks when a process is re-parented. Each service that must tell packages apart (the bus, the desktop server, the Workplace Shell, named pipes) needs a mechanism of its own.
2. **The runtime directory.** Landlock can neither take a subdirectory back from a granted directory nor govern `connect`, so the services directory had to move beside the session directory, and a package can still see and reach every socket in `$XDG_RUNTIME_DIR`, the desktop's (Wayland, PipeWire, D-Bus) included.
3. **No network** is a seccomp filter on socket families, which must know every family to refuse.

Linux namespaces answer these directly, as Flatpak uses them: a process's mount namespace is a fact of the kernel, inherited by every descendant, re-parented or not, and a process cannot leave it without privileges it does not have.

## Decision

1. **A package's process runs in namespaces of its own,** made by Warpine itself (no bubblewrap dependency): `run_package`, still an ordinary process of the user, reads the package, then starts itself again (`warpine --package-sandbox …`) through `clone` with new **user** and **mount** namespaces (and a **network** namespace for `network = "none"`), the user's own uid and gid mapped to themselves. The outer process stays outside, as the package's anchor: it holds what only the outside may hold (the bus link it registers, decision 3) and waits for the inner one, whose exit code it returns.

2. **The inner process sees only what it may use.** Its root is a fresh `tmpfs` with bind mounts:
   - read only: `/usr` and the library and system paths Landlock reads today (`sandbox::SYSTEM_READ`), Warpine's executable, the `.WAP`;
   - the package's grants (read only or read-write, as its manifest says), its data folder, Warpine's `C:\OS2` and `CONFIG.SYS` as today;
   - `/dev/kvm`, `/dev/null`, `/dev/zero`, `/dev/urandom`, `/dev/tty` when it has one; a new `/proc`; a private `/tmp`;
   - a private `$XDG_RUNTIME_DIR` (a `tmpfs`) holding: the session directory read-write (its named pipes, shared with the session's other programs), the services directory **read only** (connecting to a socket there still works: a read-only mount refuses writes to files, not connections), and, by grant, the desktop's sockets: Wayland and X11 for `WARPINE_DESKTOP=local`, PipeWire / PulseAudio for `sound` — nothing else of the runtime directory.

   Landlock and seccomp stay, inside, as further layers (ADR-0111, 0124): a sandbox escape must defeat all three.

3. **Who a process is: its mount namespace.** The outer process, before it starts the inner one, registers the new mount namespace's identity (`/proc/<inner pid>/ns/mnt`, a device and inode) with the bus as the package's, on its own link (ADR-0167's registration, now of a namespace, not a process). Every service tells its peers apart the same way: `SO_PEERCRED` gives the peer's PID, `/proc/<pid>/ns/mnt` its namespace (reading it needs no file rights, only the kernel's same-user check), and:
   - the service's own namespace: a program outside packages;
   - a registered namespace: that package, with its policy and grants;
   - any other: refused (a namespace nobody registered, say one an escaped process made itself — seccomp also refuses new user namespaces inside a package).

   Every descendant of the package's process is in its namespace, re-parented or not, so the links of ADR-0167's amendment become unnecessary where namespaces are used; they stay for the fallback (decision 6). The desktop server and the Workplace Shell use the same check in place of trusting `DesktopLink::confine`'s word.

4. **No network** (`network = "none"`) is an empty network namespace (a loopback only), in place of the seccomp socket filter; `client` and `server` keep the host's network and today's filters. An abstract socket lives in a network namespace, so the bus's address is out of reach there by construction too.

5. **Not now: a PID namespace.** It would keep a package from signalling or seeing other processes, but Warpine's session structures record host PIDs (the shared semaphores' openers, the session directory's member records, thread accounting) and would read a namespace's PIDs wrongly. Signals are kept in with Landlock's signal scope (ABI 6) instead, after the review ADR-0167's step 1 left open; a PID namespace waits until those structures stop keying on host PIDs.

6. **Where namespaces cannot be made,** a package runs as today (Landlock, seccomp, the bus's links, ADR-0167): unprivileged user namespaces can be off (`kernel.unprivileged_userns_clone=0`), restricted (Ubuntu's AppArmor `apparmor_restrict_unprivileged_userns`, which a profile for Warpine's binary can allow; a packaging matter), or unavailable in a container. Warpine says so once in the package's log; `WARPINE_NAMESPACES=off` forces the fallback (tests).

7. **Steps.**
   1. The runner: user and mount namespaces, the tmpfs root and its bind mounts, the private runtime directory, the outer process as anchor; the fallback. Tests: inside, the services directory is read only, the rest of the runtime directory absent, a grant present and nothing else; the exit code passes out; the fallback runs the package as today.
   2. Identity by namespace in the bus (registration, the peer check, refusal of unknown namespaces) and seccomp refusing new user namespaces inside. Tests: a process re-parented out of the package keeps its package; a process in a namespace of its own making is refused; a program outside packages unchanged.
   3. The desktop server and the Workplace Shell on the same check.
   4. `network = "none"` as a network namespace; the desktop's sockets by grant, checked on a real desktop (`ci/check_desktop.sh`).

   Each step comes with its tests and an addendum here.

## Consequences

- **What it gains:** one fact, the mount namespace, tells every service who a process is, for all its descendants, without trusting anything the process says; a package sees only what it may use, the rest of the runtime directory included; "no network" is the kernel's own. Landlock and seccomp remain behind it.
- **What it costs:**
  - two processes per package (the anchor outside, the program inside) and a namespace runner in Warpine (mounts done right: no symlinks followed when binding, `MS_NOSUID | MS_NODEV` where they apply, `/proc` and `/dev` minimal);
  - a fallback path to keep working and tested, where namespaces are not allowed (CI's container may be one; its tests then run the fallback and say so);
  - the desktop's sockets granted one by one: a package that needs one Warpine did not list gets nothing.
- **Compatibility:** nothing changes for OS/2 programs or for programs outside packages; a package's manifest is unchanged (its grants say what is mounted); its named pipes, shared memory and semaphores still reach the session's other programs (the session directory is mounted; memfds pass as descriptors).
- **Not decided here:** a PID namespace (decision 5); Flatpak's document portal model (a file the user picks, in place of manifest grants), which could replace `OpenFile` by grants later; bubblewrap as an alternative runner.
- **Warpine's choices (unverified):** the whole design: the outer process as anchor, `--package-sandbox`, what is mounted and how, identity by mount namespace, the refusal of unknown namespaces, the network namespace for `none`, no PID namespace yet, `WARPINE_NAMESPACES`.

## Addendum (2026-12-06): decision 5's signal scope, set

The review ADR-0167's step 1 left open is done, and the scope is set (`sandbox::confine`, with the abstract-socket scope, for `Program::Package`):

- **What Warpine signals:** a thread of its own process (`tgkill`, the vCPU kick); a child (`DosSendSignalException`, `DosKillProcess` through a pidfd, CMD.EXE ending what it started); and, by its session record, another process of the session (`DosSendSignalException`, ADR-0090). The desktop server and the bus signal no client.
- **What the scope changes:** only a package's process sets it, so its own threads and every process it starts (in its domain, or nested within it) stay in reach, and its children, confined as ordinary programs (`Program::Exe`) without a scope of their own, still signal it. What it can no longer reach is the rest of the session: `DosSendSignalException` from a package to a program outside it answers `ERROR_INVALID_PROCID`, as for a process that is not there. A package's program started by another program of the same package (`WARPINE_PACKAGE_PROGRAM`) sets the scope again, so it cannot signal its starter.
- **Before Landlock ABI 6** the scope is left out (best effort), as the abstract-socket one.
- **Tests:** `a_package_makes_no_file_in_the_services_directory` now also has a process confined as a package signal one this test started (`--sandbox-check signal:<pid>`, signal 0): refused with ABI 6, allowed to an ordinary program. `a_package_signals_only_processes_in_its_domain` (added 2026-12-07) checks it from a guest: `proc_test` outside packages starts itself as a package, whose `DosSendSignalException` to its parent answers `ERROR_INVALID_PROCID` and delivers nothing (ABI 6), while a sleeper the package started still gets its signal and an ordinary child still reaches the parent.

## Addendum (2026-12-07): step 1, as implemented — opt-in for now

- **Opt-in until step 4:** the runner is taken only with `WARPINE_NAMESPACES=on` (decision 6 named `WARPINE_NAMESPACES=off` as the switch to the fallback). A package in its namespace has, for now, no desktop socket in its runtime directory: no PipeWire or PulseAudio, no Wayland or X11 for `WARPINE_DESKTOP=local` (the desktop server's socket is in the services directory, so PM programs on Warpine's desktop are unaffected). Step 4 grants those sockets, checked on a real desktop (`ci/check_desktop.sh`), and then makes namespaces the default.
- **The runner** (`src/namespace.rs`): `run_package` does all it did up to confining itself, opening the package's bus link and the desktop server's link outside, so neither the broker nor the desktop server is ever started from inside a namespace. Then, instead of confining itself, it runs itself again (`warpine` with its own arguments, `WARPINE_IN_NAMESPACE=1`, in place of a `--package-sandbox` switch) with a `pre_exec` that enters the namespaces (`namespace::enter`) and waits: the outer process stays as the anchor, holding its links, and exits with the inner one's code (128 and the signal's number for a signal). The inner process runs `run_package` again, now inside, and confines itself with Landlock and seccomp as before. The variable is dropped from what the launcher starts (`launcher::PROCESS_ENV`).
- **Entering** (in the forked child, on strings prepared before the fork, no allocation): `unshare(CLONE_NEWUSER | CLONE_NEWNS)`; `setgroups` denied, the user's uid and gid mapped to themselves; `/` made private; a `tmpfs` on `/tmp` becomes the root (`pivot_root`, the old root under `/.oldroot`); a private `/tmp` (`tmpfs`); each bind (recursive, from the old root, at the same path), then `mount_setattr` recursively `nosuid`, `nodev` (but `/dev`) and read only where the policy reads; the runtime directory a fresh `tmpfs` (mode 0700) and the paths inside it bound into it after; the old root detached and removed; the root `tmpfs` remounted read only.
- **What is mounted:** exactly the paths of the package's Landlock policy (`sandbox::policy` for `Program::Package` with its grants: the system and library directories, Warpine's executable, the `.WAP`, the grants, its data folder, `C:\OS2`, `CONFIG.SYS`, the crash and keys directories, `/dev`, `/proc`, `/sys`, `/run` read only), read-write where the policy writes; plus the session directory (read-write) and the services directory (read only), and the empty folder the package is mounted at (`C:\WARPINE\PACKAGES\<ID>`, read only), where the inner process mounts it again. Same paths as on the host, so nothing inside needs to know.
- **Departures:** `/dev`, `/proc` and `/sys` are the host's, bound (decision 2 asked for a minimal `/dev` and a new `/proc`): a new `/proc` needs a PID namespace (decision 5 leaves it out), and Landlock already bounds `/dev`. Paths of the policy inside the runtime directory (a test's drives, say) are bound into the private runtime directory too. The anchor does not yet register the namespace with the bus (step 2).
- **The fallback:** an error from `pre_exec` (`unshare` refused: unprivileged user namespaces off or restricted; a parent already confined, whose seccomp filter refuses namespace flags and whose Landlock domain refuses mounts; `mount_setattr` missing before Linux 5.12) fails the start, and the package runs as before, with one warning (`no namespaces here`). So a package started by a confined program (another package, CMD.EXE) runs in its starter's namespace, if any, under its own Landlock rules.
- **Found on the way:** a PM program a package starts joins the running desktop server without its lock, which it may not take; the check knew Landlock's refusal (`PermissionDenied`) but not a read-only mount's (`EROFS`), so inside a namespace the program fell back to a desktop of its own. Both count now. With it, the whole integration suite passes with `WARPINE_NAMESPACES=on` on a machine that allows unprivileged user namespaces.
- **Tests:** `a_namespace_holds_only_what_its_policy_names` (a shell in a namespace made by `enter`: a grant there and written through, the session directory written, the services directory read only, the rest of the runtime directory and a folder beside the grant absent; skipped where namespaces cannot be made), `a_plan_orders_its_binds`; `a_package_in_its_namespaces_sees_only_its_grants` (`proc_test` as a package with `read = ["C:\\DOCS"]`: without namespaces a file of `C:\OTHER` is seen (Landlock refuses reading it, not seeing it), with them it is not there, `C:\DOCS` is, and the exit code passes out; where namespaces cannot be made, the fallback runs it as before). CI sets `WARPINE_REQUIRE_NAMESPACES=1` (`ci/matrix.sh`), so there both fail rather than skip: a skip passes unseen, and CI is the only other machine they run on.

## Addendum (2026-12-07): step 4, as implemented — the desktop's sockets and the network

- **The desktop's sockets by grant** (`namespace::desktop_sockets`), bound read only into the namespace where they exist (connecting works on a read-only mount): with the `sound` grant, `pipewire-0` and `pulse/native` in the runtime directory; for a display of the package's own (`WARPINE_DESKTOP=local`), Wayland's socket (`WAYLAND_DISPLAY`, `wayland-0` by default, or an absolute path) and X11's `/tmp/.X11-unix/X<n>` for `DISPLAY` `:n` (into the private `/tmp`). The X authority file and PulseAudio's cookie are in the Landlock policy already (`sandbox::HOME_READ`, `XAUTHORITY`), so they are mounted too. Nothing else of the runtime directory: not the user's D-Bus, not `PULSE_SERVER` or `PIPEWIRE_REMOTE` elsewhere (unverified: those are left out).
- **`network = "none"`:** the namespace gets an empty network namespace too (`CLONE_NEWNET`), whose loopback stays down: no address of any family reaches out, and abstract Unix sockets bound outside (the bus's address, X11's abstract socket) are out of reach. The seccomp socket filter stays, as a further layer (decision 4 said "in place of"; both are kept). `client` and `server` keep the host's network.
- **The bus, by a link passed in:** in a network namespace of its own the inner process cannot reach the broker's abstract address, so the anchor asks the broker for a link bound to the package's policy (`NewLink`, as for any child of a package) and passes it (`WARPINE_BUS_FD`); the inner process's loader takes it and never connects itself. Done for every network grant, so the inner process never needs the address.
- **Still opt-in** (`WARPINE_NAMESPACES=on`): namespaces become the default once `ci/check_desktop.sh`'s new `pkg-audio` (`pm_audio_test` packaged with `sound`) and `pkg-local` (`pm_bench` packaged, `WARPINE_DESKTOP=local`) checks pass on real desktops (Wayland and X11, PipeWire and PulseAudio): CI has only SDL's dummy drivers, which need no socket.
- **Tests:** `a_namespace_holds_only_what_its_policy_names` now asks for a network namespace and finds only the loopback in `/proc/self/net/dev`; `the_desktops_sockets_come_by_grant` (none without grants, sound's two, Wayland's by `WAYLAND_DISPLAY`, a missing socket left out); the integration suite run whole with `WARPINE_NAMESPACES=on` (every test package defaults to `network = "none"`, so the bus tests run through the passed link).
