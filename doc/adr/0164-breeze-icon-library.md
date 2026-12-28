# ADR-0164: Breeze Icons as Warpine's icon library

- **Status:** Accepted (implemented 2026-12-05)
- **Date:** 2026-12-05
- **Extends:** ADR-0141 (the assets pack), ADR-0147 (Breeze icons and pointers)
- **Sources:** KDE's [Breeze Icons](https://github.com/KDE/breeze-icons) at commit `af0eb77aee33c6a1b0f9ab18133e8085bc018868` (LGPL-3.0-or-later), the same commit ADR-0147 pins; own design for the pack and the call

## Context

ADR-0147 took eight icons from Breeze Icons for the system icons (`SPTR_*`): the four message-box icons, file, several files, folder and program.
Warpine's own code and its applications need many more:
the Workplace Shell's drives, the desktop, devices and file types; the Text Editor's and the shell's toolbar and menu pictures.
Breeze Icons has them all, under a licence the GPL binary can carry.

The user chose, on 2026-12-05, from options laid out with their trade-offs:
- **the whole set**, not a chosen few;
- **as PNGs rendered ahead of time**, at 16 and 32 pels, with no SVG renderer added to Warpine;
- **for Warpine and its own applications**, by name, through a Warpine call. It is not part of the OS/2 API.

## Decision

1. **The pack.**
   `assets/src/breeze_library.py` renders every icon of the pinned Breeze Icons into `assets/icons/breeze.pack`, which `src/gui/icon_library.rs` embeds (`include_bytes!`).
   In numbers: 7,124 names, 6,335 images, 4.2 MB. The format is Warpine's own, little-endian:
   - `WRPICON1`, then the number of names and of images;
   - the name table, sorted by name: each name's offset and length, and its 16-pel and 32-pel image;
   - the image table: each PNG's offset and length;
   - then the names' bytes and the PNGs.
2. **Which source is drawn.**
   - **Names.** Breeze's alias links are followed, so every name Breeze has is found. When two categories have the same name, the first in a fixed order wins (places, mimetypes, devices, apps, status, actions, …).
   - **Sizes.** For each name and size, the source drawn nearest to it is used: the smallest of Breeze's size directories at or above the size, else the largest below it.
   - **Colour at 16 pels.** Breeze draws places, devices, mimetypes and apps at 16 pels as monochrome outlines, but in colour at 32 and above.
     For those categories the 16-pel image is drawn from a source of at least 32 pels, as ADR-0147 does for the system's mini icons.
3. **Sources and reproducibility.**
   `assets/src/breeze.sh` fetches the archive of the pinned commit (`assets/src/breeze-icons.tar.gz`, 3.5 MB, checked against `library-tarball` in `breeze.sha256`) and runs the generator; Inkscape renders the icons in one shell process.
   The archive is kept in the repository as the icons' preferred form (LGPL). The pack is reproducible: a second run gives the same bytes.
