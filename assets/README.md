# Warpine's assets pack

The default icons, pointers and sounds Warpine shows and plays (ADR-0141).
Every file here is embedded in the `warpine` binary (`src/gui/assets.rs`,
`include_bytes!`); nothing is read from disk at run time.

## Licence

All files in this directory are Warpine's own work, licensed under the
[Creative Commons Attribution-ShareAlike 4.0 International](https://creativecommons.org/licenses/by-sa/4.0/)
licence (`LICENSES/CC-BY-SA-4.0.txt`), © the Warpine contributors. None is
taken, traced or derived from IBM's artwork; the look follows the OS/2 Warp 4
style only in spirit (ADR-0140).

Third-party files may join only under CC0, CC-BY 4.0 or CC-BY-SA 4.0, pinned
to a commit or a dated download with its SHA-256, and listed below with
their source.

## Files

| File | What it is | Made by |
|---|---|---|
| `icons/error.png` | `SPTR_ICONERROR`: a red disc with a white bar | `src/icons.py` |
| `icons/information.png` | `SPTR_ICONINFORMATION`: a white "i" on a blue disc | `src/icons.py` |
| `icons/question.png` | `SPTR_ICONQUESTION`: a white "?" on a blue disc | `src/icons.py` |
| `icons/warning.png` | `SPTR_ICONWARNING`: a black "!" on a yellow triangle | `src/icons.py` |
| `icons/file.png` | `SPTR_FILE`: a page with a folded corner | `src/icons.py` |
| `icons/multfile.png` | `SPTR_MULTFILE`: two pages | `src/icons.py` |
| `icons/folder.png` | `SPTR_FOLDER`: a tan folder with a tab | `src/icons.py` |
| `icons/program.png` | `SPTR_PROGRAM`, `SPTR_APPICON`: a window with a navy title bar | `src/icons.py` |

The icons are 32 × 32 RGBA PNGs whose pels are opaque or transparent.

## Changing them

Edit the drawing in `src/icons.py`, run `python3 assets/src/icons.py` from
the repository root (needs Pillow), look at the results at their real size,
and commit the script and the PNGs together. Golden GUI pictures that show
an icon change with it: `WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_`.
