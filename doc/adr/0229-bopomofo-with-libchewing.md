# ADR-0229: Bopomofo with libchewing

## Status

Accepted (2026-12-24)

## Context

ADR-0215 stage 6 asks for a first engine with a dictionary, and the maintainer chose Bopomofo (Zhuyin) by libchewing, at its commit of today, which their own Guileless Bopomofo uses as it is.
libchewing is written in Rust, forbids `unsafe` in its own code, and is LGPL-2.1-or-later (one file, `editor/keybind.rs`, GPL-3.0-or-later), which fits Warpine's licence (ADR-0175).
Its data is a word list (LGPL-2.1) and a language model (CC BY 4.0).

Two things stand in the way. It uses Rust's `std`, and Warpine's guest targets have `core` and `alloc` only. And its data, 9 MB built from 39 MB of sources, is too much to keep in Warpine's repository for a part that not everybody uses.

## Decision

1. **The engine is `apps/bopomofo`**, a WE DLL and a package like the others: Warpine's own glue over libchewing's editor. Keys become its events, its state becomes the engine's answer.
2. **`crates/std-subset` is the part of `std` that needs no system**:
   `core` and `alloc` under `std`'s names, `alloc::io`'s traits, and the few methods of `f64` a library has needed.
   The library in it is named `std`, so a ported library keeps its `use std::…` lines. Files, clocks, processes and the environment are absent on purpose:
   a library that reaches for one does not build.
3. **libchewing is fetched, not copied:**
   `vendor/setup_chewing.sh` takes two repositories at full commit SHAs, checks the language model and a crate by SHA-256, applies Warpine's patches (`vendor/chewing-port/`) and builds the data with libchewing's own tool.
   The files built are checked by SHA-256 too, so every host has the same dictionary. Without it, `make package` skips the engine and says why.
4. **The patch only takes away:** what opens files, and saving by itself. The engine reads its data beside it and saves what was learned.
5. **Taiwan's Ministry of Education word list**, in the same repository, is not used: CC BY-ND does not allow a changed form.
6. **What is learned** is one file in the engine's private folder (ADR-0227), `LEARNED.DAT`, written whole under another name and then renamed.
   A checksum stands before libchewing's data, as its readers believe the counts they find:
   a damaged file is as nothing learned, instead of an engine that ends at every start.
7. **Settings of the editor**, Warpine's choice (unverified):
   the DaChen keyboard; ten candidates a page, taken by `1`–`0`; Space and Down offer the words that end with the character behind the cursor, at the end of the text with the last one; the numeric keypad types digits; Esc gives up all that is composed; past forty syllables the first words are typed.
   Keys that would type themselves with nothing composed go to the program.

**Twelve factors:**
the dependency is declared exactly and fetched, never assumed on the host ([dependencies](https://12factor.net/dependencies)); fetching and building the dictionary is a step before the package is made, and running it needs neither the net nor a compiler ([build, release, run](https://12factor.net/build-release-run)).

## Alternatives not taken

- **A full `std` for the guest targets:** the right thing one day, but it is a port of its own; the pinned nightly's `std` does not build for a target without a system.
- **libchewing's C interface with the SDK's C library:** the same Rust underneath, with `unsafe` between.
- **The compiled data in the repository:** 9 MB again at every change of the dictionary, in a form nobody can review.
- **An engine of Warpine's own over the word list:** without the language model it would choose worse (libchewing's figures: 92.5 % of sentences right by single words, 97.0 % with word pairs).

## Consequences

- Building the engine's package needs the net once, and a few minutes.
- CI fetches from codeberg.org in one job (`own-builds`). Since 2026-12-27 it keeps what it fetched between runs (ADR-0106 addendum), so the job fails only when that site is down and nothing is kept.
- A newer libchewing means new commits, new digests, and a look at the patch.
- `std-subset` will grow with the next ported library.

Sources: https://codeberg.org/chewing/libchewing at `8534735b`, https://codeberg.org/chewing/libchewing-data at `8875689e`, both read 2026-12-24.
