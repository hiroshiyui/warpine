# ADR-0141: A default assets pack (icons, pointers, sounds)

- **Status:** Accepted; the icons and pointers and the third-party licence rule superseded by [ADR-0147](0147-breeze-icons-and-pointers.md)
- **Date:** 2026-12-02
- **Sources:** the PM Reference:
  `WinQuerySysPointer`'s `SPTR_*` system pointers and icons, `WinAlarm`'s `WA_WARNING` / `WA_NOTE` / `WA_ERROR` and the `SV_ALARM` system value; the Workplace Shell Programming Reference:
  `wpclsQueryIcon`, `SPTR_FOLDER` / `SPTR_FILE` / `SPTR_PROGRAM` as class icons

## Context

Warpine has no artwork of its own.
The system icons (`SPTR_ICONINFORMATION` …, `SPTR_FOLDER`, `SPTR_FILE`, `SPTR_PROGRAM`) are drawn by code as small pixel maps (`pm_msgbox.rs`'s `icon_pels`); the system pointers become the nearest SDL system cursor, so the arrow, I-beam and size pointers look like the host's and differ between hosts (`src/gui/pointer.rs`); `WinAlarm` is silent.
Now that the Workplace Shell shows folders, files and programs in icon views, and message boxes and dialogs carry icons, drawing more of them in code does not scale, and the pointers' host look breaks the same-everywhere rendering the embedded IBM Plex fonts give text.

IBM's own icons, pointers and sounds are proprietary and are not used, copied, traced or derived from (ADR-0004); the look follows the public OS/2 Warp 4 style only in spirit, as the frame controls do (ADR-0140).

## Decision

- **One assets tree**, `assets/`:
  `icons/` (each system icon at 32 × 32 and 16 × 16), `pointers/` (each `SPTR_*` pointer at 32 × 32 with its hot spot), `sounds/` (the alarms); `assets/README.md` lists every file with its source and licence, and `assets/LICENSES/` holds the licence texts.
  README's Sources names them.
- **The first pack is Warpine's own**: the icons and pointers are drawn for Warpine, and the alarm sounds are made for it (synthesized, committed as WAVs with the script that makes them); no third-party artwork in it.
- **Licences**:
  Warpine's own artwork under CC-BY-SA 4.0 (one-way compatible with GPL-3.0); third-party artwork only under CC0, CC-BY 4.0 or CC-BY-SA 4.0, copied from a pinned commit or dated download with its SHA-256 (as `vendor/ibm-plex`), never from a set that imitates IBM's.
- **Formats**: icons and pointers as PNG (RGBA), sounds as RIFF WAVE PCM (16-bit, 22 050 Hz, mono). A manifest in Rust (`src/gui/assets.rs`) names each file, its `SPTR_*` or `WA_*` value and a pointer's hot spot.
- **Embedded, not read from disk**:
  `include_bytes!` puts every file in the binary, as the fonts are, so the sandbox (ADR-0111) gains no host path and every host renders alike.
  PNGs are decoded once, at first use, by the `png` crate (pure Rust; `deny.toml`'s licences allow it); only embedded, trusted data reaches it.
  The WAVs go through the existing WAV reader and `audio.rs`.
- **Use**:
  - `WinQuerySysPointer`'s icons and the class icons come from the pack; the code-drawn pixel maps are removed;
  - the system pointers become SDL colour cursors from the pack (the path resource pointers already take), SDL's system cursors kept only as the fallback when a colour cursor cannot be made;
  - `WinAlarm` plays its sound when `SV_ALARM` is on and audio is available; silent under `WARPINE_HEADLESS` and on the dummy audio driver.
- **Not now**: user-chosen themes or sound schemes (a later ADR: a pack directory on drive C, read through the VFS), animated pointers, icons larger than 32 × 32.

## Consequences

- Every host shows the same pointers and icons; a Workplace Shell desktop looks complete without per-icon drawing code.
- Golden GUI pictures that show system icons or pointers change once, when the pack lands (`WARPINE_UPDATE_GOLDEN=1`).
- A new crate (`png`) and a few hundred kilobytes in the binary.
- Artwork has to be made by the project: the first pack is small (the 4 message-box icons, folder, file, program, the 10 or so `SPTR_*` pointers, 3 sounds), and each later icon is a file and a manifest line.

## Addendum (2026-12-02): the icons

The first step brings the icons:
the message-box icons and the file, files, folder and program icons (`SPTR_APPICON` the program's), drawn by `assets/src/icons.py` (Pillow, shapes at eight times the size, scaled down) and committed with the script.
They are 32 × 32 only: nothing shows a 16 × 16 system icon yet, so the small size comes with its first user.
Pels stay opaque or transparent (alpha at least half), as the icon pels the loader draws are.
`warpine --licenses` carries the pack's notice with the licence's address; the full text is in `assets/LICENSES/`.

## Addendum (2026-12-02): the pointers

The second step brings the pointers:
the arrow, I-beam, hourglass (Warpine's own wait pointer), move and the four sizing arrows and the illegal pointer, drawn by `assets/src/pointers.py` as white shapes with black outlines and kept with their alpha.
`HostPointer` makes a colour cursor of each the first time it is shown and keeps it; SDL's system cursor of the same kind shows only when the colour cursor cannot be made.
The hot spots are in the manifest: the arrow's tip, the centre for the others.

## Addendum (2026-12-02): the alarm sounds

The third step brings the sounds:
`assets/src/sounds.py` synthesizes `WA_WARNING` (two chimes falling a fourth), `WA_NOTE` (one chime) and `WA_ERROR` (two low tones) — sine tones with two overtones, a soft attack and a fade, at 45 % of full scale — into 16-bit mono WAVs at 22 050 Hz, with the standard library alone, the same on every run.
`WinAlarm` plays the alarm's sound through `AudioService` without waiting for it when `SV_ALARM` is on; it is silent, and still TRUE, without audio (headless, the dummy driver).
An unknown alarm fails with `PMERR_INVALID_FLAG` (the Reference names no error; unverified). `WA_*` take Open Watcom's values.
