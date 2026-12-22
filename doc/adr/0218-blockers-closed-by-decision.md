# ADR-0218: Blockers closed by decision

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-21
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0004's addendum (spec-equivalent implementations), ADR-0123 (ordinals); `doc/TODOs.md`'s *Blockers*, which asks for such a record
- **Sources:** `doc/TODOs.md` (every item marked 🚧); the project's goal in `CLAUDE.md`: an API-compatible base for a Free Software platform, not a clone, with legacy applications handled case by case.

## Context

`doc/TODOs.md` holds about thirty items marked 🚧, each waiting for a permissive public source. The *Blockers* section says that where none turns up, an agreed design of Warpine's own may close an item, in an ADR that names the compatibility given up.

Most of these items block nothing a program built from source needs. They block running particular IBM-built binaries, or matching behaviour no public document describes. Warpine already has its own designs where it matters: SOM ordinals from 3072 (ADR-0123), its own profile format, its own Interface Repository and metafile formats. A review on 2026-12-21 sorted the items.

## Decision

Each 🚧 item falls into one of three groups. An item given up is reopened if a public, permissively licensed source for it appears.

### 1. Given up

| Item | What stays | The compatibility given up |
|---|---|---|
| IBM's SOM.DLL ordinals 48 and up, and its control blocks | Warpine's own ordinals (3072+, ADR-0123); programs built from source link by name | IBM-built SOM classes and Workplace Shell extensions distributed as binaries never load |
| Binary OS/2 INI files | Warpine's own profile format | Profiles copied from an OS/2 system are not read; no import tool is planned |
| SOCKS (`Raccept`, `Rbind`, `Rconnect`, …, `socks.env` / `socks.cfg`) | The calls stay unimplemented | Programs that use IBM's SOCKS 4 library get no proxy; a proxy, if ever wanted, is a separate design (SOCKS 5 or HTTP, in Warpine's own settings) |
| `DrgQueryFormat` | As now | Programs relying on what it returns |
| `DRG_MINIBITMAP` | The value is accepted; no small image is drawn | The image some programs expect |
| `HK_LOADER`, `HK_REGISTERUSERMSG` | Stored by `WinSetHook`, never called (as now) | Programs relying on those hooks being called |
| `WinSwitchProgramRegister` | As now | Whatever registering does on OS/2 |
| `GpiTabbedCharStringAt`, `GpiQueryTabbedTextExtent` | As now | Programs drawing tabbed text through them |
| The alternate subcountries' key tables (FR 120, UK 168, IT 142) | The main layouts; the host's keyboard layout (XKB) | Those three tables exactly |
| `PMERR_CANNOT_SET_FOCUS` | Open Watcom's value 0x1037 stays `PMERR_WIN_DEBUGMSG`; `PMERR_CANNOT_SET_FOCUS` is not declared | Source that names it does not compile, rather than compiling to a conflicting value |

### 2. Warpine's own design (each unverified)

| Item | The design |
|---|---|
| `DosSysCtl` (DOSCALLS 876) | Answers that the process is not being debugged, the one question LIBCn asks; other functions fail with `ERROR_INVALID_FUNCTION` |
| `DB_RAISED` / `DB_DEPRESSED` | The unofficial values 0x0400 and 0x0800, drawn as a raised and a sunken border in the system's border colours |
| Elliptic, rounded and polygon regions (`GpiCreateEllipticRegion`, `GpiCreateRoundRectRegion`, `GpiCreatePolygonRegion`) | The region of the shape their names and arguments describe, filled as `GpiBox` and `GpiPolygons` fill it |
| `FNTM_COLORCHANGED` | Sent to the font dialog's owner when the user picks a colour, with the documented parameters |
| The file dialog's read-only check box (`DID_READ_ONLY`) | Shown for an Open dialog; its state is returned in the dialog's flags, and the file is opened read-only by programs that ask for it |

Each is recorded in `doc/unverified.md` when built.

### 3. Still waiting for a public source

DIVE and PGL (lower priority now that ADR-0217 gives graphics a modern route); IBM's `.MET` metafiles and `.ir` files (Warpine reads its own); 16-bit and Huffman-compressed bitmaps; `os2rc`'s `ASSOCTABLE` and `FONTDIR`; TCPIP32's `SIOSTATSO`, `send_file`'s `SF_REUSE` and TCP/IP 4.0's undescribed exports; `THREADS=`'s lower bound; Open32's export list and the dates of `unknown` exports; `ERRINFO`; `PMERR_INVALID_FLAG` from `WinQueryWindowPos` and `WinCreateWindow`'s parameter errors.

## Consequences

- **The list shrinks:** once this record is accepted, `doc/TODOs.md`'s *Blockers* keeps only the third group. The given-up items leave the list, and the own designs become ordinary items.
- **Given up for good:** IBM-built SOM and Workplace Shell binaries are the largest loss. This is deliberate: Warpine serves programs built from source, and legacy binaries are handled case by case.
- **Reopening:** any item reopens if a suitable public source appears, as an addendum here.
- **Tests:** each own design gets unit tests and a sample line when built. The given-up items keep their current tests: hooks stored but never called, and calls refused as now.
