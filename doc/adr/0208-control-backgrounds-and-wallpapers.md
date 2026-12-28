# ADR-0208: Control backgrounds: a colour or a wallpaper, readable text over them

- **Status:** Accepted
- **Date:** 2026-12-17
- **Relates to:**
  ADR-0144 (the Workplace Shell's Settings pages; folder backgrounds), ADR-0149 (Warp 3's look), ADR-0170 (packages and the Workplace Shell), ADR-0190 (the Workplace Shell's desktop), ADR-0204 (host settings and System Setup)

## Context

The user asked that every control's background can be given a colour of its own or a wallpaper, by programs and by users.
A user's choice is kept for each program, and a wallpaper uses the folder Background page's modes. The user also asked for two things:
- the desktop's default wallpaper is `assets/wallpapers/wallpaper-07.png`;
- WCAG 2.2 is the primary accessibility rule: the text over a new background must stay readable. Where its colour is hard to decide, it keeps its colour and gets an outline.

The starting point:
- OS/2 gives a window's background colour as the presentation parameter `PP_BACKGROUNDCOLOR`, inherited along the owner chain (`pm_presparam.rs`). Most of Warpine's built-in controls used it. A few drew fixed system colours.
- OS/2 has no presentation parameter for a picture. Warp 4's folders have one of their own (`wpSetFldrBackground`:
  a `.BMP`, `BACKGROUND_NORMAL_IMAGE` / `_TILED_IMAGE` / `_SCALED_IMAGE`), which Warpine's folder code drew itself (`sdk/wps/wpfolder.c`).
- OS/2's Color Palette changes a window's colours when a colour is dropped on it, Ctrl for the foreground. Its protocol and its WPS class's settings are not public.

## Decision

