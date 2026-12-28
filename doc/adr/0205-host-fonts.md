# ADR-0205: The host's fonts offered to PM programs

- **Status:** Accepted
- **Date:** 2026-12-16
- **Amends:** ADR-0012 (PM text in IBM Plex): other families come from the host. ADR-0119 still holds: they are read with `skrifa`.

## Context

Every PM face was one of the embedded IBM Plex families (ADR-0012). A program asking for a face by name ("DejaVu Sans") got Plex Sans.
`GpiQueryFonts` reported one font and returned 1, but its contract is different.
The PM Reference says `plReqFonts` comes back as the count of fonts returned, and the result is the count *not* returned.
The host has fonts that users want to see in their programs, and Linux finds them through fontconfig.

## Decision

1. **Where.** Warpine reads fontconfig's default font directories itself:
   `/usr/share/fonts`, `/usr/local/share/fonts`, `$XDG_DATA_HOME/fonts` (else `~/.local/share/fonts`) and `~/.fonts`, as the host's `/etc/fonts/fonts.conf` names them.
   It links no libfontconfig and reads no fontconfig file, so the directories a user adds in their own configuration are not seen.
   - `WARPINE_HOST_FONTS=off` offers no host fonts; the tests pin it.
   - `WARPINE_HOST_FONT_DIRS` names other directories (`:` between them), a test aid.
