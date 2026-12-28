# ADR-0176: Packed pages (EXEPACK) expanded on load, and written by lx-link

- **Status:** Accepted, implemented 2026-12-09
- **Date:** 2026-12-09
- **Amends:** the code review of 2026-12-03 (packed pages refused rather than loaded as garbage); ADR-0175 (two more references)
- **Sources:**
  - kStuff's LX interpreter, [`kLdrModLX.c`](https://github.com/VirtualMonitor/VirtualMonitor/blob/71d1bf9b1e7b392a7bd0c73dc217138dc5865651/src/libs/kStuff/kStuff/kLdr/kLdrModLX.c) by Knut St.
    Osmundsen (MIT): `kldrModLXDoIterDataUnpacking`, `kldrModLXDoIterData2Unpacking`, `kLdrModLXMemCopyW`.
  - icculus's 2ine, [`lx_loader.c`](https://github.com/icculus/2ine/blob/1ca194f39b6322d5c6cc1006616ed6a62f74c193/lx_loader.c) (zlib): `decompressIterated`, `decompressExePack2` (after lxlite 1.38), and NE's iterated segments.
  - Open Watcom's [`exeos2.h`](https://github.com/open-watcom/open-watcom-v2/blob/66f2a394f009f609b1ee29c62d268946ec8a5ce5/bld/watcom/h/exeos2.h): `SEG_ITERATED` (0x0008).
  - IBM's LX description, as `src/lx/header.rs` reads it: page flags 1 (iterated) and 5 (compressed).

## Context

LINK386's `/EXEPACK` and `/EXEPACK:2`, and lxlite, store an LX program's pages packed: page-map flag 1 for iterated data, flag 5 for compressed data.
Many existing OS/2 programs and DLLs are linked that way. Warpine refused them (`lx_loader.rs`, since the code review of 2026-12-03:
before that, they loaded as garbage).
NE programs have the iterated kind too, as segments flagged `SEG_ITERATED`, which the 16-bit loader still loaded as their records.

IBM's LX description names the flags but does not lay out the compressed records. Two readers do, both under licences compatible with Warpine's (ADR-0175): kStuff (MIT) and 2ine (zlib). They agree on the records and differ in a few details.

## Decision

`src/lx/exepack.rs` expands both kinds, for the LX loader (each packed page of a program or DLL into a whole page; `Loader::load_page`) and the NE loader (an iterated segment into its allocation size; `ne_segment_bytes`).
A record that would write past the page, read past the data or copy from before the page's start is refused, and the module does not load.

- **Iterated data:** records of a 16-bit count, a 16-bit length and that many bytes, repeated count times.
- **Compressed data:** the low two bits of each record's first byte give its kind:
  0 a literal (bits 2–7 its length) or, with those bits zero, a run (count, byte); 1 a short literal and a copy of 3–10 bytes from up to 511 back; 2 a copy of 3–6 bytes from up to 4095 back; 3 a literal of up to 15 bytes and a copy of up to 63 bytes from up to 4095 back.
- What a page's records leave is zero.

`lx-link --exepack 1|2` packs the pages of what it links, and `lx-link --repack IN -o OUT` those of an existing LX program or DLL (from any linker):
each page only where that makes it smaller, written over its stored bytes at the same offset.

## Warpine's choices (unverified)

- **Overlapping copies** are copied a byte at a time, so a copy from closer back than its length repeats what it wrote (2ine, for every kind).
  kStuff copies kind 1 with `memmove` and kinds 2 and 3 a word or a doubleword at a time; the results differ for kind 1 copies that overlap, and for kinds 2 and 3 from one byte back.
  - **Kind 1 checked** (2026-12-09) against the compressed pages of the tools in bitwiseworks' LIBCn 0.1.14 package (`emxexp.exe` and 17 others, packed by a linker other than Warpine's):
    they use overlapping kind 1 copies on most pages, and only the byte-at-a-time reading gives back whole jump tables (`fe ad 01 00` repeated, where `memmove` leaves zeros) and plain instructions.
    Kinds 2 and 3 from one byte back do not occur there and stay unverified.
- **The end:** a count of zero ends the data, in both formats (kStuff); 2ine reads on after a zero run of kind 0, and after a zero iterated count.
- **The packer** writes only what both readers expand alike: no kind 1, no copy from fewer than two bytes back. It drops a page's trailing zeros, and does not reclaim the space a packed page frees.
- Page flag 8, which lxlite lists and 2ine notes as unknown, stays refused.

## Consequences

- Programs and DLLs linked with `/EXEPACK` or `/EXEPACK:2` load; a broken packed page ends the load with a message rather than running garbage.
- The tools of LIBCn's package are packed programs from outside Warpine: their pages expand as described above (move 6 of the run of 2026-12-09 pins them as regression inputs).
- The decoders are fuzzed (`lx_exepack`): no input panics or writes past its page, and any page packed by the packers expands to itself.
- `samples/exepack_test` (8 checks) and its DLL run as Open Watcom linked them and packed both ways (`packed_pages_load_as_they_were_linked`).
  No program packed by IBM's LINK386 or by lxlite is among the tests; what is checked against real packed files is said above.
