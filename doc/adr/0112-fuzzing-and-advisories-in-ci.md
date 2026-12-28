# ADR-0112: Fuzzing the parsers of untrusted input, and dependency advisories in CI

- **Status:** Accepted; amends ADR-0106 (the CI matrix) and ADR-0066 (pinned third-party inputs)
- **Date:** 2026-11-21
- **Sources:**
  - LLVM's libFuzzer documentation (options, corpus and artifact handling) and the `libfuzzer-sys` crate (0.4.13; MIT OR Apache-2.0, with libFuzzer under NCSA).
  - The flags `cargo-fuzz` passes to rustc (`-Cpasses=sancov-module`, the `-sanitizer-coverage-*` options, `-Zsanitizer=address`, `--cfg fuzzing`).
  - cargo-deny's documentation (`check advisories` against the RustSec database) and its release 0.19.4 with its published SHA-256.

## Context

The "Security Facilities" TODOs named two gaps:
- **No fuzzing.** Several parsers read input a hostile party controls:
  - the LX and NE loaders (a program or DLL file);
  - the desktop protocol (the desktop server decodes every program's packets, and each program the server's);
  - message files (ADR-0105).
- **No advisory check in CI.** Advisories in dependencies were checked only at release time. The pre-commit hook runs `cargo deny` for sources, bans and licences, which need no network.

## Decision

1. **`fuzz/`, a workspace of its own,** on the guest crates' dated nightly (`nightly-2026-11-15`). Warpine's build does not depend on it.
   - **The targets include Warpine's modules by `#[path]`** (Warpine has no library crate), as `os2msg` and `lx-link` include `msgfile.rs`:
     - `desktop_proto`: `ClientMsg` / `ServerMsg` decoders, and a decoded message must encode and decode to itself. Two small shims stand in for the constants and handle-slot helpers it takes from the loader;
     - `lx_parse` and `ne_parse`: the executable parsers;
     - `msgfile`: the file and bound-segment readers and the compiler; a parsed file must write back and parse to itself.
   - **Dependencies:** `libfuzzer-sys` pinned exactly, `log` at the version Warpine locks. Transitive crates are held at releases at least two weeks old (`cc` 1.11.1), and `fuzz/deny.toml` allows NCSA besides Warpine's licences.
   - **`fuzz/run.sh <target> [seconds] [corpus]`** builds with libFuzzer's coverage instrumentation and the address sanitizer (the flags `cargo-fuzz` uses, without `cargo-fuzz`) and runs the target.
   - **`fuzz/seed.sh`** seeds the executables and message files from the built samples.
   - Corpus and artifacts stay out of the repository.
2. **CI's watcom entry** (ADR-0106):
   - runs `cargo deny check` in full, advisories included, in the main workspace and in `fuzz/`;
   - then fuzzes each target for a minute (`FUZZ_SECONDS`).

   A crash fails the entry and prints its input as base64, since the workflow uses no third-party action to upload artifacts.
3. **The CI image** gains:
   - `cargo-deny` 0.19.4, its release binary checked against its SHA-256;
   - the fuzz toolchain, through rustup, which checks it against the channel manifest, with `rust-src`:
     it is also the Rust guest crates' toolchain, and once it is in the image `test_rust_hello` builds `samples/rust_hello` with `-Z build-std` instead of skipping.

   The image's tag names both.

## Warpine's choices (unverified)

- **A minute per target** in CI: enough to catch regressions in the shallow paths, not a substitute for long runs.
- **The shims** in `desktop_proto.rs` copy four constants and a helper; a change to those in Warpine needs the same change there (the fuzz build breaks only when a name changes, not a value).
- **cargo-deny 0.19.4,** the version the pre-commit hook already used, not the newest release (two days old at the time).

## Consequences

- **The first runs found three crashes, fixed with regression tests:**
  - `LxFile::parse` reserved capacity from the header's imported-module count, about 100 GB for a hostile file. Every capacity taken from an LX header is now bounded by what the file could hold (`lx.rs`).
  - `NeFile::parse` panicked on an alignment shift count of 64 or more. Counts of 32 or more are refused.
  - `parse_entry_table` panicked on a bundle header cut after its count, and on ordinals running past 65535. It now stops there.
