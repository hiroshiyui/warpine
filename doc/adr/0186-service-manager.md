# ADR-0186: A service manager in place of CONFIG.SYS's RUN= lines

- **Status:** Accepted (2026-12-10); decisions 1–4 implemented (2026-12-10, `src/services/`), decision 5 (packages' services) implemented 2026-12-11
- **Date:** 2026-12-10
- **Sources:** IBM's *OS/2 Command Reference* (`CONFIG.SYS`'s `RUN=`: a program started at boot, detached); own design for the rest, after systemd's units (their public documentation for the model only).

## Context

OS/2 starts background programs with `RUN=` lines at boot and nothing restarts them. Warpine has no boot.
Its session services (the Workplace Shell, the bus broker and its launcher, ADR-0162 / 0166 / 0167) each start on demand in their own way, and `RUN=` is not handled at all.

## Decision (proposed)

1. **Service files** `C:\WARPINE\SERVICES\*.SVC` (TOML, a whitelist of keys):
   - `program` (an OS/2 path), `arguments`;
   - `start = "session" | "demand"`;
   - `restart = "no" | "on-failure" | "always"`, with `restart-limit` (starts per minute, default 4);
   - `after = [ ... ]` (services started first);
   - `provides = [ ... ]` (bus names it answers, as a package's manifest's).
2. **The service manager:** a session process (`warpine --services`, started like the Workplace Shell, ADR-0162), the bus service `org.warpine.Services`.
   - Methods: `Start(name)`, `Stop(name)`, `Status(name)`, `List()`.
   - Signals: `Started` / `Stopped(name, code)`.
   - It starts session services in `after` order when the session's first program starts, restarts by policy with backoff (1 s doubling, at most 60 s) up to the limit, and logs to `$XDG_STATE_HOME/warpine/services.log`.
3. **`RUN=` lines** in `CONFIG.SYS` become session services named `RUN-<n>`, `restart = "no"`, in their order.
4. **Demand start:** the bus launcher (ADR-0167) also looks at `.SVC` files' `provides`, and has the manager start the service.
5. **Packages:** a manifest's `[services]` table (format `"3"`) declares services that run as the package, under its grants; they are installed with the `.WAP` and removed with it.

## Consequences

- Background programs and Warpine's own services start, stop and restart one way.
- A new manifest format and a new session process; the bus gains a service.
- **Warpine's own (unverified):** all of it beyond `RUN=`'s meaning.

## Implementation notes (2026-12-10)

- `src/services/svc.rs` parses `.SVC` files on the manifests' TOML subset (strings only, so `restart-limit = "4"`; `start` defaults to `"demand"`, `restart` to `"no"`), fuzzed as `svc_file`; `RUN=` lines (CONFIG.SYS's new `run`, at most 32) become `RUN-<n>`.
- `src/services/plan.rs`: the start order (depth first over `after`, a cycle refused); the restart policy (`Starts`).
- `src/services/manager.rs`: `warpine --services DIR [--start NAME | --status NAME]`.
  Like the bus launcher it has no confinement of its own (no seccomp role either, a change from the plan's):
  what it starts needs `/dev/kvm` and the drives and confines itself; it reads services and programs from drive C only.
  A session's first program from outside Warpine starts it before confining itself, when the session has session services and no `services.started` mark yet; a second manager asks the first over the bus.
  `after` orders starts, not readiness. A service's state lives while a manager runs (a new one knows only what it started).
  Packages may not call `org.warpine.Services`.
- Decision 5 is not built: services of packages need the package's confinement for a process the manager starts and install / remove hooks.

## Addendum (2026-12-11): the pre-release review's fixes

- **A stop reaches only its service:**
  the manager holds each running service by a pidfd taken before its reaper can reap it (`ProcessHandle`), and `Stop` signals through it.
  Before, a stop queued ahead of the service's end could `kill` a pid the host had given to another process of the user.
- **One service a name:** a second service of the same name, case aside (a host that tells case apart allows `web.svc` and `WEB.SVC`), is logged and left out; a `.SVC` file may not take a `RUN-…` name, which are CONFIG.SYS's.
- **A start is not lost:** `warpine --services DIR --start NAME` that no manager answers while the lock is held (a manager ending after its idle time) tries the lock again for 3 s, then runs as the manager.

Tests: `a_name_is_one_service`.

## Addendum (2026-12-11): decision 5, packages' services

- **The manifest:**
  format `"3"` (`src/wap/manifest.rs`) adds `[service-NAME]` tables (a bare name after `service-`, at most 32 characters; at most 8 a package) with a `.SVC` file's keys, checked in the manifest itself so `wap build` and the fuzz targets check them too:
  `program` a path inside the package (`wap build` refuses one that is not an executable of it), `after` only the package's own services, `provides` only names under its ID (as `[bus] provides`).
  A format-2 manifest refuses them.
- **The manager:**
  `load_services` also reads every `.WAP` in `C:\WARPINE\APPS` through the drive (`launcher::package_files`), each declared service becoming `<ID>:<NAME>` (a `:` no file name has, so no `.SVC` file's or `RUN=` line's), its `after` mapped alike, `Service::package` the `.WAP`'s OS/2 path; a file that is not a package is logged.
  Installing the `.WAP` installs its services, removing it removes them (read at each load: no hook).
- **Running as the package:**
  the manager starts `warpine <the .WAP's host file>` with `WARPINE_PACKAGE_PROGRAM` naming the program (as a package's other programs are started, ADR-0170 addendum), so the package's whole confinement applies:
  its namespaces, Landlock and seccomp, its grants, its data folder, its bus policy; signing rules as for any start from outside packages.
- **Warpine's own (unverified):** the table form, the `<ID>:<NAME>` names, that `start = "session"` lets an installed package's service start with the session.

Tests:
`format_3_declares_services`, `contents_are_checked` (a service's program), `installed_packages_bring_their_services`; `a_package_s_service_runs_as_the_package` (a session service of a package runs in its data folder and cannot write C:\ without a grant, beside a `.SVC` file's that can).

