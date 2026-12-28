# ADR-0204: Where the session's settings live, and the configuration program

- **Status:** Accepted
- **Date:** 2026-12-16
- **Amended by ADR-0225**: more settings in the file, and the file above `CONFIG.SYS`

## Context

Warpine's settings live in several places, and some of them are not kept at all:

- **Drives.** Only drive C exists, at `$XDG_DATA_HOME/warpine/drive_c` (`DriveManager::with_drive_c`). Other drives cannot be mapped, though `sandbox::policy` already takes a list of drives.
- **Country and code page.** They come from the host's locale, unless `WARPINE_COUNTRY` / `WARPINE_CODEPAGE` override them (`locale.rs`).
- **Sound.** It is on unless `WARPINE_NO_SOUND` is set.
- **The desktop size.** It is 1024 × 768 unless `WARPINE_DESKTOP_W` / `_H` say otherwise.
- **The system colours.** They are the session's (ADR-0154) and are lost when it ends.
- **Packages' permissions.** They are in each `.WAP`'s manifest, and nothing shows them.

Environment variables do not suit a desktop user. They also say nothing to the menu entries of ADR-0196, which start Warpine without a shell. `doc/TODOs.md` asks for a configuration program.

Some of these settings decide what a guest can reach on the host. A drive maps a host directory, and sound opens the host's audio devices.
The guest must never be able to change those settings, or it could widen its own sandbox (ADR-0066, ADR-0111).
Other settings, such as the country, the code page and the colours, change only how the guest behaves. On OS/2 they live in `CONFIG.SYS` and the user profile.

## Decision

1. **Two kinds of settings, kept in two places.**
   - **Host settings** are read by the host before any guest code runs: drives, sound and the desktop size.
     They live in `$XDG_CONFIG_HOME/warpine/settings.toml` (by default `~/.config/warpine/settings.toml`).
     The file is outside every drive and outside the sandbox policy, so no guest can read or write it.
   - **Guest settings** live where OS/2 keeps them:
     - the country and code page in `C:\CONFIG.SYS`, as `COUNTRY=` and `CODEPAGE=` lines;
     - the system colours in the user profile (`OS2.INI`).

     Any program may change them, as on OS/2. A package's process cannot reach `C:\CONFIG.SYS` or the shared profile anyway (ADR-0165 step 6).
