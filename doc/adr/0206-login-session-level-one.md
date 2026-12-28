# ADR-0206: A Warpine login session, level 1

- **Status:** Accepted
- **Date:** 2026-12-16
- **Sources:** own design; ADR-0163 (one session per login), ADR-0190 (the Shell's desktop), ADR-0204 (the desktop size), ADR-0159 (the session's scale).

## Context

The Workplace Shell's desktop runs in a window on the host's desktop. A user who wants Warpine as the whole session, picked at the login screen, had no way to do that. Two things were missing:
- a session the display manager offers;
- a desktop that fills the display.

Warpine's desktop has a fixed size, read by every process of the session from `WARPINE_DESKTOP_W` / `_H` or the settings (ADR-0204). It does not follow the window: resizing the window letterboxes the desktop.

## Decision

1. **The session entry.** `dist/session/warpine.desktop` goes in `wayland-sessions/`. Its `Exec` is `dist/session/warpine-session`, a script that runs `cage -s -- warpine --login-session "$@"`.
   - cage is a kiosk Wayland compositor: it holds the display, input and seat and shows one program full screen. Warpine's sandbox, desktop server and seccomp roles stay as they are, as cage is just another Wayland display to them.
   - `-s` keeps virtual-terminal switching.
   - `dist/session/install.sh [PREFIX]` puts the two files under `PREFIX` (`/usr/local` by default; `--remove` takes them away).
2. **`warpine --login-session [PROGRAM ARGS…]`** runs unconfined, as the user's own command.
   It sets up the session, then runs the session's program in its own place (`exec`), so the display manager's signals reach the program and its exit code is the session's.
   - It asks SDL for the primary display's mode, in pixels (points times pixel density).
   - It sets the session's scale: `WARPINE_SCALE` if given, else the display's content scale, as every process would choose.
   - The desktop's size in pels is that size at that scale, bounded as the settings bound it (320 to 8192 a side).
   - The size and the scale go to the program as `WARPINE_DESKTOP_W` / `_H` / `WARPINE_SCALE`, unless the environment already gives them. So every process of the session, the desktop server too, sees the same desktop.
   - `WARPINE_DESKTOP_FULLSCREEN=1` makes the desktop's window full screen.
   - The program gets a Warpine session of its own (`WARPINE_SESSION=private`:
     its pipes, services, desktop server and shared tables) unless `WARPINE_SESSION` or `WARPINE_PIPE_DIR` names one.
     Sessions are per user, not per display, so without it a desktop server the user runs on another seat or VT would take the program's windows (code review of group D).
   - The program is the installed Workplace Shell's desktop (`C:\WARPINE\SHELL\WPSHELL.EXE /DESKTOP`) unless arguments name another. Without the Shell and without arguments it fails, saying so.
3. **The end.** The Shell's Shut down ends the Shell (ADR-0190), so `--login-session` ends, then cage, and the display manager shows its login screen.

## Alternatives considered

- **A desktop that follows its window's size.** It would make full screen work without the display query, but every process would have to learn of the change. The desktop size was kept fixed on purpose (2026-12-09).
- **Warpine's desktop server as the compositor** (Smithay). That is level 2's work, with Linux programs in the session too (`doc/TODOs.md`).
- **Starting the Shell from the script directly.** The script cannot learn the output's size before a Wayland client asks, and cage starts the client only after the output exists.

## Consequences

- A display manager offers "Warpine" once the files are installed and cage is on the system.
- The session's programs share nothing with the user's other Warpine programs (named pipes, queues, shared memory), as a separate login would not.
- The session has the host's power and logout only through the display manager. The Shell's Shut down ends the session but does not power the machine off (level 2: logind).
- Checked headless only (SDL's dummy display, a stand-in cage). A run on a real display manager with cage is still to be done, as `ci/check_desktop.sh`'s checks are.
