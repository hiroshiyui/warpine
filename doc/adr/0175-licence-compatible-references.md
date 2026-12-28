# ADR-0175: Ported software as a reference only under a licence compatible with Warpine's

- **Status:** Accepted
- **Date:** 2026-12-09
- **Amends:** ADR-0004 (the near-clean-room sources), ADR-0074 (GPL-3.0-or-later), ADR-0123 (ordinal sources)
- **Sources:**
  - bitwiseworks GCC:
    [`COPYING3`](https://github.com/bitwiseworks/gcc-os2/blob/master/COPYING3), [`COPYING.RUNTIME`](https://github.com/bitwiseworks/gcc-os2/blob/master/COPYING.RUNTIME), [`COPYING`](https://github.com/bitwiseworks/gcc-os2/blob/master/COPYING).
  - bitwiseworks LIBCx: [`LICENSE`](https://github.com/bitwiseworks/libcx/blob/master/LICENSE).
  - bitwiseworks LIBCn (from kLIBC):
    [`doc/Licenses.os2`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/doc/Licenses.os2), [`doc/COPYING.LIB`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/doc/COPYING.LIB).

## Context

Much of today's OS/2 software is ported Unix software, built with bitwiseworks' GCC against their C runtime (LIBCn) and its extension library (LIBCx).
Their sources are public and document facts Warpine needs, such as ordinals and structure layouts; ADR-0173 already took TCP/IP 4.0's ordinals and its `msghdr` from LIBCn.
Their binaries would make good regression inputs.

`doc/TODOs.md` held them back until their licences were checked. Warpine is GPL-3.0-or-later (ADR-0074). A reference that cannot combine with that licence must not enter the project or its CI.

## Decision

The project's owner set the principle (2026-12-09):
**ported software is adopted as a legal reference only when its licence is compatible with Warpine's GPL-3.0-or-later; otherwise it is skipped.**
A reference here means its source read for facts, and its binaries used as pinned, verified regression inputs.
- The licence files are read, not only a hosting site's detected licence.
- A project with mixed licences is judged file by file.
- Each verdict is recorded here and in the README's Sources.

**Verdicts (2026-12-09):**

| Project | Licence | Verdict |
|---|---|---|
| GCC (`bitwiseworks/gcc-os2`) | GPL-3.0-or-later with the GCC Runtime Library Exception 3.1; older parts GPL-2.0-or-later | Adopted |
| LIBCx (`bitwiseworks/libcx`) | LGPL-2.1 (which allows taking the code under the GPL) | Adopted |
| kStuff (`kLdrModLX.c`, Knut St. Osmundsen) | MIT | Adopted (ADR-0176, 2026-12-09) |
| 2ine (`icculus/2ine`) | zlib | Adopted (ADR-0176, 2026-12-09); its EXEPACK:2 reader says it follows lxlite, whose own licence is not read here, so lxlite itself is not a reference |
| LIBCn (`bitwiseworks/libc`) | LGPL-2.1, except parts marked otherwise, mostly BSD-style (`doc/Licenses.os2`) | Adopted, except files whose BSD licence still carries an advertising clause: `nl_types` (Alfalfa Software) and John Birrell's code. UC Berkeley withdrew its advertising clause in 1999, so Berkeley's BSD files are adopted. |

The LIBCn files ADR-0173 used are in the adopted parts: the generated import list `socket_tcpipv4.imp` is LGPL, and `<sys/socket.h>` is Berkeley's BSD.

The clean-room rules stand alongside this:
- no IBM binaries or their disassembly;
- facts are taken from these sources' text, not from disassembling their binaries;
- every third-party input is pinned and checked by SHA-256 (ADR-0066).

## Consequences

- The "Ported software" TODO is no longer blocked. What is left is engineering:
  - pinning versions of GCC, LIBCn and LIBCx;
  - listing the DOSCALLS ordinals LIBCn and LIBCx import, from their sources and import lists;
  - running programs built with them as regression inputs;
  - reading their debug format for `--gdb`.
- A new piece of ported software is checked the same way before use, and the skipped files are never read for facts either.
- This record states the project's reading of these licences, not legal advice. A licence that changes, or a file found to be under another licence, is checked again.

## Addendum (2026-12-09): what LIBCn and LIBCx call

LIBCn (pinned at `a505565`) and LIBCx (`6b609c5`) were read for the `Dos*` calls they make, leaving out their own helpers with system-like names (the `…Ex` wrappers). All but these are in Warpine:
- `DosQueryMemState` (its `fork`):
  implemented, at ordinal 307 from LIBCn's [`libos2/dos.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libos2/dos.imp), the only public source of that number;
- `DosDumpProcess` (its panic path): implemented, ordinal 113 (Open Watcom's list agrees with `dos.imp`);
- `DosFlagProcess` and `DosSetSigHandler` (its signals): 16-bit calls of the 1.x reference, reached through Far16 thunks that Warpine does not yet serve to 32-bit programs (`doc/TODOs.md`);
- `DosSysCtl`: no public description, so blocked.

## Addendum (2026-12-09): their binaries as pinned regression inputs

`vendor/setup_ported.sh` downloads three fixed packages from bitwiseworks' public repository (`rpm.netlabs.org`), over HTTPS only, each refused unless its SHA-256 matches the one in the script:
LIBCn 0.1.14 (`libc-0_1_14-1_oc00.zip`: its tools, such as `emxexp.exe`, and `LIBCN0.DLL`), LIBCx 0.7.5 (`libcx-0_7_5-1_oc00.zip`:
`LIBCX0.DLL`) and GCC 9.2.0's runtime (`libgcc-9.2.0-5.oc00.i686.rpm`: `GCC1.DLL`).
`vendor/extract_ported.py` takes only their programs and DLLs, by base name, into `vendor/ported/bin`, which is not committed.
CI's watcom entry fetches them; the integration test `ported_libcn_tools_load` runs each tool and skips without them.

They found, in their first run, what Open Watcom's builds never showed:
packed pages from another linker (ADR-0176), an LX file without an MZ stub, two fixup record forms misread, module names in lower case, imports by name from DLLs, and `DOS32TIB` as an absolute symbol, each fixed.
What still stops them is listed in `doc/TODOs.md` ("Ported software"): first, Far16 calls from 32-bit code.

