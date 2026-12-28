# ADR-0171: Notifications on the host's desktop

- **Status:** Accepted (2026-12-07); steps 1–3 done 2026-12-07
- **Date:** 2026-12-07
- **Amends:** ADR-0166 (`org.warpine.Notifications`, drawn on Warpine's desktop only), ADR-0052 (the desktop protocol gains a message)
- **Sources:**
  - freedesktop.org, *Desktop Notifications Specification*, public: <https://specifications.freedesktop.org/notification-spec/latest/> (`org.freedesktop.Notifications`:
    `Notify`, `GetCapabilities`, `body-markup`, `expire_timeout`, the `urgency` hint).
  - freedesktop.org, *D-Bus Specification*, public: <https://dbus.freedesktop.org/doc/dbus-specification.html> (the wire format, the `EXTERNAL` authentication, `Hello`, `DBUS_SESSION_BUS_ADDRESS`).
  - The XDG desktop portal's Notification interface, public, as the alternative weighed: <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html>.
  - ADR-0052 (the desktop server), ADR-0066 (guests never reach host sockets), ADR-0112 (fuzzing), ADR-0124 (seccomp roles), ADR-0165 (packages), ADR-0166 (the bus and its services).

## Context

`org.warpine.Notifications` (ADR-0166) is the Workplace Shell's:
`Notify(title, text)` draws a small titled window at the bottom right of Warpine's desktop for 8 s, at most 8 at once, a package's ID in its title.
When Warpine's desktop is one window among the host's, or minimized, nobody sees it.
The host's desktop has a notification service of its own, with its own history, do-not-disturb and per-application settings; the TODO "Host drag and drop and portals" asks for notifications through it, with the user's consent.

Three facts shape the choice:

