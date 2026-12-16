# unscii-8

`unscii-8.hex`: the 8 × 8 face of viznut's unscii, version 2.1, from
<https://github.com/viznut/unscii> at commit
`257b4dfeb50651510fe8b9cf4f151a148a4490e4` (`fontfiles/unscii-8.hex`),
SHA-256 `03094f7fbab7085cf6a6b624cee61e47e71ce5d0c2f308c2f4436afdc17f776c`.

Licence, from the project's README: "You can consider it Public Domain (or
CC-0) except for the files derived from or containing parts of Roman
Czyborra's Unifont project (unifont.hex, hex2bdf.pl, unscii-16-full.*)";
this file is none of those.

`build.rs` takes its 8 × 8 entries (16 hex digits) for `VioGetFont`'s ROM
font of 8 × 8 cells (ADR-0012 addendum 2026-12-16).
