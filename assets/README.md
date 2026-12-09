# Warpine's assets pack

The default icons, pointers and sounds Warpine shows and plays (ADR-0141),
and its built-in help library (ADR-0143).
Every file here is embedded in the `warpine` binary (`src/gui/assets.rs`,
`include_bytes!`); nothing is read from disk at run time.

## Licence

- **Icons and pointers** (`icons/`, `pointers/`, and their SVG sources in
  `src/breeze/`): KDE's Breeze (ADR-0147) — the icons from
  [Breeze Icons](https://github.com/KDE/breeze-icons) (commit
  `af0eb77aee33c6a1b0f9ab18133e8085bc018868`, © Uri Herrera and others), the
  pointers from [Breeze's cursors](https://github.com/KDE/breeze/tree/master/cursors)
  (commit `5948fd752e312674712b985109cd902d4752d7ee`, © the KDE Visual Design
  Group and others), both under the GNU Lesser General Public License,
  version 3 or later (`LICENSES/LGPL-3.0-or-later.txt`; it adds to the GPL,
  the repository's `LICENSE`). `src/breeze.sh` fetches the sources (checked
  against `src/breeze.sha256`) and renders the PNGs with Inkscape, unchanged
  but for the size.
- **The icon library** (`icons/breeze.pack`, ADR-0164): every icon of the
  same Breeze Icons commit at 16 and 32 pels, under the same licence. Its
  source is the commit's archive, kept whole in `src/breeze-icons.tar.gz`
  (checked against `library-tarball` in `src/breeze.sha256`).
  `src/breeze_library.py` renders it (called by `src/breeze.sh`).
- **Everything else** (the sounds, the help library and the scripts' own
  work): Warpine's own, under the
  [Creative Commons Attribution-ShareAlike 4.0 International](https://creativecommons.org/licenses/by-sa/4.0/)
  licence (`LICENSES/CC-BY-SA-4.0.txt`), © the Warpine contributors.

Nothing here is taken, traced or derived from IBM's artwork. Third-party files
join only under a licence the GPL-3.0-or-later binary can carry (CC0, CC-BY,
CC-BY-SA 4.0, LGPL-3.0-or-later), pinned to a commit or a dated download with
its SHA-256, and listed below with their source.

## Files

| File | What it is | Made by |
|---|---|---|
| `icons/error.png` | `SPTR_ICONERROR`: Breeze `status/64/dialog-error` | `src/breeze.sh` |
| `icons/information.png` | `SPTR_ICONINFORMATION`: Breeze `status/64/dialog-information` | `src/breeze.sh` |
| `icons/question.png` | `SPTR_ICONQUESTION`: Breeze `status/64/dialog-question` | `src/breeze.sh` |
| `icons/warning.png` | `SPTR_ICONWARNING`: Breeze `status/64/dialog-warning` | `src/breeze.sh` |
| `icons/file.png` | `SPTR_FILE`: Breeze `mimetypes/32/text-plain` (`text-x-generic`) | `src/breeze.sh` |
| `icons/multfile.png` | `SPTR_MULTFILE`: Breeze `actions/22/document-multiple` (`edit-copy`) | `src/breeze.sh` |
| `icons/breeze.pack` | The icon library (ADR-0164): every Breeze Icons name, 16 and 32 pels | `src/breeze_library.py` |
| `icons/folder.png` | `SPTR_FOLDER`: Breeze `places/32/folder` | `src/breeze.sh` |
| `icons/program.png` | `SPTR_PROGRAM`, `SPTR_APPICON`: Breeze `mimetypes/32/application-x-executable` | `src/breeze.sh` |
| `icons/16/*.png` | The same icons at 16 × 16 (mini icons): Breeze `status/16/dialog-*` (`data-*`); file, several files, folder and program rendered from their 32-pel SVGs | `src/breeze.sh` |
| `icons/64/*.png` | The same icons at 64 × 64 with their alpha, drawn in place of the 32-pel ones by a window at a display scale (HiDPI step 5, ADR-0159): rendered from the same SVGs | `src/breeze.sh` |
| `pointers/arrow.png` | `SPTR_ARROW`: Breeze cursor `default`, hot spot (4, 4) | `src/breeze.sh` |
| `pointers/text.png` | `SPTR_TEXT`: Breeze cursor `text` | `src/breeze.sh` |
| `pointers/wait.png`, `wait-02.png` … `wait-23.png` | `SPTR_WAIT`: Breeze cursor `wait`, its 23 frames, shown in turn every 30 ms | `src/breeze.sh` |
| `pointers/move.png` | `SPTR_MOVE`, `SPTR_SIZE`: Breeze cursor `size_all` (`fleur`) | `src/breeze.sh` |
| `pointers/sizewe.png`, `sizens.png`, `sizenwse.png`, `sizenesw.png` | `SPTR_SIZEWE`, `SPTR_SIZENS`, `SPTR_SIZENWSE`, `SPTR_SIZENESW`: Breeze cursors `size_hor`, `size_ver`, `size_fdiag`, `size_bdiag` | `src/breeze.sh` |
| `pointers/illegal.png` | `SPTR_ILLEGAL`: Breeze cursor `not-allowed` | `src/breeze.sh` |
| `sounds/warning.wav` | `WA_WARNING`: two chimes falling a fourth | `src/sounds.py` |
| `sounds/note.wav` | `WA_NOTE`: one bright chime | `src/sounds.py` |
| `sounds/error.wav` | `WA_ERROR`: two low tones | `src/sounds.py` |
| `help/wphelp.ipf` | `WPHELP.HLP`'s source: the Workplace classes' help panels (100–140), our own text | written by hand |
| `help/wphelp.hlp` | `WPHELP.HLP`, the built-in help library | `src/help.sh` (Open Watcom's `wipfc`; a test checks it matches its source) |

The icons are 32 × 32 RGBA PNGs whose pels are opaque or transparent. The
pointers are 32 × 32 RGBA PNGs with their alpha; each one's hot spot is in
`src/gui/assets.rs`'s manifest (the centre, (15, 15), but the arrow's tip).
The sounds are 16-bit mono PCM WAVs at 22 050 Hz, under half a second.

## Changing them

Icons and pointers come from Breeze: to take another Breeze file or a newer
commit, change `src/breeze.sh` (the commits, the paths) and its SHA-256s in
`src/breeze.sha256`, run `sh assets/src/breeze.sh` from the repository root
(it needs curl and Inkscape; it prints the pointers' hot spots for
`src/gui/assets.rs`), look at the results at their real size, and commit the sources, the hashes and the PNGs together. A sound: edit
`src/sounds.py` and run `python3 assets/src/sounds.py`. Golden GUI pictures that show
an icon change with it: `WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_`.