2. **When.** The directories are indexed once per process, the first time a program names a face that is not Warpine's own or lists the fonts.
   - The walk is bounded: 8 levels deep, 16384 entries, 4096 faces.
     The user's own directories are walked first, so past the bounds the system's fonts are left out, not theirs.
     Only `.ttf`, `.otf`, `.ttc` and `.otc` files of at most 64 MB are taken.
   - Each file gives its faces through a small reader of Warpine's own (`src/gui/sfnt_names.rs`).
     It reads the table directory (a collection's too, up to 64 faces) and only the `name`, `OS/2` and `post` tables, by positioned reads.
     It needs `cmap` and outlines (`glyf`, `CFF ` or `CFF2`).
   - A family's name is the family of at most four styles (name ID 1), as OS/2's face names are, else the typographic family (ID 16).
     A typographic family (Noto Sans) holds Condensed, Black and other faces that an OS/2 program could not tell apart (code review of group D).
     Windows' US English is taken first, then another Windows language, then Macintosh Roman.
     Only printable ASCII names of at most 31 bytes are kept, as an OS/2 face name holds 31 bytes and its NUL.
     Bold and italic come from `OS/2`, else from the subfamily's words; fixed pitch comes from `post`.
     Of a family's faces of one style, the one of the normal width (`usWidthClass` 5) nearest weight 400, or 700 for bold, is drawn.
   - The reader is fuzzed as `host_font`.
3. **Drawing.** A face's file is read whole only when text is first drawn in it.
   It is kept for the process's life, as the embedded faces are, with at most 512 MB for all host faces together; it is then parsed by `skrifa` (`Face::from_index`), which refuses a face without an em or a height.
   - The file is opened once, and read no further than its size then. The budget taken for a file that does not load is given back.
   - A face that cannot be read draws in IBM Plex of the family's pitch (Mono for a fixed one), which its `FONTMETRICS` reports.
   - Host faces are unhinted, as the CJK faces are.
   - A family is `FontFamily::Host(n)`: its index among the families, which are sorted by name.
4. **Names.** A face name picks a host family only when it is that family's name, optionally followed by style words ("Family Bold Italic").
   - OS/2's own faces and the PostScript names Warpine aliases (Helv, Tms Rmn, Courier, System Proportional, Times New Roman, Arial …) and IBM Plex's own names always stay Plex.
     So no program's look depends on the host's fonts, and these names never cost a walk.
5. **Listing.**
   - `GpiQueryFonts` lists IBM Plex Mono, Sans and Serif, then the host's families, each once at the system size, numbered by `lMatch` from 1. It follows the PM Reference's counts.
   - A host family whose name stays Plex (an installed IBM Plex, Arial …) is not listed, as a program could not choose it.
   - Listing reads no font file whole: a face not drawn yet lists IBM Plex's metrics of its pitch (unverified; code review of group D: listing every font read each file, up to the budget).
   - A face name selects its family ("Helv" gives IBM Plex Sans). A name Warpine only falls back for gives none. `QF_PRIVATE` alone gives none (Warpine loads no private fonts).
   - `FONTMETRICS` now carries `fsType`'s `FM_TYPE_FIXED`, `fsDefn`'s `FM_DEFN_OUTLINE`, `fsSelection` and the weight.
   - The font dialog offers the host's families after Plex's.
6. **Sandbox.** The user's font directories are read-only in a process's Landlock policy. The system's are under `/usr`, read already. A package's process gets the system's alone, so the user's own fonts stay out of its namespace.

## Alternatives considered

- **libfontconfig, or running `fc-list`.** fontconfig would add the user's configured directories and aliases. But it would be a C library in every process, or a host program run before the sandbox; Warpine runs none.
- **Reading every file whole to index it.** `skrifa` needs a font in memory. Large CJK collections would make the first lookup read hundreds of megabytes.
- **An index cached on disk.** It would be faster at later starts, but it is one more file to keep right. A process walks only when a program asks.

## Consequences

- A program may name any installed font by its family name, and `GpiQueryFonts` and the font dialog show them.
- The font index is per process: a desktop server or another program sees the same fonts only because it reads the same directories.
- Fonts that only fontconfig's configuration adds (other directories, aliases, substitutions) are not offered.
- Non-ASCII family names and names longer than 31 bytes are left out.

## Addendum 2026-12-17: fontconfig's directories and a listing per face (round nine D1)

The decision read no fontconfig file.
Warpine now also reads the host's configuration (`FONTCONFIG_FILE`, else `/etc/fonts/fonts.conf`) for the directories it names, with its own bounded reader (`src/gui/fontconfig_conf.rs`, fuzzed as `fontconfig_conf`), still linking no libfontconfig:

- only `<dir>` and `<include>` are read, as `fonts-conf(5)` documents them:
  `prefix="xdg"` (`XDG_DATA_HOME` for a directory, `XDG_CONFIG_HOME` for an include), `"relative"` against the file's directory, `"default"` / `"cwd"` / none against it for an include, and for a directory against the current directory as fontconfig takes it, which Warpine has none of, so such a relative `<dir>` is left out (code review 2026-12-17), `~` the home;
  an included directory gives its files that start with a digit and end in `.conf`, sorted (at most 256);
- comments, processing instructions, a DOCTYPE and the five entities and numeric references are understood; anything else ends a file's reading where it stands, keeping what came before (Warpine's own, unverified);
- bounds: a file of at most 256 KB, read through a bound; 128 files; 8 levels of includes, each file once; 64 directories, absolute ones only;
- the configuration is read once, at the first call of `host_fonts::directories`, which the sandbox's policy makes before it closes, so the directories it names are granted read and the index walks the same ones later.
  A directory too wide to grant is left out (`fontconfig_conf::acceptable_dir`, code review 2026-12-17):
  `/`, one holding the home directory, a path with `..`, and anything under `/proc`, `/sys`, `/dev`, `/run` or `/etc`, so a configuration naming `~` or `/` does not open the user's files to every program; the order is the user's directories, the configured ones, then fontconfig's default system directories.
  `WARPINE_HOST_FONT_DIRS` still replaces them all, and no configuration is read then; unit tests read none.

`GpiQueryFonts` lists a host family once per style it has faces of (regular, italic, bold, bold italic), each with its own `lMatch`:
the regular face by the family's name, the others with " Bold", " Italic" or " Bold Italic" after it when that fits FONTMETRICS' 32 bytes (Warpine's own naming, unverified), `szFamilyname` the family's and `fsSelection` the style; such a name chooses that face (`GpiCreateLogFont`, `GpiQueryFonts` by name).
IBM Plex's families stay one entry each.
