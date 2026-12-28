# ADR-0196: Menu entries on the host's desktop

- **Status:** Accepted (implemented 2026-12-13)
- **Date:** 2026-12-13
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0165 (`.WAP` packages), ADR-0164 (the icon library)
- **Sources:**
  freedesktop.org's [Desktop Entry Specification](https://specifications.freedesktop.org/desktop-entry-spec/latest/) (keys, the `Exec` quoting and escaping rules, field codes),
  [Icon Theme Specification](https://specifications.freedesktop.org/icon-theme-spec/latest/) (the `hicolor` fallback theme) and [Shared MIME-info Database](https://specifications.freedesktop.org/shared-mime-info-spec/latest/) (a MIME package of globs);
  own design otherwise.

## Context

OS/2 programs start from a terminal (`warpine prog.exe`) or from the Workplace Shell; the host's menus and file managers know nothing of them.
`doc/TODOs.md` asked for a MIME type for LX executables and `.desktop` menu entries with the programs' icons.

A MIME type for OS/2 programs cannot be claimed cleanly:
they end in `.exe` and begin with `MZ`, as Windows programs do, and shared-mime-info cannot follow the `MZ` header's offset to the `LX` signature.
The maintainer chose, from options laid out side by side (2026-12-13), **menu entries only**:
no MIME type for `.exe`, so Wine keeps its files; `.WAP` packages, which nothing else claims, get theirs.

## Decision

1. **`warpine --install-desktop-entries`** writes, under `$XDG_DATA_HOME` (else `~/.local/share`):
   - an `applications/warpine-pkg-<ID>.desktop` entry for each `.WAP` in drive C's `WARPINE\APPS` (at most 256), named and described from its manifest, its icon the manifest's (a library icon by name, or the package's own icon file, at 32 pels) as `icons/hicolor/32x32/apps/warpine-pkg-<ID>.png`, run as `warpine <the .WAP>`;
   - `warpine-cmd.desktop` (the built-in `CMD.EXE`), `warpine-wpshell.desktop` (the Workplace Shell's desktop, when `C:\WARPINE\SHELL\WPSHELL.EXE` is installed) and `warpine-package.desktop`, which opens `.WAP` files;
   - `mime/packages/warpine-package.xml`, the MIME type `application/x-warpine-package` for `*.wap`.
   It then runs `update-desktop-database` and `update-mime-database` when they are there.
2. **`warpine --remove-desktop-entries`** removes every `warpine-*` file it wrote, and nothing else; an install first removes the old ones, so a package removed since loses its entry.
3. **A manifest is untrusted.**
   Names and comments are kept to one line without control characters (no key of their own), IDs to letters, digits, `.`, `_` and `-` in file names, and every `Exec` argument is quoted and escaped as the specification asks.
   Packages over 256 MB are skipped.
4. **Run as the user's own command,** before any confinement (as `--licenses` and `--compat` are); it starts no guest.

## Consequences

- Packages and the shell appear in the host's application menus with their icons, and `.WAP` files open with Warpine from a file manager.
- **Left (done, addendum below):** plain programs (a `.exe` not in a package) got no entries: their icons live in their LX resources, which only the loader read.
  Entries are not kept up to date by themselves: the command is run again after installing packages.
- **Unverified:** the file names, the 32-pel icons and the categories are Warpine's own (`doc/unverified.md`).

## Addendum (2026-12-13): plain programs, with their own icons

- **What was left:** plain programs (a `.exe` outside a package) got no entries, as their icons live in their LX resources, which only the loader read.
- **Decision:**
  `--install-desktop-entries` also writes an entry for each `.EXE` directly inside a folder of drive C's `WARPINE\APPS` (where `make -C apps install` puts Warpine's own applications; at most 256, files over 64 MB skipped):
  id `exe-<folder>-<stem>`, named by its file's stem, run as `warpine <its host path>`.
  Its icon is its own first `RT_POINTER` resource (the lowest id, as a frame's `FCF_ICON` loads one), decoded by the pointer decoder at 32 pels (the picture shown, else a 32-pel entry of its bitmap array); a program without one (the Text Editor takes its icon from the icon library at run time) gets an entry without an icon.
- **The reader:**
  `LxFile::resource_bytes` (`src/lx.rs`) reads a resource from the module's file bytes through the tables `LxFile::parse` already reads (object table, page map, resource table), page by page:
  stored pages, zero pages and EXEPACK pages expanded by the loader's own code; 4096-byte pages only, at most 1 MB a resource, every offset checked; anything else gives no bytes.
  It is fuzzed as `lx_resources` (seeded with the samples' programs).
- **Tests:** `lx.rs`'s `resources_are_read_across_pages_and_junk_is_refused` and `a_built_programs_icon_is_read_from_its_resources`; `host_entries.rs`'s `plain_programs_get_entries_with_their_own_icons`.