- **Warpine is not sandboxed on the host.**
  The XDG desktop portal is made for sandboxed (Flatpak) applications; an application outside a sandbox must register itself with the portal and have a `.desktop` file before the portal knows who it is.
  The freedesktop specification serves any session-bus client, on every major desktop (the portal's own backends use it).
- **Guests never reach host sockets** (ADR-0066). The Workplace Shell is guest code, so host code must speak to the host's bus.
- **The host's notification is trusted more** than a window on Warpine's desktop: it can pass for a host application's, and servers with `body-markup` read HTML-like markup, links included.

## Decision

1. **The freedesktop specification, not the portal.** Warpine calls `org.freedesktop.Notifications.Notify` on the session bus:
   application name `Warpine`, no icon (Warpine's own later), the summary and body, no actions, `expire_timeout` 8000 ms as on Warpine's desktop.
   The portal is used only once Warpine itself runs in a Flatpak (then `/.flatpak-info` exists), in a later step.

2. **The desktop server speaks to the host.** It is the session's one host-facing process for the display already.
   A new desktop message (protocol 16) carries a finished notification (summary, body, both UTF-8) from a program to it, and answers whether the host showed it.
   `WrpShowHostNotification` (WARPINE.29, `os2/warpine.h`) sends it:
   refused on a confined link (a package's process), so packages reach the host only through `org.warpine.Notifications`, which stamps their ID.
   With `WARPINE_DESKTOP=local` the same code runs in the program's process. No other process gains a way to the host's bus.

3. **An own minimal D-Bus client** (`src/hostbus/`), not a crate:
   a Unix socket from `DBUS_SESSION_BUS_ADDRESS` (`unix:path=` and `unix:abstract=`), the `EXTERNAL` authentication, `Hello`, method calls with the few types `Notify` needs (`s`, `u`, `i`, `as`, `a{sv}`), and reading replies and errors (signals later).
   Little-endian messages only are written; both orders are read. Its message reader gets a fuzz target (`hostbus_message`, ADR-0112).
   zbus (a large async tree to pin and review) and the `dbus` crate (libdbus through unsafe FFI) are not taken.

4. **The Shell decides, the host shows.** `WPSHELL`'s `Notify` keeps its rules and adds:
   - a package's ID stays in the summary (`<ID>: title`), the application name is always `Warpine`;
   - at most 5 notifications in 10 s from one sender (a package by its ID, others together), the rest dropped and logged;
   - the text from the sender's codepage to UTF-8, each part cut at 255 characters as today;
   - when the server reports `body-markup`, `&`, `<` and `>` in the body escaped, so no markup or link passes through; the summary is plain text by the specification.
   The desktop server caps the whole session too (20 in 10 s), for an unconfined program calling `WrpShowHostNotification` itself.

5. **Where they show: `WARPINE_NOTIFICATIONS=auto|host|desktop`.**
   `auto`, the default, shows a notification on the host when a session bus with a notification server answers (`GetCapabilities`, asked once and kept), else on Warpine's desktop as today; `host` only on the host (none when it fails), `desktop` only on Warpine's.
   Without a session bus, as on CI and SDL's dummy driver, `auto` keeps today's behaviour.
   The host's own settings are the user's consent for each application (`Warpine`); the variable turns it off.

6. **Confinement.**
   The desktop server's Landlock rules and its seccomp role (`DesktopServer`, ADR-0124) are checked for a connection to the bus's socket (a path in `$XDG_RUNTIME_DIR` or an abstract address; the server is not Landlock-scoped); a system call it newly needs is added there with this ADR named.
   A package's namespace (ADR-0169) is unchanged: it never sees the host's bus.

7. **Steps.**
   1. The D-Bus client, its fuzz target, and tests against a fake bus on a socket pair (authentication, `Hello`, a call, an error, a reply split across reads).
   2. The desktop message and `WrpShowHostNotification`, the desktop server calling `Notify`, the session's cap, the fallback answer.
   3. The Shell's routing, `WARPINE_NOTIFICATIONS`, the per-sender limit and escaping; `ci/check_desktop.sh` checks a notification reaching a real host.
   4. Later: the portal inside a Flatpak, actions and closing passed back as bus signals, a package's icon.
   Each with tests and an addendum here.

## Consequences

- **What users gain:** Warpine's and packages' notifications in the host's notification centre, its history and do-not-disturb, also when Warpine's desktop is hidden.
- **What it costs:** a small D-Bus client to keep, and a parser of host-supplied data to fuzz; the desktop server reaches one more host service.
- **Security:** a package cannot reach the host's bus, cannot pass for Warpine or a host application (its ID in every summary, the name always `Warpine`), cannot inject markup or links, and cannot flood the host (two rate limits).
- **Compatibility:** `Notify`'s interface is unchanged; where no host server answers, nothing changes.
- **Warpine's choices (unverified):** all of it:
  the specification over the portal, the desktop server as the only reach, the own client, the rate limits (5 per sender, 20 per session, in 10 s), the escaping, the 8 s timeout on the host, `WARPINE_NOTIFICATIONS` and its default, WARPINE.29.

## Addendum: step 1 (2026-12-07)

The client is `src/hostbus/`:
`message.rs` writes little-endian method calls (`Call`, `Writer`) and reads any message the D-Bus Specification allows, in either byte order, as a tree of `Value`s (every type code, variants, dict entries), refusing non-zero padding,
strings with NUL or not UTF-8, a boolean neither 0 nor 1, an array overrunning its length, a signature over 255 bytes or nesting deeper than 64, a message over 4 MiB, a call without path or member,
a reply without a reply serial and an error without a name.
`HostBus` (`mod.rs`) takes the first Unix address of `DBUS_SESSION_BUS_ADDRESS` that connects (`unix:path=`, `unix:abstract=`, `%xx` escapes), logs in with `EXTERNAL`, says `Hello`, and makes calls that wait 5 s for their reply, skipping other messages; `notification_capabilities` and `notify` (`susssasa{sv}i`:
no icon, no actions, `urgency` 1), and `escape_markup`. The fuzz target `hostbus_message` reads arbitrary messages and signatures.

Until step 2 gives the desktop server its message, `warpine --host-notification SUMMARY [BODY]` shows one notification, confined as the desktop server is (`Role::DesktopServer`, its Landlock rules), escaping the body where the server reads markup:
on a KDE Plasma desktop it was shown, so the desktop server's Landlock rules and seccomp role need nothing new to reach the host's bus (decision 6). Tests:
`message.rs` (a call read back as written, a reply in each byte order, malformed messages and signatures refused) and `mod.rs` (addresses, escaping, a notification through a fake bus on a socket pair with its replies whole and a byte at a time, an error reply, a refused login).
Warpine's choices (unverified): the limits (4 MiB, depth 64, 5 s), the switch.

## Addendum: step 2 (2026-12-07)

`WrpShowHostNotification(PCSZ pszSummary, PCSZ pszBody)` is WARPINE.29 (`os2/warpine.h`).
It reads both texts in the process codepage (`pszBody` may be NULL), cuts each at 255 characters, and sends them as the desktop call `HostNotify` (protocol 16, each text at most 1024 bytes) to the server, waiting up to 16 s (`HOST_NOTIFY_TIMEOUT`:
the server's connection, capabilities and notification each wait up to 5 s).
A package's desktop link refuses the call (`call_allowed_when_confined`), and the API answers `ERROR_ACCESS_DENIED` before it.
The server keeps the session's limit, 20 in 10 s (`ERROR_BUSY` past it), and hands the notification to a worker thread (`hostbus::notifier::Notifier`), so its main loop never waits on the host's bus; the worker's answer comes back as `Incoming::Notified` and is sent to the caller unless it has left.
The worker keeps its connection and whether the server reads markup (`HostNotifications`), and makes a new connection once when a kept one fails.
With `WARPINE_DESKTOP=local` the program's own process does the same (`show_here`, the same limit); a program with no desktop link otherwise (not a PM program) gets `ERROR_NOT_SUPPORTED`, as does any failure on the host's side.

Tests:
`notifier.rs` (the rate limit, cutting, a kept connection and escaping against a fake service, a failed connection made again once, the worker's answers and the session's limit), the protocol's round trip, the confined link's refusal, and `notifications_reach_the_hosts_desktop`:
`samples/host_notify_test` through the desktop server and with `WARPINE_DESKTOP=local` against a fake bus served by the test (which also answers SDL's own calls to the session bus), and without one.
Warpine's choices (unverified): the return codes, the 16 s wait, the desktop call and its sizes, refusing programs without a desktop link.

## Addendum: step 3 (2026-12-07)

`WARPINE_NOTIFICATIONS` is read where `WrpShowHostNotification` runs, in the caller's process (`hostbus::notifier::Target`):
`desktop` answers `ERROR_NOT_SUPPORTED` without asking the host, `host` turns a failure there (`ERROR_NOT_SUPPORTED`) into `ERROR_GEN_FAILURE`, `auto` (the default; an unknown value too, logged) passes the answer on.
So the return code tells any caller what to do: `NO_ERROR` shown, `ERROR_NOT_SUPPORTED` show it your own way if you like, anything else show it nowhere.
The Workplace Shell (guest code, which never reads the host's environment) needs nothing more.

`WPSHELL`'s `Notify` counts its sender first (`sender_admits`:
at most 5 in 10 s, a package by its ID, programs outside packages together, 16 senders remembered, the one quiet longest forgotten first; the rest dropped and logged), queues the notification (at most 16 waiting) and answers at once.
A thread of its own (`host_notes`) calls `WrpShowHostNotification` with the summary `<ID>: title` for a package (the title alone for a program); only `ERROR_NOT_SUPPORTED` puts it on Warpine's desktop, in the Shell's window with the caption `title (ID)` as before.
The Shell's PM thread never waits for the host.
Markup is escaped by the desktop server's worker (step 2); text arrives from the bus in the Shell's codepage, which `WrpShowHostNotification` decodes.

Tests pin `WARPINE_NOTIFICATIONS=desktop` (`PINNED_ENV`), so no test reaches the desktop of whoever runs it; `notifications_reach_the_hosts_desktop` sets `auto`, `desktop` (the fake host never asked) and `host` (no bus:
`ERROR_GEN_FAILURE`), and `workplace_shell_process_carries_out_object_calls` runs the Shell against a fake host:
a program's notification and four of a burst of six reach it, two are dropped, and a package's arrives as `org.warpine.tests.shell: Shell test`.
`ci/check_desktop.sh host-notify` shows one notification on a real desktop through the confined desktop server, with `WARPINE_NOTIFICATIONS=host` so a failure is a `FAIL` line; run by hand with SDL's dummy video driver on KDE Plasma it was shown.
The check itself passed on a real desktop on 2026-12-07 (KDE Plasma on Wayland, PipeWire, kernel 7.3.5, at `f46a8e0c`):
the notification shown both confined and open, the same exit code, no warning only when confined, and no system call refused only when confined beyond the two known ones (ADR-0111 addendum).
Step 4 (the portal in a Flatpak, actions and closing, a package's icon) stays for later. Warpine's choices (unverified):
the variable and its values, `ERROR_GEN_FAILURE`, the Shell's limits and queue, the summary's form.

## Addendum: a package's icon (2026-12-07)

Step 4's first part. Decision 1 sent no icon. A notification now carries one as the specification's **`image-data` hint** (version 1.2's name; `(iiibiiay)`:
width, height, rowstride, alpha, 8 bits a sample, 4 channels, the RGBA bytes), not as an icon name or a file:
a name depends on the host's icon theme, and a file would hand the host a path inside Warpine's drives or a package.

- **The call:**
  `WrpShowHostNotificationIcon(PCSZ pszSummary, PCSZ pszBody, HPOINTER hptrIcon)`, WARPINE.30 (`os2/warpine.h`), as `WrpShowHostNotification` with an icon of the calling process:
  one made from an image (`WrpLoadIcon`, `WrpLoadPackageIcon`, `WinLoadPointer` of an icon resource), at most 128 pels a side (`hostbus::MAX_IMAGE_SIDE`, a pointer image's bound); `NULLHANDLE` shows none, any other handle is `ERROR_INVALID_PARAMETER`.
  WARPINE.29 keeps its two arguments, as programs built for it push two.
- **The way there:** the desktop call `HostNotify` gains the image (a flag, width, height and the pixels, checked by the server as every packet is:
  protocol 17); the server's worker and `show_here` (`WARPINE_DESKTOP=local`) pass it to `HostBus::notify`.
- **The Shell:**
  `org.warpine.Notifications.Notify` from a package installed in `C:\WARPINE\APPS` takes that package's file (`package_file`) with it; the Shell's host thread loads its icon at 32 pels (`WrpLoadPackageIcon`), shows the notification with it and destroys it.
  A program's notifications, and a package's not installed there, go without one.
- **Tests:**
  `hostbus` (`an_image_goes_as_the_image_data_hint`, read back through the client's own reader; `images_are_bounded`), `desktop::proto` (the image round trip; too wide, a bad flag, short of its pixels refused), `host_notify_test` (2 more checks:
  one shown with `WrpLoadIcon`'s 32-pel icon, a handle that is no icon refused) with the fake host bus reading the hint (`notifications_reach_the_hosts_desktop`:
  32 × 32, rowstride 128, alpha, 8 bits, 4 channels, 4096 bytes), and `workplace_shell_process_carries_out_object_calls` (the package's notification with its icon).
  Not checked on a real desktop yet (`ci/check_desktop.sh host-notify` shows one without an icon).

Still for later: the portal inside a Flatpak, actions and closing (the next addendum). Warpine's choices (unverified): the call and its codes, the 128-pel bound, the hint chosen, the Shell's 32 pels.

## Addendum: actions and closing (2026-12-07)

Step 4's second part, for programs.
The specification lets a notification carry **actions** (key and label pairs, `Notify`'s `as`) and reports the user's choice as the signal `ActionInvoked(u id, s action_key)` and the notification's end as `NotificationClosed(u id, u reason)`.

- **The call:** `WrpShowHostNotificationEx(PCSZ pszSummary, PCSZ pszBody, HPOINTER hptrIcon, PCSZ pszActions, HWND hwndNotify, ULONG ulUser)`, WARPINE.31:
  `pszActions` key and label pairs, each NUL-terminated, ended by an empty string (as `DosExecPgm`'s argument strings end), at most 4 pairs of at most 64 bytes.
  When `hwndNotify` is a window of the calling process, **`WM_WRPHOSTNOTE`** (0x0FB1, beside `WM_WRPBUS`) is posted to it:
  `mp1` the program's `ulUser`, `mp2` MPFROM2SHORT(`WRPNOTE_ACTION`, the chosen action's number from 1) or MPFROM2SHORT(`WRPNOTE_CLOSED`, the reason 1–4).
  A window message, not a bus signal: the program that showed it is the only one told, and a program needs no bus for it.
  Actions without a window are refused, as nobody would hear them.
- **Hearing the host:**
  `hostbus::notifier::listen` opens a second connection to the session bus, adds the match rule `type='signal',sender='org.freedesktop.Notifications',interface=…,path=…`, asks `GetNameOwner` and reads signals as long as the connection lasts, taking each only from that unique name (`NoteEvent::of`), so another client of the user's bus cannot pass for the server.
  The connection that shows notifications stays as it was.
  `Watched` maps the host's ids to their window and value (at most 64, the oldest forgotten; a closed one at once); an action key the notification did not offer is nothing.
- **Through the desktop server:**
  `HostNotify` carries the actions, the window and the value (protocol 17); the server starts hearing at the first notification with a window, before it is shown, records the host's id the worker reports, and sends `ServerMsg::HostNote { hwnd, user, kind, value }` to that client, whose GUI thread posts the message; a client that ends takes its notifications with it.
  With `WARPINE_DESKTOP=local` the program hears them itself (`LOCAL_NOTES` in `warpine_api.rs`).
- **Tests:**
  `hostbus` (`note_events_come_only_from_the_notification_server`, `actions_go_as_keys_and_labels`), `notifier` (`watched_notifications_report_their_events`), `desktop::proto` (the round trips; too many actions refused); `host_notify_test` (6 more checks, with the desktop server and `WARPINE_DESKTOP=local`):
  actions without a window, an odd list and five pairs refused; one with two actions shown, its first action chosen and then its closing (reason 2) arriving as `WM_WRPHOSTNOTE` with its `ulUser`, sent by the fake host bus to the connection that asked for them.
  Not checked on a real desktop yet.

Not done: packages.
A package notifies through the Shell's `org.warpine.Notifications.Notify(title, text)`, which has no actions and returns nothing; passing actions back to it needs a `Notify` with actions returning an id and signals to the caller alone (`wrpsvc.idl`), an addendum of its own (in the TODO).
Warpine's choices (unverified): the call, the list's form and bounds, the message and its parameters, the 64 watched, the second connection.

## Addendum: actions for packages (2026-12-16, round seven S2)

The last addendum's open item.
A package's process may not call `WrpShowHostNotificationEx` (its desktop link refuses `HostNotify`), so it notifies through the Workplace Shell's `org.warpine.Notifications`, whose `Notify(title, text)` has no actions and returns nothing.

1. **`NotifyEx`:** `unsigned long NotifyEx(in string title, in string text, in sequence<string> actions)` on `org.warpine.Notifications` (`wrpsvc.idl`):
   `actions` key and label pairs (at most 4 pairs, each string at most 63 bytes, a key of letters, digits, `-` and `_`), answered with the notification's id, from 1, or 0 when it was dropped (the sender's limit, a full queue, a list not of that form).
   It is shown as `Notify` shows one (the summary naming a package, its icon), through `WrpShowHostNotificationEx` with the actions and the Shell's own window, its `ulUser` the id.
2. **The signals:**
   `oneway void ActionInvoked(in unsigned long id, in string key)` and `oneway void Closed(in unsigned long id, in unsigned long reason)` (the specification's reasons:
   1 expired, 2 dismissed, 3 closed by a call, 4 undefined), sent when `WM_WRPHOSTNOTE` reaches the Shell, **to the caller alone**: a signal with a destination.
   The bus had broadcast signals only (`Emit`), which every subscriber of the interface would hear, so another package could learn what a user chose.
   So the bus gains the D-Bus model's **directed signal**:
   `ClientMsg::EmitTo { destination, … }` (bus protocol 3), delivered by the broker only to the client owning `destination` (a unique name or an owned one), when it subscribes to the interface and may hear the sender (as `Emit`'s are);
   `WrpBusEmitTo(HBUS, PCSZ pszDestination, PCSZ pszPath, PCSZ pszInterface, PCSZ pszMember, any *pArgs)`, WARPINE.41, and `somidl -s bus`'s `<Class>_BusEmitTo_<op>(hbus, destination, path, …)` beside `_BusEmit_`.
   The Shell keeps each id's caller (its unique name, `WRPBUSMSG.szSender`) and keys (at most 16 notifications, the oldest forgotten); a closed one is forgotten.
3. **On Warpine's desktop** (`ERROR_NOT_SUPPORTED`): the Shell's window shows no actions; `Closed` comes with reason 1 when its timer ends it.
   *Since round eight S6 (2026-12-16):*
   the window shows the actions as push buttons along its bottom (a row 32 pels high added to it); a button sends its `ActionInvoked`, then `Closed` with reason 2 (dismissed), as a host's server does; the title bar's close box sends `Closed` with reason 2 alone; the timer, reason 1.

Tests:
the broker's `directed_signals_reach_only_their_destination`, the protocol's round trip and its fuzz target (the new message), `somidl`'s emitter, and `wps_shell_test buspkg` against the fake host (`workplace_shell_process_carries_out_object_calls`):
a package's `NotifyEx` with two actions answered with an id, its `ActionInvoked` (the first key) and `Closed` (reason 2) heard with that id, a second connection subscribed to the interface hearing neither, and a malformed list answered 0.
Warpine's choices (unverified):
the method and signals, the bounds and the key's form, the 16 remembered, the directed signal's rules, the ordinal, the reason on Warpine's desktop.
