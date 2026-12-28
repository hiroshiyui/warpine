# ADR-0241: Japanese with Mozc's dictionary and an engine of our own

## Status

Accepted (2026-12-27)

## Context

ADR-0215 stage 6 asks for Japanese.
The maintainer chose Mozc, the open part of Google Japanese Input, to be tried first, and the older Anthy if porting Mozc takes too much effort.
This records the trial (round seventy-eight) and what it decided.

**Licences** (each file taken is named in `vendor/setup_mozc.sh`):

| What | Licence | Fits GPL-3.0-or-later |
|---|---|---|
| Mozc's code, rules, tables of letters, single characters and signs | BSD-3-Clause, © Google Inc. | yes |
| Its open dictionary: the words of IPAdic | NAIST's own (use, change and distribution permitted, its notice kept), with ICOT's terms (its "NO WARRANTY" part goes with every copy) | carried as data with their notices, as Linux distributions carry IPAdic |
| … names from the Okinawa dictionary; words added by Google | public domain; BSD-3-Clause | yes |
| Abseil, Protocol Buffers, which Mozc's code needs | Apache-2.0; BSD-3-Clause | yes |
| Anthy (anthy-unicode); its dictionary (cannadic) | LGPL-2.1; the GPL without a version, so any (section 9 of version 2) | yes |

**What the code needs.** Counted from what each file includes, at the commit named below:

- The whole engine is 134 C++ files of Mozc's, 83,000 lines, and on top of them Abseil and the runtime of Protocol Buffers with the code its compiler writes.
  The converter alone (`immutable_converter.cc`) still draws in 74 files, 48,000 lines, and 51 headers of Abseil.
- Warpine's C++ library for WE programs is built without threads, localization, wide characters, a file system and a steady clock, at C++17.
  Mozc wants C++20 and all of these but wide characters:
  Abseil alone names `<ostream>` in 54 files and `<sstream>` in 10, and its locks and clocks sit on threads.
- Compiled so (clang, the flags of WE programs), 42 of Abseil's 158 source files pass, with C++17 or C++20. Most of the rest stop at the first header that includes `<ostream>`, and 12 at `<pthread.h>`. Mozc's own files come after that.
- Nothing of that is about Japanese: it is logging, locks, files, flags and messages between Mozc's processes, for which Warpine has its own.

**What converts.** The conversion itself is small:
the cheapest way through a lattice of words, by costs that lie in the dictionary, and the next best ways for each phrase. What makes it good is the data:
1.28 million words, and the costs of 2,672 classes of words beside each other.

**The trial.**
That conversion, written again in 600 lines of Rust, was run on Mozc's own list of sentences (`evaluation.tsv`), which says for each what Mozc makes of it.
Of the 614 that convert a whole reading, 572 came out the same at the first run, letter by letter, in 0.12 ms each.
With words that belong together (Mozc's list of 40, which comes from the same sentences) and the width of digits set aside, it is 587.
Of the 307 for which the list names one right text, 234 are right; by Mozc it is 232.

## Decision

1. **Mozc's data are taken, its code is not ported.** `apps/japanese` is an engine of Warpine's own in Rust, without `unsafe`, as Pinyin's is (ADR-0230):
   a WE DLL and a package.
   Its conversion follows Mozc's lattice, phrase ends and search for the next best step by step (`convert.rs` names the files), so Mozc's licence goes with it.
   Of Mozc's rules for dropping what nobody would choose it has those for signs, for verb forms (`書います`) and for the cost, not those for odd compounds, numbers and names.
2. **Anthy is not taken.** It would need a port as well, and its dictionary is a fifth of the size and of 2007.
3. **The data are fetched, not copied** (`vendor/setup_mozc.sh`):
   24 files of one commit by SHA-256, 97 MB, packed into one file of 48 MB by a program in the standard library alone (`apps/japanese/dictionary/pack.rs`), whose result has a SHA-256 too.
   The package has 17 MB. Without them the engine is skipped, and the build says so.

**Twelve factors:** the data are declared by commit and digest ([dependencies](https://12factor.net/dependencies)), and packing is a step before the engine is built ([build, release, run](https://12factor.net/build-release-run)).

## Alternatives not taken

- **Mozc's engine as it is:** the C++ library would have to grow threads, streams and a file system first. That is worth doing for programs some day, not for an engine that uses none of it.
- **Mozc's process on the host, asked over its socket:** ADR-0215 keeps input methods inside Warpine.
- **Its converter with small stand-ins for Abseil and Protocol Buffers:** the types of both are in every signature, so each newer Mozc would be ported again.

## Consequences

- Newer dictionaries of Mozc's come by a new commit and new digests. The sentences say at once whether the conversion still does what Mozc's does.
- What Mozc has beside its conversion is not there: suggestions while typing, words of the user's own, dates and sums, corrections of slips.
- The engine keeps 48 MB in memory while it is in use.

Sources:
https://github.com/google/mozc at `83e3c2bc7dd937cdfaeefc12dffce68a1e4a58bb` (converter/, data/), https://github.com/abseil/abseil-cpp at 20260107.1, https://github.com/protocolbuffers/protobuf at v37.0, https://github.com/fujiwarat/anthy-unicode at `fc2260cf60100bb868c20f7ca493e8c2e01dcf11`, all read 2026-12-27.
