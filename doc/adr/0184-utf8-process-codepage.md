# ADR-0184: UTF-8 (codepage 1208) as a process codepage for new programs, by opt-in

- **Status:** Accepted (2026-12-10); step 1 implemented (2026-12-10):
  `CP_UTF8` in `cp_decode` / `cp_encode` / `cp_decode_strict`, `WARPINE_CODEPAGE=1208` opting a run in (`opt_in_utf8`), `DosSetProcessCp(1208)` accepted only then; step 2 implemented (2026-12-10):
  VIO by a character's width (`vio_utf8.rs`; the second cell of a wide character holds U+FFFF, a noncharacter; `VioWrtNCell` / `VioWrtNChar` and the logical video buffer stay a byte a cell); step 3 implemented (2026-12-10):
  the keyboard (a character's UTF-8 bytes as key packets, `KbdStringIn` editing by character, 0xE0 with scan code 0 a character byte).
  step 4 implemented (2026-12-10): `lx-link --utf8` (`WRP_RT_FLAGS` 0x7FF0, id 1:
  `WRPF` and the flag word; refused for a DLL) read by the loader's `apply_program_flags`, and the manifest key `codepage = "utf-8"`.
  step 5 implemented (2026-12-10):
  PM (1208 in `WinQueryCpList` for an opted-in program, its queues starting in it; a character of several UTF-8 bytes typed as a `WM_CHAR` a byte, put together by the built-in controls).
  All steps built
- **Date:** 2026-12-10
- **Amends:** ADR-0008 (Unicode inside)
- **Sources:** IBM's *Control Program Programming Reference* (`DosSetProcessCp`, `DosQueryCp`:
  process codepages are the system's prepared ones); UCONV's codepage 1208 (Warpine's `uconv.rs`, `CP_UTF8_NUMBER`); [RFC 3629](https://www.rfc-editor.org/rfc/rfc3629) (UTF-8); Unicode's [UAX #11, East Asian Width](https://www.unicode.org/reports/tr11/) (which characters take two VIO cells, step 2).

## Context

Inside Warpine text is Unicode (ADR-0008). At every API boundary it is converted to or from the process codepage (`cp_decode` / `cp_encode`, `codepage.rs`).
OS/2 never offered UTF-8 as a process codepage, so a new program has to pick a legacy codepage and lose what it cannot hold. Codepage 1208 exists only in UCONV.

## Decision (proposed)

1. **The opt-in**, per program; old programs keep their codepage.
   - `lx-link --utf8` marks an LX or WE file with a Warpine resource (type `WRP_RT_FLAGS`, id 1, a flag word), which the loader reads before the program runs.
   - A package's manifest sets `codepage = "utf-8"` (format `"2"`'s whitelist).
   - `WARPINE_CODEPAGE=1208` sets it for a whole run (tests, experiments).
2. **Codepage 1208 as the process codepage** of an opted-in program:
   - `cp_decode` / `cp_encode` pass UTF-8 through, invalid bytes as U+FFFD on the way in;
   - `DosQueryCp` lists 1208 first;
   - `DosSetProcessCp(1208)` is accepted only for an opted-in program (`ERROR_INVALID_CODE_PAGE` for the others, as before).
3. **VIO** keeps one character a cell.
   A string written in 1208 is split into characters, not bytes; a wide character takes two cells, as DBCS ones do (`VioManager`'s pairing generalised from a lead byte to a character's width).
   `VioReadCellStr` returns the cells' characters in UTF-8, so a cell's text may be up to 4 bytes (documented for opted-in programs).
4. **Keyboard:** `KbdCharIn` gives a character's UTF-8 bytes one key packet at a time (the first in `chChar`, the rest as following packets with the scan code 0), so `KbdStringIn` and C runtimes reading bytes see UTF-8.
5. **PM:** message-queue text (`WinSetCp`) follows the process codepage; 1208 joins the queue codepages for opted-in programs.
6. **File names** are already Unicode inside the VFS; they reach an opted-in program in UTF-8.

## Consequences

- New programs (Warpine's own applications first) handle every script without a codepage switch.
- The VIO cell model learns a character's width, where it knew a DBCS lead byte; every VIO read and write is touched, which is why this record comes first and is built in steps:
  1. the conversions, the env opt-in and `DosQueryCp` / `DosSetProcessCp`;
  2. VIO;
  3. the keyboard;
  4. `lx-link --utf8` and the manifest key;
  5. PM.
- **Warpine's own (unverified):** all of it; OS/2 has no UTF-8 process codepage.
