# ADR-0190: The Workplace Shell's desktop as the session's background

- **Status:** Accepted (2026-12-11; the maintainer chose "the desktop as the shell's" among the Workplace Shell's essential components); implemented (2026-12-11).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0162 (decides its decision 8's first point), ADR-0052 (the desktop protocol), ADR-0186 (a service of Warpine's own).
- **Sources:** own design. The behaviour it follows is OS/2's, as the public Workplace Shell documentation describes it: the desktop folder fills the screen behind every window, and its pop-up menu ends the session.

## Context

`WPSHELL.EXE` (ADR-0162) holds the login's Workplace objects, but nothing shows the desktop folder, `C:\Desktop` (`<WP_DESKTOP>`), the way OS/2 does.
Its icon view opened as an ordinary folder window, and nothing started the shell with the session.

The host also had no window kept at the bottom:
- `WindowManager` raises a frame when it is activated or brought to the top.
- The desktop server's `DesktopModel` raises a client's active frame over every other client's.

So a full-screen desktop window would cover every program as soon as the user clicked it.

## Decision

1. **A desktop frame the host keeps at the bottom.** `WrpSetDesktopWindow(hwndFrame)` (WARPINE.37, `os2/warpine.h`) names a frame of the calling process as the desktop.
   - **In `WindowManager`** (`desktop_frame`), the frame stays at the bottom of the Z-order:
     `z_push_top` (activation, `HWND_TOP`) keeps it there, and `z_push_bottom` and `z_insert_behind` put other frames above it.
     It may still be active and have the focus.
   - **0 gives the place up.**
   - **Only the installed shell may call it**, as for its pipe (ADR-0162 addendum): the process running `C:\WARPINE\SHELL\WPSHELL.EXE`.
     Any other gets `ERROR_ACCESS_DENIED`, and a window that is not one of its frames gets `ERROR_INVALID_HANDLE`.
2. **The desktop server keeps it under every client's frames.**
   - Each `Update` names the client's desktop frame (`Update::desktop`, desktop protocol 20).
   - `DesktopModel` moves every desktop frame to the bottom of the stack after each update, report and acknowledgement (`settle_desktops`). Clients' other frames keep their order above it.
   - A confined client (a package's) names none, and a frame of another client is not taken.
3. **The desktop view.**
   - **What it is:** the folder whose real name is `C:\Desktop`, whatever its class. A directory made before the desktop was first asked for stays the folder it was, so this is `WPFolder`'s `wpOpen`, not a `WPDesktop` override.
   - **How it opens:** its icon view in a frame without chrome (no `FCF_*`), at `SV_CXSCREEN` × `SV_CYSCREEN`, registered with `WrpSetDesktopWindow`.
     The container shows `SYSCLR_BACKGROUND` (`PP_BACKGROUNDCOLORINDEX`), and its border falls outside the client.
   - **When the call is refused** (any program but the shell), it opens as an ordinary folder view.
   - **One view only:** opening it again shows the same view.
4. **The shell shows it when asked.** `WPSHELL /DESKTOP` opens `<WP_DESKTOP>` after making the objects.
   Plain `WPSHELL`, the on-demand start by `WinOpenObject` and the bus launcher, does not, so a shell started for an object call does not cover the screen.
5. **Started with the session.**
   - `make -C apps install` puts `C:\WARPINE\SERVICES\WPSHELL.SVC` beside the shell's folder: `WPSHELL /DESKTOP`, `start = "session"`, `restart = "on-failure"`.
     The session's service manager (ADR-0186) starts it with the login's first program.
   - The file has no `provides`: bus activation still starts the plain shell, as before.
6. **Shut down.** The desktop view's pop-up menu (the folder's open-view menu) has no Close; it has **Shut down…** (`WRP_WPS_MENUID_SHUTDOWN`, 0x4E00). Once confirmed:
   - every other program with a switch-list entry gets `WM_SAVEAPPLICATION`, then `WM_CLOSE`, so it may still ask, as at any close;
   - then the shell ends with code 0, so its service does not start it again.

   That is Warpine's own session shut-down. The host machine's power belongs to logind (login session level 2's other item).

## Consequences

- With the shell installed and its service in place, a session shows the Workplace desktop behind every program, with its icons, and clicking it does not hide them.
- **Found on the way and fixed:** a process whose OS/2 id was not 42 named itself 42 in its switch entries.
  `switch_list.own_process` was set before the id was claimed (ADR-0163 addendum), so the shell's Shut down took another program's entry for its own.
  `claim_process_id` now sets it.
- **Not done here:**
  - ~~The shell does not end when the session's desktop closes~~: it does (see the addendum).
  - The desktop is not resized with the session's desktop size (`WARPINE_DESKTOP_W/H` are read at start).
  - `WPDesktop`'s lockup and archive settings.
- **Tests:**
  - `model.rs`'s `a_desktop_frame_stays_below_every_frame`;
  - `pmwp_objects.rs`'s `only_the_shell_sets_the_desktop_window`;
  - `svc.rs`'s `the_workplace_shells_service_file_reads`;
  - `wps_shell_test`'s `pose` (4 checks);
  - `gui_the_shells_desktop_stays_below_other_programs`: `WPSHELL /DESKTOP` with twelve files on the desktop and `pm_font_test` started on its own.
    A click on the desktop activates it while the program's frame stays above (golden `wps_desktop_below_programs.sig`). Then the desktop's Shut down ends both.
- **Warpine's own (unverified):**
  - the call's name, ordinal and rules;
  - `Update::desktop`;
  - `/DESKTOP` rather than a default;
  - the service file;
  - the menu item's id, text and place;
  - `WM_CLOSE` after `WM_SAVEAPPLICATION`;
  - the desktop as `C:\Desktop`'s folder whatever its class.

## Addendum 2026-12-11: the shell ends with the session's desktop

The consequence recorded above, "the shell does not end when the session's desktop closes", did not reproduce when checked again the same day.
With `WPSHELL /DESKTOP` showing the desktop and `pm_font_test` on it, closing the session's desktop (the GUI script's `quit`) ended both within the same second, as asked (`XCPT_SIGNAL_KILLPROC`).

What changed in between is not established.
A candidate is that 16-bit programs now start the signal listener (`d6fee4c1`), but the shell is a 32-bit program, so that is unconfirmed.
`the_shell_and_its_programs_end_with_the_session_s_desktop` now holds the behaviour.

## Addendum (2026-12-13): the desktop follows the session's size (round five, S2)

- **The gap:**
  the desktop view was sized to the screen once, when it opened; a session desktop resized since (the desktop server's window resized by the user, or the in-process desktop's) left it at its old size, and `SV_CXSCREEN` / `SV_CYSCREEN` kept the size the process started with.
- **The decision:**
  the window manager keeps the session's current size (`WindowManager::session_desktop`, set on `ServerMsg::Resized` and on the in-process desktop's window resize:
  `session_resized`); `WinQuerySysValue`'s screen values and the work area follow it.
  The Workplace Shell's desktop frame (`WrpSetDesktopWindow`) is then sized by Warpine to the new screen, keeping the strip it leaves at its top (the Task Bar's), its client told by `WM_SIZE`, so libwps's folder view lays its container out again.
  Other frames keep their places, as on an OS/2 desktop.
- **Tests:** `pm_minmax.rs`'s `the_desktop_frame_follows_the_session_desktop` (the frame covers a resized screen less its top strip, `WM_SIZE` to its client, `SV_CXSCREEN` / `SV_CYSCREEN`, other frames unmoved).