2. **`settings.toml`.** It uses the TOML subset of the package manifest (`wap::manifest::parse_document`), with this schema:
   ```toml
   [settings]
   format = "1"
   [drive-D]                 # D to Z; C stays $XDG_DATA_HOME/warpine/drive_c
   path = "/home/me/os2data" # an absolute host directory
   label = "DATA"            # optional, 1 to 11 characters; the letter without it
   read-only = true          # optional, false by default
   [desktop]
   size = "1280x800"         # optional
   [sound]
   enabled = false           # optional, true by default
   ```
   - A table or key outside the schema is refused with its line number.
   - A missing or malformed file leaves Warpine's defaults, with a warning. A bad file must never stop a program from starting.
   - The environment variables still override the file, so tests and scripts keep working. `WARPINE_SETTINGS_FILE` names another file (the integration tests name one that does not exist, so they never read the developer's).
   - A package's process inside its namespaces cannot read the file:
     its anchor passes the desktop size and sound off as variables, and the drives that its grants lie on (`WARPINE_PACKAGE_DRIVES`, in the file's own form), which it mounts with only the granted folders in them.
     A write grant on a read-only drive is read-only. (Until 2026-12-17 it mounted no settings drive, so a grant on D: reached nothing.)
   - The reader is a parser of file-supplied data, so it gets the fuzz target `host_settings` (ADR-0112).
3. **Only the host writes `settings.toml`, through `warpine --settings`:**
   - `warpine --settings` shows the file's settings and the drives they give;
   - `--settings map-drive D: DIR [--read-only] [--label NAME]` maps a drive;
   - `--settings unmap-drive D:` unmaps one;
   - `--settings desktop-size WxH|default` sets the desktop size;
   - `--settings sound on|off` turns sound on or off.

   The file is written whole, through a temporary file and a rename.
   A drive's directory must exist, and `map-drive` refuses C:, a drive's directory inside another drive's, and the reverse.
   Loading checks the same, so a hand-edited file cannot give one host folder two drives. A mapped drive is a drive as C: is:
   listed in `sandbox::policy` (read-only for Landlock when it is read-only), walked beneath its root (ADR-0009), and given its EA sidecar.
   A read-only drive refuses every change with `ERROR_WRITE_PROTECT` (`DriveManager::check_guest_change_at`).
4. **`COUNTRY=` and `CODEPAGE=` in `C:\CONFIG.SYS`.** The syntax is the Command Reference's: `COUNTRY=nnn,drive:\path\COUNTRY.SYS` and `CODEPAGE=ppp[,sss]`.
   - The country number and the first code page are taken; the `COUNTRY.SYS` path is not read.
   - The order is the environment variable first, then `CONFIG.SYS`, then the host's locale.
   - A code page Warpine does not support is ignored with a warning, as `WARPINE_CODEPAGE` is.
   - A change takes effect when the next program starts. On OS/2 it takes effect at the next boot.
5. **The system colours, saved.** A program saves the session's colours in the user profile under application `WrpPM:Colors`, key `Table`:
   `SYSCLR_CSYSCOLORS` LONGs from `SYSCLR_SHADOWHILITEBGND` up.
   They are applied when the session starts, by the Workplace Shell's desktop (`WPSHELL /DESKTOP`, with `WinSetSysColors`).
   A session without the Shell starts from Warp 3's colours, as before.
6. **The configuration program**, `apps/config` (`CONFIG.EXE`, "System Setup", in `C:\WARPINE\APPS\CONFIG`). It is a PM program on the C SDK, with a notebook of five pages:
   - **Drives:** each drive's letter and label (`DosQueryCurrentDisk`, `DosQueryFSInfo`), with the `warpine --settings` line that maps them. Host paths are not shown, as guests never learn them.
   - **Country:** the country and the code page, written to `CONFIG.SYS`, for the next program.
   - **Colours:** the main system colours as RGB values: Apply (`WinSetSysColors`), Save (decision 5) and Warp 3's colours (`LCOL_RESET`).
   - **Screen:** the desktop size (`SV_CXSCREEN` / `SV_CYSCREEN`) and whether sound is on, with the host lines that change them.
   - **Packages:** each `.WAP` in `C:\WARPINE\APPS`, with its name, ID and version (`WrpQueryPackageInfo`), and the manifest's `[permissions]`, read through the `.WAP` path (ADR-0170 addendum).

   `CONFIG /PAGE NAME` opens on a page, `CONFIG /LIST` prints what the pages show, and `CONFIG /APPLY` applies the saved colours, so the program can be checked without a screen. It is built at both widths (`make we`).

## Consequences

- Drives D to Z can now be mapped, and these settings are kept from session to session, without environment variables.
- A guest can change nothing that reaches the host. Even the configuration program can only show the drives, sound and the desktop size; changing them needs the host's command line.
- The settings file is new trusted-path input on the host side. It is fuzzed, and a broken file falls back to the defaults.
- A program already running keeps its country and code page. The new ones apply to the programs started after the change.
- Colours saved by one program in a session without the Shell are applied at the next session only if the Shell runs then.
- **Warpine's own (unverified):**
  - the settings file, its schema and its location;
  - the `warpine --settings` commands;
  - the order of the environment, `CONFIG.SYS` and the host locale;
  - the profile application `WrpPM:Colors` and its layout;
  - the Shell as the program that applies the colours;
  - the configuration program's pages.

## Addendum 2026-12-17: a country change reaches the running programs (round nine S6)

Decision 3 left a saved country to the programs started afterwards. System Setup's Country page now also calls `WrpSetSessionCountry(country)` (WARPINE.44, Warpine's own call, unverified) when it saves:

- the caller's `SharedState::locale` (now behind a leaf lock, read as a copy through `locale()`) takes the country and the formats `locale::country_locale` gives it (`Os2Locale::with_country`), keeping its code page and the host's number separators;
- the GUI thread sends `ClientMsg::Country` to the desktop server (protocol 32), which keeps it for programs connecting later, sends `ServerMsg::Country` to the other programs, and signals `CountryChanged` on `org.warpine.Settings`; each program's GUI thread applies it as the message arrives;
- a package's process may not change the session's country (`ERROR_ACCESS_DENIED`, and the server drops a confined client's `Country`), as it may not change its colours.

The code page is not changed at run time:
a running program's strings are in the code page it started with, and changing it under them would turn its text into another.
With `WARPINE_DESKTOP=local` only the caller changes.
Applying the saved colours when a session starts without the Workplace Shell's desktop, planned with this move, is left in `doc/TODOs.md`:
the desktop server reads no drive today, and giving it the user profile would widen its sandbox.

## Addendum 2026-12-18: saved colours without the Workplace Shell's desktop (round nine follow-ups)

Decision 5's saved colours were applied only by the Workplace Shell's desktop (`WPSHELL /DESKTOP`) when a session started. A session without it kept Warp 3's colours.

The desktop server cannot read the user profile: Landlock keeps it from the drives. The program that starts it can, so it passes them on:
- `DesktopLink::open_with_colors` asks the starting program for the user profile's `WrpPM:Colors` table only when it starts a server (`pm_syscolor::saved_colors`: exactly `SYSCLR_CSYSCOLORS` LONGs, or nothing).
- The table goes to the server's process alone, in `WARPINE_DESKTOP_COLORS` (hexadecimal RGB values separated by commas, `colors_to_text` / `colors_from_text`), and is removed from its environment when there is none.
- The server takes them as the session's colours before its first client, and its desktop is drawn in their `SYSCLR_BACKGROUND`. Each program that joins gets them as it gets any session colours (ADR-0154).

A package's process passes none, as its user profile is its own. With `WARPINE_DESKTOP=local` each program keeps its own colours, as before.

**Warpine's choice (unverified):** the variable and its format, and the colours taken only when a server starts, not again while it runs.

Test: `system_setup_built_by_gcc_and_clang_shows_and_saves_settings` (a desktop server the next program starts draws its desktop in the saved colour); `pm_syscolor.rs`'s `saved_colors_are_read_and_passed_on_whole`.

## Addendum 2026-12-18: the high-memory area

The file gains `[high-memory] area = "NG"` (1 to 512), the size of a WE program's reservation area past 4 GB (ADR-0210 addendum of the same day), set by `warpine --settings high-memory-area NG|default` and overridden by `WARPINE_HIGH_MEMORY_AREA`.
Format `"1"` still: an older Warpine refuses the table and starts with its defaults.

## Addendum (2026-12-18): the Keyboard page

System Setup gets a sixth page, Keyboard (`/PAGE KEYBOARD`):
the layout by the name `DEVINFO` and `KEYB` take (`US`, `FR189`, `PL457`; a code alone names its first layout), typed or picked from the list of the layouts Warpine has tables for (a container in details view:
the name and the country or region in columns of their own; Enter or a double click on a row saves it).
Save replaces CONFIG.SYS's keyboard `DEVINFO=KBD,…` statements with one (`DEVINFO=KBD,<name>,C:\OS2\KEYBOARD.DCP`, the Command Reference's form; other devices' statements kept), for the programs started afterwards, as the country's code page.
A name Warpine has no table for is not saved. `/LIST` prints the layout.

The saves share one rewrite of CONFIG.SYS (`rewrite_config`), with the rule of the 2026-12-16 review: a file that cannot be read whole is left alone, and the new one is written beside it first.

The list is the application's own; `kbd_layout.rs`'s `system_setup_lists_these_layouts` holds it to the loader's table. The list is a container, so Enter on a row is the row's (`CN_ENTER`), which saves it.

## Addendum (2026-12-18): the Pointer page

A seventh page, Pointer (`/PAGE POINTER`): the double-click time (100 to 5000 ms) and whether the left and right buttons are swapped.
Each program's renderer already judges presses by its own `SV_DBLCLKTIME` and `SV_SWAPBUTTON` (`gui/clicks.rs`), also on the session's desktop server, which passes input on as it came; what was missing is a value that outlives the program that set it.

- **Saved in the user profile**, `WrpPM:Pointer` / `Values`: two LONGs, swapped and milliseconds (`apps/common/pointer.h`). Save sets them for System Setup itself with `WinSetSysValue` and writes the record.
- **Given to each program at its first message queue** (`pm_win.rs`, `saved_pointer`): each value only within the range `WinSetSysValue` accepts, and only where the program has not set its own. No desktop protocol change.
- **Not reached:** programs already running keep their values until restarted; a package's process reads its own profile (ADR-0165) and keeps the defaults. Both are in `doc/TODOs.md`.

Warpine's own (unverified): the record and when it is read. `/LIST` prints both values.

## Addendum 2026-12-22: the high-memory frames

The same table gains `frames = "NG"` (1 to 48):
how much memory may lie behind that area (ADR-0210 addendum of the same day), set by `warpine --settings high-memory-frames NG|default`, overridden by `WARPINE_HIGH_MEMORY_FRAMES`, and lowered to what the session's memory limit leaves one program.

**Amended by ADR-0233 (2026-12-26):** System Setup's Country page is its Language page, with a language and a region apart; it writes `SET LANG=` and `SET LC_…=` beside `COUNTRY=` and `CODEPAGE=`, and calls `WrpSetSessionLocale`.