1. **Colours.** Every built-in control fills its background through one routine, `Loader::fill_background` (`pm_wallpaper.rs`).
   - **Inherited `PP_BACKGROUNDCOLOR`:**
     static text and group boxes, check boxes and radio buttons, sliders, circular sliders, value sets, notebooks, dialogs' faces, and a frame's default `WM_ERASEBACKGROUND` fill of its client (Warpine's reading; the PM Reference names only `SYSCLR_WINDOW`).
   - **Their own value only:** fields keep their own as before: entry fields, list boxes and their items, MLEs and containers. So do scroll bars' shafts (new).
   - A program's own client window paints itself.
2. **Wallpaper: `WRP_PP_BACKGROUNDIMAGE`** (0x7F00, Warpine's own presentation parameter, below `PP_USER`; `WRPBACKGROUND` in `os2/warpine.h`).
   - **Its value:**
     - `ULONG ulMode`:
       `WRP_BG_NORMAL` 0 (in the middle), `WRP_BG_TILED` 1 (from the top-left corner), `WRP_BG_SCALED` 2 (stretched to 1 / `ulScale` of the window and tiled; the folder modes' values), or `WRP_BG_FILL` 3 (Warpine's own:
       scaled keeping its shape to cover the window, in the middle);
     - `ULONG ulScale`: 1 to 16;
     - the picture's OS/2 path, NUL-terminated, at most `CCHMAXPATH`.
   - **The picture:** a PNG or an OS/2 / Windows `.BMP` (RLE ones too, through `bitmap_codec.rs`), at most 16 MB and 3840 × 2160 pels. It is read through the drives, under the process's sandbox and its package's grants.
   - **How it is drawn:** over the background colour, inherited as the colour is.
     - A window holding it lays it out over its own rectangle.
     - A window inheriting it lays it out over its frame's or dialog's whole surface, so one picture runs on behind a dialog's controls.
     - Fields take only their own.
     - A picture that cannot be read or decoded leaves the colour alone.
   - **Caching:** pictures and their layouts are kept per process (`WallpaperCache`: 4 pictures, 8 layouts), keyed by path, size and last write.
   - **Fuzzing:** the value and picture reader is `wallpaper_codec.rs`, pure, fuzzed as `wallpaper_value`.
3. **Readable text (WCAG 2.2).** The sources are <https://www.w3.org/TR/WCAG22/> and its relative-luminance and contrast-ratio definitions. The code is `gui/contrast.rs`.
   - **When it applies:** when a window has a background colour or a wallpaper of a program's or the user's choice (its own or inherited).
     Then its text is measured against the pels already drawn behind it, before it is drawn (`Painter::text`, `Loader::pels_behind`).
   - **The minimums:** 4.5:1 for text, 3:1 for large text (24 pels, or 19 pels bold; success criterion 1.4.3).
   - **The pels behind:** judged by their 2nd and 98th luminance percentiles, so stray or anti-aliased pels do not decide. At most 4096 are read, spread over the text's box.
   - **A text colour the program did not choose:** kept if it passes. Otherwise it becomes black or white, if one of them passes against the whole range.
   - **When the colour is hard to decide** (no colour passes over the range, as over a busy picture): the text keeps its colour and gets an outline.
     The outline is its glyphs drawn one pel off in the eight directions, in black or white, whichever contrasts more with the text.
     On a scaled surface it is that many host pixels wide.
   - **A chosen foreground** (`PP_FOREGROUNDCOLOR`, inherited, or a disabled colour): always kept, and outlined when it fails.
   - **Focus marks:** held to 1.4.11's 3:1 the same way, a default colour giving way to black or white.
4. **Users' drops.** A palette drags one item whose rendering mechanism is Warpine's own, `<DRM_WRPPRESPARAM,DRF_WRPCOLOR>` or `<DRM_WRPPRESPARAM,DRF_WRPWALLPAPER>`. The value is in its source name.
   - The target's process answers for any window, before its procedure, as it does for `DrgAcceptDroppedFiles` windows (`pm_userpres.rs`).
     It answers `DOR_DROP`, and on the drop sets `PP_BACKGROUNDCOLOR` (with Ctrl, `PP_FOREGROUNDCOLOR`) or `WRP_PP_BACKGROUNDIMAGE` on the window under the pointer.
     Static text lets the pointer through, so a drop on a label colours the window it lies in.
   - `WM_PRESPARAMCHANGED` is posted to the windows that hear of it, and the window's top-level window repaints whole, so a client its frame erases is filled again.
   - A "Default" item removes them.
   - Only a real drag's `DRAGINFO` is honoured.
   - **Without a drag** (the keyboard's way, success criterion 2.1.1):
     a palette posts `WM_WRPAPPLYPALETTE` (0x0FB8) to a window, mp1 a string handle (`DrgAddStrHandle`, the session's) of `FORMAT|VALUE`, mp2 `WRP_PALETTE_FOREGROUND` for the text's colour.
     `WinDispatchMsg` takes it before the window's procedure, and applies it as a drop; posted to a frame, it goes to the frame's client, whose colour lies over the frame's.
     A package's process can post it only to its own windows (its link's rules, ADR-0169).
5. **Kept per program.** A drop is recorded in the user profile, application `WrpPM:PresParams`, in Warpine's own layout (`pm_records.rs`, fuzzed in `pm_records`).
   - The key is the program (a package's ID, else its executable's path) and the window's path of class and ID from its top-level window.
   - It is applied when such a window is made, after its own presentation parameters, and again once the program has built its top-level window (the user's choice, 2026-12-17):
     at its first show (`WinShowWindow`, `WinSetWindowPos` or `WinSetMultWindowPos` with `SWP_SHOW`), when a dialog starts (after `WM_INITDLG`), or, for a window made visible (`WS_VISIBLE`), at the first message dispatched to it or a window inside it.
     Many programs set their colours with `WinSetPresParam` while they build a window, after making it:
     the user's choice wins over those, and what the program changes later, while it runs, stands.
     The windows waiting for this are known by handle until they are destroyed (code review 2026-12-17), so a reused handle names a new window.
   - Windows of one program with the same path (several frames of one resource ID, as a document window per file) share one kept choice:
     a drop on one is applied to the others open at once, so what is kept matches what they show (code review 2026-12-17).
   - A package's process keeps its own profile.
6. **The palettes.**
   The Workplace Shell's Color Palette and Wallpaper Palette are windows of `WPSHELL` (`apps/wpshell/palette.c`), not WPS classes, opened from the Task Bar's Warpine menu or by `WPSHELL /COLORPALETTE` / `/WALLPAPERPALETTE`.
   - A swatch is dragged with mouse button 2.
   - They work by keyboard alone (2.1.1): the arrow keys, Home and End choose, and Enter, Space or Apply to... lists the other programs' visible windows on the desktop, top first, and posts the choice to the one picked.
   - Their focus is visible on any face (2.4.7: a ring of black inside white), and every swatch is named under it (1.4.1).
   - The Color Palette shows each swatch's contrast with the better of white and black text, its sample drawn in it, "(large)" when it reaches only 3:1. A swatch is changed by typing `#RRGGBB` and Change.
   - The Wallpaper Palette lists the PNG and `.BMP` pictures of `C:\WARPINE\WALLPAPERS` and `C:\OS2\BITMAP`, drawn by Warpine in their swatches (`WRP_BG_FILL`), a mode for the drop (centred, tiled, scaled, filling) and Add...
     for another picture.
   - Both keep their swatches in the user profile, application `WrpWPS:Palette` (`Colors`, `Wallpapers`).
   - They have no object IDs: without the WPS palette classes' public settings there is no object to name (`doc/TODOs.md`).
7. **Folders and the desktop.** A folder's background picture is drawn by the same code: its views' containers get `WRP_PP_BACKGROUNDIMAGE` and `PP_BACKGROUNDCOLOR`. This gives folders PNG pictures too, and the guest's bitmap reader goes.
   - The folder modes gain `WRP_BACKGROUND_FILLED_IMAGE` (3, `wpfolder.idl`), `BACKGROUND=...,F` and the Background page's "Image, filling the view", the same as `WRP_BG_FILL`.
   - `make -C apps install` puts `assets/wallpapers/*.png` (CC0) in `C:\WARPINE\WALLPAPERS`.
   - The session's desktop, its background never set, shows `C:\WARPINE\WALLPAPERS\wallpaper-07.png` filling it over `SYSCLR_BACKGROUND`; `wpQueryFldrBackground` names it.
     A background set (`wpSetFldrBackground`, `BACKGROUND=`, the page) is kept, and marked as set in the folder's state (`FLDR_KEY_BGOWN`); a state saved before has none, so such a desktop shows the picture.
     The page's Default gives it back.
   - Warpine reads an RLE stream to its end of bitmap within the file, whatever its header's `cbImage` says; the guest's reader refused one that ran past the file.

## Consequences

- A program, or the user, can give any built-in control a colour or a picture behind it. Its labels stay readable, by WCAG's measure, without the program doing anything.
- Measuring the pels behind text costs a few thousand reads per line of text, but only in windows with a chosen background.
- The id 0x7F00, the drop's mechanism, `WM_WRPAPPLYPALETTE`, the record's layout, `WRP_BG_FILL`, the first-show rule, the percentiles, the large-text pel sizes and the outline are Warpine's own. They are listed in `doc/unverified.md`.
- The desktop's icon titles now read white on its default teal (black reaches only 4.4:1 there), and outlined over its picture.
- Over a busy picture, an outline of one pel makes text legible but not comfortable. The palettes suggest calmer pictures. JPEG pictures are not read (no decoder is vendored).

## Addendum (2026-12-18): the outline is two pels

The outline around text that keeps its colour (an icon's title over a wallpaper, a label of the program's own colour) was a ring of one pel.
Over a busy picture hairlines of the picture still touched the glyphs, and the user asked for a thicker one for readability and accessibility.
It is two pels now (`contrast::OUTLINE_PELS`, `outline_offsets`:
every offset within two pels, the far corners left out so the ring is rounded), drawn by `Painter::text` as before, the text drawn 20 times in the outline's colour before its own.
Warpine's own choice (unverified).
`pm_background_test`'s and the Shell desktop's golden pictures were regenerated and looked at; the README's `pm_background.png` and Workplace Shell animation were retaken.

## Addendum 2026-12-19: the default wallpaper

The maintainer chose `wallpaper-07.png` as the desktop's default in place of `wallpaper-05.png`, as five more wallpapers (`wallpaper-08.png` … `wallpaper-12.png`) joined the set.
Nothing else changes:
a desktop whose background was never set shows `C:\WARPINE\WALLPAPERS\wallpaper-07.png` filling it, and without that file `SYSCLR_BACKGROUND` alone.