4. **In Warpine.** `icon_library::icon(name, cx)` decodes an icon when asked for. Every read of the pack is bounds-checked, though the pack is Warpine's own.
5. **For programs: `WrpLoadIcon(PCSZ pszName, ULONG cx) -> HPOINTER`** (WARPINE.11, declared in the SDK's `os2/warpine.h`):
   - It returns a new pointer, the icon with its hot spot in the middle, which the caller frees with `WinDestroyPointer`.
   - It serves 16 pels for `cx` up to 24, else 32; 0 means the system's icon size.
   - A name the library lacks gives NULLHANDLE and `PMERR_RESOURCE_NOT_FOUND`.
   - Open Watcom programs reach it by `DosQueryProcAddr`, as with the other WARPINE calls.
6. **The system icons stay.** `SPTR_*` keep ADR-0147's own files and manifest (`assets.rs`).

## Consequences

- The binary grows by about 4.2 MB, and the repository by the pack and the 3.5 MB source archive.
- Warpine's code and applications can use any Breeze icon by name at 16 or 32 pels, with no SVG rendering at run time.
- Other sizes need another render: ADR-0159's HiDPI scales will want 24, 48 or 64 pels; adding sizes is a change to the generator.
- `WinDrawPointer` draws a pel either fully or not at all, so an icon's anti-aliased edge pels come out solid when a program draws it that way.
- **Tests:**
  - `icon_library.rs`: the pack is sorted and decodes; icons are found by name at both sizes; a damaged pack is refused.
  - `samples/pm_icon_library_test`, 6 checks: `icon_library_gives_breeze_icons_by_name`; and `gui_icon_library_matches_golden`, a row of icons at 32 pels and one at 16.
- **Warpine's own (unverified):**
  - the pack format;
  - the order of categories, the source chosen for each size, and the colour sources at 16 pels;
  - `WrpLoadIcon` itself: its name, ordinal, size rule and error.

## Addendum (2026-12-05): the Workplace Shell's icons

The SDK's Workplace classes (`libwps`) take their icons from the library:
- **Folders** show `folder` (`M_WPFolder`'s `wpclsQueryIcon`), **the desktop** `user-desktop`, **the Drives folder** `computer`, **a disk** and **a root folder** `drive-harddisk`.
- **A data file** shows its type's icon, found by its extension in Warpine's table (`wrp_wps_file_icon_name` in `wpobject.c`:
  `.C` → `text-x-csrc`, `.TXT` → `text-plain`, `.PNG` → `image-png`, and about 45 more); an extension the table does not know keeps the class's icon.
- **An icon set on the object itself** (`wpSetIcon`) still wins.
- **Loaded once.** `wrp_wps_library_icon` loads each name once per process through `WrpLoadIcon` and keeps it, at most 64 names, falling back to the system pointer when the library lacks one.
- **Programs** keep `SPTR_PROGRAM`, the same Breeze drawing.
- **Tests:** `wps_object_test`'s library icon checks: the four class icons are 32 pels and differ; `.C`, `.TXT` and an unknown extension each have their own; a type's icon is made once; an icon set on the object wins (336 checks).
- **Warpine's own (unverified):** the extension table and which icon each class shows.

## Addendum (2026-12-05): types and the Text Editor

- **Data files by `.TYPE` first.** A data file's icon comes from its `.TYPE` before its extension:
  the first of its types that is one of the 18 predefined types of IBM's *Control Program Programming Guide* ("The .TYPE Standard Extended Attribute":
  `Plain Text`, `OS/2 Command File`, `DOS Command File`, `Executable`, `Metafile`, `Bit map`, `Icon`, `Binary Data`, `Dynamic Link Library`, `C Code`, `Pascal Code`, `BASIC Code`, `COBOL Code`, `FORTRAN Code`, `Assembler Code`, `Library`, `Resource File`, `Object Code`), compared with case significant as the guide says (`wrp_wps_type_icon_name` in `wpobject.c`).
  Types of no icon leave the extension's.
- **The Text Editor** shows `accessories-text-editor` in its system-menu button, loaded with `WrpLoadIcon` and set with `WM_SETICON`.
  It had no toolbar or menu pictures to take from the library; its toolbar (ADR-0148 addendum, 2026-12-09) now takes ten from it, and its File and Edit menus fourteen.
- **Tests:** `wps_object_test`'s check that a `.ZZZ` file typed `C Code` shows the `.C` icon and that an unknown type leaves a `.TXT` file's (337 checks); the `textedit_help` golden picture, with the icon.
- **Warpine's own (unverified):** the icon of each predefined type (BASIC, COBOL, assembler and resource files as generic text, metafiles as a generic image), the first predefined type winning, and the editor's icon.

## Addendum (2026-12-09): 64-pel renders for display scales

**Superseded the same day by [ADR-0177](0177-icons-rendered-on-demand.md)** for the library's icons: they are rendered from their SVG sources on demand, and `breeze-64.pack` is gone. The system icons' mini forms keep their 64-pel renders.

HiDPI step 5 (ADR-0159) draws the system icons from 64-pel renders at a display scale; the icon library's icons were still their pels enlarged.

- **A second pack**, `assets/icons/breeze-64.pack`:
  every name of the library at 64 pels, rendered by `breeze_library.py` with a size argument from the same pinned archive (the source Breeze draws nearest at or above 64, else its largest).
  It has the format of `breeze.pack`, with one image a name that both image numbers of its entry name, so the same reader opens it.
  It holds 3,247 images in 5.3 MB, embedded next to the 4.2 MB pack.
- **Every pointer the library makes carries its render** (`icon_library::pointer_image`, `PointerImage::hi`):
  `WrpLoadIcon` and a package's library icon (`WrpLoadPackageIcon`), at 16 pels too.
  Wherever a system icon's render is drawn (`WinDrawPointer` without options, icon buttons, containers, value sets, the chrome's icons), theirs is.
- **The system icons' mini forms** take their 32-pel form's render: they are drawn from the same colour source (ADR-0147 addendum).
- **24 and 48 pels are not made:** the 64-pel render, reduced smoothly, serves every scale up to 2 for a 32-pel icon and up to 4 for a 16-pel one.

**Warpine's own (unverified):** the one size 64; a second pack rather than a third image in each entry (the 16 / 32 pack and its readers stay as they are).

**Tests:**
`icon_library.rs`'s `every_icon_has_a_64_pel_render` (the same names, one image each at 64 pels, covering about what the 32-pel image does); `gui_icon_library_at_scale_two_matches_the_golden` (`pm_icon_library_scale2`:
both rows drawn from the renders), looked at in host pixels.
