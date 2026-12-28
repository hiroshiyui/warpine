# ADR-0004: Implement OS/2 from public documentation only (near-clean-room)

- **Status:** Accepted
- **Date:** 2026-03-18
- **Sources:** commit f42e7b0 ("establish near-clean-room engineering policy in CLAUDE.md"); `CLAUDE.md` (Engineering policy); `doc/TODOs.md` (Engineering Policy)

## Context

OS/2 is IBM's proprietary system. Using its binaries, ROMs or disassembled code would create legal risk and could taint Warpine's code.

## Decision

Warpine's API behaviour is derived from public documentation only:
IBM's programming references and the Developer Connection material (read through the EDM2 wiki), the OS/2 toolkit headers (Open Watcom's `h/os2`), and osFree / ReactOS references.
Warpine uses no IBM DLL binaries, no ROM dumps, and no disassembly of OS/2 system libraries.

- The primary test oracle is the observable behaviour of programs built with Open Watcom (ADR-0018).
- Where the public sources do not settle a behaviour, Warpine chooses one and records it as "unverified" in `doc/TODOs.md` and in the module's documentation.

## Consequences

- Some behaviour is Warpine's own choice until a public source confirms it; the unverified lists show where.
- Formats that IBM never documented are not reproduced byte for byte. Warpine uses its own format instead, for example for profiles (ADR-0017).
- Contributors must not add code or data derived from OS/2 binaries.

## Addendum (2026-11-28): spec-equivalent implementations

An API principle that follows from this policy, stated so that every component applies it alike.
Without IBM's binaries (`SOM.DLL`, `PMWIN.DLL` …), Warpine still implements an API as a functionally equivalent implementation of its public specification:
equivalent wherever the documents speak.

- **From the documents:**
  the documented functions, methods, structures, constants, behaviour and errors are implemented as written (the *Control Program* and *PM* references, the SOM Programming Guide and Reference, the Warp 4 Toolkit's headers and IDL, osFree's lists).
  Where they are silent, Warpine chooses, and marks the choice unverified (in its ADR and `doc/unverified.md`).
- **Source-level compatibility is the aim:**
  a program written to the documented API and built with Warpine's tools works; Open Watcom's samples, built from unchanged sources, are the oracle.
  The SOM kernel (ADR-0122 onward) is the model: built from the SOM books and headers, never from `SOM.DLL`.
- **What only a binary could tell is not reverse-engineered:**
  undocumented ordinals (SOM's above 47), private protocols (the apply-stub protocol of IBM-built SOM classes), undocumented control blocks and file formats.
  Each stays a blocker, or gets a Warpine-own design recorded in an ADR that names the compatibility given up (ADR-0123's own ordinals, ADR-0017's profiles).
- **A gap that needs only engineering is not a blocker:**
  when the documents describe the behaviour and only Warpine's architecture stands in the way, it is built (for example `somDispatchD`, ADR-0126 addendum, whose `double` result the host cannot return, done as SDK guest code).
