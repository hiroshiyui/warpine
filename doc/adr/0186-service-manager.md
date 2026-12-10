# ADR-0186: A service manager in place of CONFIG.SYS's RUN= lines

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Sources:** IBM's *OS/2 Command Reference* (`CONFIG.SYS`'s `RUN=`: a program started at boot, detached); own design for the rest, after systemd's units (their public documentation for the model only).

## Context

OS/2 starts background programs with `RUN=` lines at boot and nothing restarts them. Warpine has no boot. Its session services (the Workplace Shell, the bus broker and its launcher, ADR-0162 / 0166 / 0167) each start on demand in their own way, and `RUN=` is not handled at all.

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