- After the fixes, two minutes per target found nothing more: 16.7 million inputs for the desktop protocol, 249,000 for LX, 6.2 million for NE and 5.2 million for message files.
- **Later targets:** `os2rc` (resource scripts compiled in memory, reading no file:
  `compile_in_memory`) and `lx_link` (one input, its kind picked by the first byte, linked in memory with its debug companion: `link_in_memory`).
  Both include the tool's whole source by `#[path]`.
  The first `lx_link` run found an object whose section alignment of 2³¹ made the linker allocate 3.6 GB; alignments above 64 KB and common symbols above 256 MB are refused since.
  On the way, `seed.sh`'s `find -size -1M` turned out to match only empty files, so message files had never been seeded.
- **Later still:**
  `bitmap` fuzzes the bitmap codec, taken out of `pm_bitmap.rs` into `bitmap_codec.rs` so that it builds alone (two minutes, 1.9 million inputs, nothing found).
  A weekly workflow (`fuzz.yml`, `ci/matrix.sh fuzz`) runs every target for ten minutes, past the push CI's minute; since 2026-12-15 in four shares, a job each (`FUZZ_SHARD`), as 40 targets outgrew one job's three hours, and a share past its time budget (`FUZZ_BUDGET_MINUTES`) fails at once rather than at the timeout.
- A new advisory against a dependency turns CI red until it is fixed or written off in `deny.toml` with a reason.
- **Found after release:** the image first installed the nightly without `rust-src`.
  `test_rust_hello`, which had skipped for want of the toolchain, then failed in every matrix entry, from this change until it was fixed (v0.0.9 was released with CI red).
  The image's tag names the component, so a fixed image is built.
- **Found with it:** `cargo deny`'s advisory check, which CI had never reached, failed in the image:
  the release binary fetches the advisory database with `git`, which the image lacked.
  The image installs `git` from the dated Debian snapshot, and its tag carries a revision (`IMAGE_REVISION`) counted up when its package list changes.

## Addendum (2026-11-24): the resource parsers

`res_templates` fuzzes the parsers of the resources a running program hands Warpine — dialog templates, menu templates, accelerator tables, `RT_STRING` / `RT_MESSAGE` bundles and `PRESPARAMS` blocks — moved into `src/loader/res_templates.rs` so that they build alone (code page decoding and class-atom names come in as functions; the old modules re-export).
The menu parser now reads a byte slice instead of guest memory and stops nesting at `MAX_MENU_DEPTH` (16):
a hostile template could recurse into submenus once per 16 bytes. Two minutes, 1.76 million inputs, nothing found.

Later the same day `pointer` (the `RT_POINTER` decoder, `pointer_codec.rs`) and `wav` (the waveaudio device's WAV parser, `wav.rs`) followed, each taken out of its module the same way:
a minute each, 0.87 and 25.8 million inputs, nothing found.

## Addendum (2026-11-25): the files a program can write

Two parsers read files on drives a program can write, and had no target: `C:\CONFIG.SYS` and the `Prf*` profiles.
Their pure parts move into modules of their own, which the old ones re-export:
`config_sys_parse.rs` (the statements, the environment, the `THREADS=` limit; `config_sys.rs` keeps the read through the VFS) and `profile_text.rs` (the model and Warpine's text format; `profile.rs` keeps loading and saving).
`config_sys` checks the bounds (LIBPATH entries, one environment block, the limit's range); `profile` checks that a parsed profile written back parses to the same profile.
A minute each, 1.27 and 3.25 million inputs, nothing found; `seed.sh` writes a CONFIG.SYS and a profile.

Warpine reads no font or help file a program supplies (its fonts are built in, `GpiLoadFonts` is a stub, the Help Manager records a library's name only), so there is no such reader to fuzz yet.

## Addendum (2026-11-26): EA lists

`DosSetPathInfo` level 2 now sets extended attributes, so a program's `FEA2LIST` is parsed (`src/loader/ea_list.rs`, which builds alone).
The `fea2_list` target checks that parsing never panics, that every entry it gives fits inside `cbList` with a non-empty name without NULs, and that an error names an offset inside the list.
It ran 32 million inputs in 90 seconds without finding anything. `seed.sh` writes one list.

Later the same day the target grew with the level-3 queries:
the `GEA2LIST` they take (`parse_gea2_list`, the same checks) and the lists Warpine builds (`build_fea2_list` must parse back to the same entries and state its own length; `build_dena2` must stay in the room it is given).
15 million inputs in two minutes found nothing.

## Addendum (2026-11-26): Workplace setup strings

`WinCreateObject` and `WinSetObjectData` (ADR-0130) bring a parser of setup strings from the program (`KEY=value;…`, `^;` a semicolon) and the joining of queued strings, in `src/loader/wps_setup.rs`, which builds alone.
The `wps_setup` target's first byte splits the input into a key and a string.
It checks that scanning never panics, that an escaped value scans back, that the next queued item is still found and that a later occurrence wins, and that a title is always followed safely.
Within its first minute it found two problems:
- `append` took a value ending in an escaped `^;` for the end of an item, joining it to the next one;
- a value ending in `^` cannot be followed by another item at all, so `WinCreateObject` drops a title's trailing carets.

After the fixes it ran 1.79 million inputs in two minutes without finding anything. `seed.sh` writes one setup string.

## Addendum (2026-11-25): the resolver

The TCP/IP databases and resolver (v0.0.18) brought parsers of a DNS answer from the network, of the host's `/etc/hosts`, `/etc/networks` and `/etc/resolv.conf`, and of names and address strings from the program.
`resolver.rs` was already pure; the address and RFC 1035 name parsers move out of `tcpip_util.rs` into `inet_names.rs` so that both build alone.
The `resolver` target's first byte picks the input: a DNS message (every name in it expanded and skipped:
`dn_skipname` must agree with `dn_expand`, no name over 255 bytes), each of the three files (within their bounds), or a string (a packed name expands back to itself, a parsed address prints and parses back, a query is no answer).
In its first minute it found `expand_name` computing the length a name takes with `unwrap_or` / `get_or_insert`, whose argument is evaluated even when a pointer had already set it:
past a backward pointer it underflowed, a panic in debug builds.
With `unwrap_or_else` / `get_or_insert_with`, two minutes, 3.48 million inputs, nothing found; `seed.sh` writes one input of each kind.

## Addendum (2026-11-27): INF / HLP files

The INF / HLP reader (ADR-0132) parses files a program or a user supplies, so `src/loader/ipf_file.rs` builds alone and has an `ipf_file` target:
parsing the header and table of contents never panics, gives as many entries as the header names, and keeps each within its size byte.
`seed.sh` compiles Warpine's own `tests/ipf/book.ipf` with Open Watcom's `wipfc` as the seed. 24 million inputs in two minutes found nothing.

## Addendum (2026-12-01): the shared suballocation table

Shared suballocation pools (ADR-0133) keep their bookkeeping in a session file every process of the session writes, so the pure bookkeeping is its own module (`src/loader/suballoc_table.rs`, no I/O) with a `suballoc_table` target:
a table that parses encodes back to itself, stays under `MAX_SHARED_TABLE_BYTES`, and still does after the allocator's calls.
`seed.sh` writes a two-pool table as the seed. 20 million inputs in 90 seconds found nothing.

The Interface Repository file (ADR-0145) is read back by `somidl -u` when it updates one, so its reader (`src/somidl/ir.rs`, no I/O) has a `somir_file` target:
a file that reads writes back and reads again to the same records. Reading bounds the file (16 MB), every count by the words left and TypeCodes to 32 levels.
`seed.sh` copies the `.ir` files of the SDK and the samples. The `somidl` target now also builds and writes the records of what it parses.
165,600 inputs in 60 seconds found nothing.

## Addendum (2026-12-05): damaged modules through the loader

With packages (ADR-0165), modules a user downloads are ordinary input, and they go further than the parsers:
object allocation, page loading, fixups and registration. A libFuzzer target over the loader cannot include it by `#[path]` as the parser targets do:
the loader needs KVM's mock, the shared state and most of Warpine.
That needs Warpine split into a library and a binary, which is an architectural change for a later ADR (TODOs).

Until then a deterministic test stands in:
`damaged_modules_load_or_fail_without_a_panic` (`lx_loader.rs`) makes 3000 damaged copies each of `samples/dll_noinit/noinit.dll` and `samples/hello/hello.exe`.
Three in four changes fall in the loader and fixup tables, as random bytes or edge values (0, 1, 0x7F, 0xFFFF, 0x1_0000, 0x7FFF_FFFF, 0xFFFF_FFFE, 0xFFFF_FFFF).
Each copy loads into a mock loader, a fresh one every 100 copies, and the test holds that none panics. A panicking copy is kept in the temporary directory.
About a fifth of the DLLs load completely. A one-off run of 100,000 copies each found nothing. The 16-bit NE loader is not covered.


## Addendum (2026-12-08): LX fixups fuzzed

LX fixup application is a module without a `Loader` (`src/loader/lx_fixup.rs`, `apply_fixups(lx, bases, &impl FixupHost)`; the loader's part — imports, far16 / far32 selectors, guest writes — behind the `FixupHost` trait, implemented by `lx_loader.rs`), included by `#[path]` in the fuzz target `lx_fixup`.
The target parses an LX file as `lx_parse` does, places its objects at their base addresses or in tiles, and asserts that every write lies in an object and inside the 32-bit address space; `fuzz/seed.sh` copies the built MZ files into its corpus.
Writing it showed a fixup source on an object placed high could wrap past 4 GB, now refused.
The rest of the loader (page loading, DLL dependencies, NE fixups) still waits for Warpine as a library (`doc/TODOs.md`).

## Addendum (2026-12-13): PM's structures from programs, decoded pure (round five, P5)

- `pm_records.rs` gains pure decoders over bytes, each read from guest memory once by its caller (bounded to the documented size):
  `DRAGIMAGE` and its point arrays (`DrgDrag`; `DRAGTRANSFER` is only written, never parsed), `FONTDLG` (168 bytes) and `FILEDLG` (328 bytes) as the dialogs read them when they start, slider (`SLDCDATA`) and value-set (`VSCDATA`) control data, and `WinSetSysColors`' table (a count over `MAX_SYS_COLOR_DATA`, or bytes too few for it, refused).
  Valid input behaves as before; a `DRAGIMAGE` not wholly readable now counts as no image layer.
- The `pm_records` fuzz target feeds them after a selector byte: 20.2 M inputs in 5 minutes, nothing found. Tests:
  `pm_records`' `drag_images_decode_their_fields`, `dialog_records_decode_and_stop_at_their_fields`, `control_data_is_bounded`, `sys_color_tables_are_checked`.
- **Left:** container record chains.

## Addendum (2026-12-13): container chains, the last of PM's parsers (round six)

- The container's chains of a program's structures (`CM_INSERTRECORD`'s `RECORDCORE` / `MINIRECORDCORE` chain through `preccNextRecord`, `CM_INSERTDETAILFIELDINFO`'s `FIELDINFO` chain through `pNextFieldInfo`) were followed by a loop over guest memory, as given:
  a chain that looped back was inserted with records twice. They are now walked by `pm_structs::walk_chain`, a pure function over a word reader:
  at most `MAX_CNR_ITEMS`, the whole chain refused for a NULL link before the count, a structure met twice, an unreadable one or one whose `cb` is below its kind's size (the container's record size, `FIELDINFO`'s 32 bytes); the last structure's link is not read.
- The `pm_structs` fuzz target drives it over a fuzzed memory image (count, link offset, minimum `cb`, start, then the bytes); an accepted chain is the count asked, each item once, in memory and as large as asked.
- With this every parser of a PM structure a program hands Warpine is pure and fuzzed (`pm_records`, `pm_structs`).
## Addendum (2026-12-13): the whole loader before a module runs (round six, K1)

- **The gap:**
  the LX parser, the EXEPACK decoders and LX fixup application were fuzzed each on its own, but how the loader put them together (which page comes from where, a page read at most a page, a program's entry and objects checked,
  NE segments read and expanded, NE relocations and their chains, the modules a module depends on) lay inside `Loader::load` / `load_dll` and the 16-bit loader, tied to KVM and `SharedState`,
  and was reached only by `damaged_modules_load_or_fail_without_a_panic`.
- **The decision:** those steps are pure functions over the file's bytes:
  `src/loader/lx_image.rs` (`page_source`, `unpack_page`, `page_bytes`, `object_pages`, `object_extent`, `check_exe_objects`, `check_program_entry`, `modules_to_load`, `is_plain_module_name`, `OBJ_RESOURCE`) and `src/loader/ne_fixup.rs` (`ne_segment_size`, `ne_segment_bytes`, `ne_loaded_length`, and `apply_ne_fixups` behind an `NeFixupHost` trait, as `lx_fixup.rs` has `FixupHost`).
  The loader calls them, its behaviour unchanged; they name only `crate::lx` / `crate::ne`, their own copies of the constants they need (a test holds them to `constants.rs`) and `log`, so a fuzz target includes them by `#[path]`.
  One hardening came with it: a page's file offset is computed with checked arithmetic (a shift count from the file past 63 bits is refused, not wrapped).
- **The target `loader_image`** parses the input as WE, LX and NE:
  an LX or WE module's program checks, its objects placed where it asks when they fit the program area (else a 64 KB tile each), every page read into a sparse mock memory, its fixups applied there and its dependencies worked out; an NE module's segments read (iterated ones expanded) into their tiles and its relocations applied.
  Every byte written must lie in an object or segment.
  Seeded with the built samples (`fuzz/seed.sh`, 258 of them); two 5-minute runs (40 508 and 135 524 inputs) found nothing.
- **Left:** what runs once the module does (its DLLs' initialisation, `DosLoadModule` later) and resource objects' allocation (`doc/TODOs.md`).

## Addendum (2026-12-15): the session's last three tables, decoded pure (round seven K2)

The `session_records` target covered queue requests, thread-directory records, `/proc` stat lines and shared semaphore slots; three more files other processes of the session write were parsed inside modules that need the loader, so no target reached them.
Their codecs move into `session_records.rs`, unchanged in what they accept, with the loader's limits passed in where they are the loader's (`ArenaBounds`:
the arena's size, the flags a block may carry, the highest OS/2 process id; a package ID's longest for the queue table):

- **The shared-memory table** (`shmem`, ADR-0049):
  `ArenaBlock`, `ArenaTable` (`decode` / `encode`), the name codec; `shared_arena.rs` keeps what needs the loader (a block's guest address and page access, holding, sweeping) and reads tables through `ArenaTable::parse`, the decode with its own bounds.
- **The queue table** (`queues`, ADR-0172): `NamedQueue`, `parse_queue_table` / `format_queue_table` (`queue_remote.rs`'s `Named`, `parse_table`, `format_table`).
- **The tree table** (`trees`): `TreeLine`, `parse_tree_table` / `format_tree_table` (`session_threads.rs`).

The target decodes every input as each of the three and asserts that what it keeps encodes to bytes that decode to the same, within its bounds (blocks apart, in order, inside the arena, named once; at most `MAX_TABLE_QUEUES` queues and `MAX_TREE_LINES` lines).
Five minutes found nothing.

## Addendum (2026-12-19): the loader's tables at run time (round eleven K3)

- **The gap** (the 2026-12-13 addendum's "Left"):
  what the loader keeps once modules run (their handles, reference counts, the order their `_DLL_InitTerm` calls run in, their resources), and how `DosLoadModule` shapes the name it is given, lay in `managers.rs` and `lx_loader.rs` beside `SharedState`; no target reached them.
  And a resource's place was never checked:
  one reaching past its object was entered as it was, and its readers read past the object, or tried to read up to 4 GB at once.
- **The fix, first:**
  `lx_image::check_resources` refuses a module whose resource lies past its object's bytes (its virtual size or its pages, whichever is more) or names an object it does not have, before any memory is taken for it:
  a program does not start, a DLL fails with `ERROR_BAD_EXE_FORMAT`. Every built module of the samples, apps and SDK passes it (a unit test reads them all).
- **Pulled out:**
  `src/loader/module_table.rs` holds `DllManager`, `LoadedDll`, `ResourceManager` and the handle counter `next_free_handle`, unchanged in what they do and re-exported from `managers.rs`;
  `lx_image::module_request` gives what a module name asks for (a plain name searched for, with its module name and file, or an OS/2 path naming the module by its base name), used by `find_module_file`, `find_dll_path` and the 16-bit `load_ne_dll16` alike.
- **The target `loader_runtime`** runs a sequence of operations the input chooses (load a module by a name shaped through `module_request`, load it again, free it or a handle the input names, run the pending initialisations, look up an address, a resource or a name) on the tables beside a plain model, and after every step holds them to it:
  handles unique and from 0x1000, each module's count its loads minus its frees, a freed module gone with its path, resources and pending initialisation, the pending ones in load order, each once.
  It starts from nothing. `loader_image` also checks that a module passing `check_resources` has no resource past its object.
- **What it found** in its first minute:
  `.DLL` alone passed as a plain module name with an empty module name, and was searched for as the file `.DLL`; it is refused now.
  Its invariants also showed that a module freed before its `_DLL_InitTerm` ran left that call waiting, to run in freed objects; `decrement_refcount` drops it now.
  A module's count past `u32` saturates instead of overflowing.
- **Left:**
  two threads loading modules at once can take each other's pending initialisations, and load the same module twice (loads are not serialized; `doc/TODOs.md`); the initialisation calls themselves run guest code and stay with the integration tests.
- **The code review of round eleven** found what the refusal left out:
  a DLL a module imports that was found but refused was only logged, so the program started with its imports from it at 0.
  `load_dependencies` now fails the load, naming the module (a program does not start; `DosLoadModule` fails with the DLL's error); a DLL not found is still only logged.
  It also found `find_module_file` naming a plain `mydll.dll` with its `.DLL`, a second copy beside an imported `MYDLL`; it names it as `module_request` does now, and the fuzz target's model, which already did, holds the tables to the names a load really gives.

## Addendum 2026-12-19: the WE call boundary

- **The target `we_args`** (ADR-0213 addendum) fuzzes what shapes a WE call's arguments for the handlers:
  `we_args`, `narrow_values_fit`, `som_special_args` and `lower_address`, pulled out of `we_exec.rs` into `src/loader/we_args.rs`.
  The input chooses the registers, the stack's slots, the row's masks and whether the process has its pool; the values favour the bounds of each range `lower_address` tells apart.
  A pointer must come out as the address Warpine reaches it at, a refusal must name the argument that earned it, and no address past 4 GB may come out as its low half, as the pool's own addresses or as its tables.
  It starts from nothing. Its first minute (11 million runs) found nothing.
- **Left:** the structure conversion (`narrow` / `widen_back`) and the copies still sit in `we_exec.rs` with the loader and are not fuzzed.

## Addendum 2026-12-22: the page states of a program's memory

- **The target `page_map`** (round thirty-seven) fuzzes `src/loader/page_map.rs`:
  what `DosAllocMem`, `DosSetMem`, `DosQueryMem`, `DosFreeMem` and a page fault do to a program's page states, at 32-bit addresses and at a WE program's 64-bit ones.
  The input chooses the calls, their addresses, lengths and flags; a model keeps one state a unit of pages (a page to 4 GB), and every answer, the spans of page-table entries a change gives, the flush it asks for and the number of runs must be the model's.
  An error in this map would let a guest reach a page it gave back, or keep it from its own.
- **It found** that a run of reserved pages ended where decommitted ones began, though both are told with the same flags; fixed.
- **Left:** a thread's sparse stack (`allocate_stack`, `grow_stack`) is not driven by the target; its unit tests stand. The tables the changes are written to (`paging.rs`, `we_ext.rs`) are not fuzzed.
