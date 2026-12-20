---
name: snap-screenshots
description: Capture fresh screenshots of Warpine running the sample OS/2 applications and embed them in README.md as a "Screenshots" section that shows what already works and what is still work in progress.
---

When capturing screenshots for the README, always follow these steps:

1. **Build first** — run `cargo build`. Screenshots must come from the current tree, never from an old binary. If the build fails, stop and report it.

2. **Decide the shot list** — one screenshot per thing worth showing. Start from the default list below, then adjust it to the current state of the project:
   - read `doc/TODOs.md` (open items and the "Completed" table) and the `[Unreleased]` section of `CHANGELOG.md` to see what is finished and what is in progress;
   - add a shot for any newly finished, visible feature that has a sample; drop a shot whose feature was removed;
   - if the user named specific features or samples in the request, those take priority.

   | Name | Sample | Steps before capture | Shows |
   |------|--------|----------------------|-------|
   | `pm_font_test` | `samples/pm_font_test/pm_font_test.exe` | none | IBM Plex typography: families, styles, sizes, CJK text |
   | `pm_shapes_test` | `samples/pm_shapes_test/pm_shapes_test.exe` | none | GPI arcs, patterns, line widths |
   | `pm_controls_typing` | `samples/pm_controls_test/pm_controls_test.exe` | `700 click 230 300;900 text  Hello, Wörld!;1300 key home;1400 text >>;1600 click 200 470;1800 key enter;1900 text three` | Built-in controls after typing (the sample quits about 3 s in, so the default capture at last step + 1.5 s misses it: run the session by hand with `2500 dump`, as `gui_typing_into_controls_matches_golden` does, and trim it like `snap.sh`) |
   | `pm_dialog_keyboard` | `samples/pm_dialog_test/pm_dialog_test.exe` | `1500 key ctrl+d;2500 text Warp;2800 key tab;3000 key down;3200 key down` | Keyboard-driven modal dialog |
   | `pm_msgbox` | `samples/pm_msgbox_test/pm_msgbox_test.exe` | the `MSGBOX_TEST_STEPS` of `tests/integration.rs` | Message box with an icon over its disabled owner |
   | `pm_sysmenu` | `samples/pm_sysmenu_test/pm_sysmenu_test.exe` | `1000 click 43 42;1400 key down;1500 key down` | A PM frame's system menu, opened by a click on its icon, Size highlighted |
   | `pm_combo_spin` | `samples/pm_combo_spin_test/pm_combo_spin_test.exe` | the `COMBO_SPIN_STEPS` of `tests/integration.rs` (separate them with `;`) | Combination boxes, spin buttons and owner drawing |
   | `pm_slider_valueset` | `samples/pm_slider_valueset_test/pm_slider_valueset_test.exe` | the `SLIDER_VALUESET_STEPS` of `tests/integration.rs` (separate them with `;`) | Sliders and value sets |
   | `pm_stddlg` | `samples/pm_stddlg_test/pm_stddlg_test.exe` | none (the Open dialog is up after about 1.8 s; the sample creates its files on drive C, which `snap.sh` keeps in its work directory) | The standard file dialog |
   | `cmd_window` | the built-in `CMD.EXE` (`target/debug/warpine CMD.EXE`) | `1500 text ver;1700 key enter;2300 text mkdir PROJECTS;2500 key enter;2900 text echo Hello from the built-in CMD.EXE > HELLO.TXT;3100 key enter;3500 text dir;3700 key enter;4300 text type HELLO.TXT;4500 key enter` | The built-in shell in a window on the PM desktop: a directory and a redirected file on drive C (needs a pseudo-terminal: capture it as described under step 3 without `WARPINE_VIO`, and trim it like `snap.sh`) |
   | `vio_system_menu` | the built-in `CMD.EXE` | `2000 text ver;2200 key enter;3000 drag 675 453 400 300;4000 key alt+space` | The VIO window resized with scroll bars and its system menu open (pseudo-terminal capture, trimmed) |

   Keep the list to what the README can show (about six to eight images): every shot captured in this run is embedded in step 5, so leave out a shot here rather than capture it and not use it.

   Click coordinates are desktop pixels (origin top-left). The default frame is 640×480 with its top-left corner at (32, 32) and a 20-px title bar; if window placement or menu geometry has changed, work out new coordinates from a plain capture before scripting clicks. The script format is documented in `src/gui/gui_script.rs`.

3. **Capture** — for each shot run the helper next to this file, from the repository root:
   ```bash
   .claude/skills/snap-screenshots/snap.sh <name> <sample.exe> "<steps>"
   ```
   It runs the sample on SDL's dummy video driver (no display needed) with drive C and the session directories in its own temporary work directory (never the user's drive C), replays the steps, dumps the desktop, trims the desktop background and writes `doc/screenshots/<name>.png`. Capture independent shots in parallel.
   - **Animated shots** show working states (the pointer changing, a window resized, a drag): `SNAP_ANIMATE="START END EVERY"` (ms) takes a frame every EVERY ms from START to END with the pointer drawn in (the GUI script's `pdump`; plain dumps leave the host cursor out), crops every frame to their common trimmed box and writes a looping lossless `doc/screenshots/<name>.webp` (`SNAP_FORMAT=gif` for a GIF). Use 40 ms frames (`EVERY` = 40) and slow, smooth motion: `glide X1 Y1 X2 Y2 MS` moves the pointer over MS milliseconds, `drag` / `rdrag X1 Y1 X2 Y2 MS` drag over MS (a plain `drag` is over in 100 ms, between two frames). Start the frames once the program's windows are up and place the pointer (a `glide` or `move`) before the first frame you want it in; script the steps so the change happens between START and END; `SNAP_ARGS` passes program arguments (e.g. `wps_object_test`'s `dragview`), and `SNAP_DRIVE_C` copies a host folder's files onto drive C first (the Text Editor's shot: `SNAP_DRIVE_C=<dir with UDHR.TXT> SNAP_ARGS='C:\UDHR.TXT' … apps/textedit/textedit.exe "1500 click 611 650"`). Look at the frames before embedding (`magick X.webp -coalesce f.png`), embed it like a PNG, and say "(animated)" in its caption. Keep animations few (one or two) and short.
   - If a sample binary is missing, build it (`./vendor/setup_watcom.sh` once, then `make -C samples/<name>`). If it cannot be built, skip that shot and say so in the final report — do not reuse an old image under a new claim.
   - Text-mode (VIO) programs, such as the built-in `CMD.EXE`, open only on a terminal, so `snap.sh` cannot run them; capture them under a pseudo-terminal with the same GUI scripts. By default they run in a window on the PM desktop (dump the desktop and trim it like `snap.sh`); the README's hero image is the full-screen text window (`WARPINE_VIO=fullscreen`), converted without trimming (the frame is a fixed 640 × 400):
     ```bash
     printf '1500 text ver\n1700 key enter\n2300 text mkdir PROJECTS\n2500 key enter\n2900 text echo Hello from Warpine! > HELLO.TXT\n3100 key enter\n3500 text dir\n3700 key enter\n4300 text type HELLO.TXT\n4500 key enter\n5500 dump /ABS/PATH/cmd.ppm\n5600 quit\n' > s.script
     mkdir -m 700 /ABS/PATH/home   # a scratch drive C and runtime directory, never the user's
     XDG_DATA_HOME=/ABS/PATH/home XDG_RUNTIME_DIR=/ABS/PATH/home \
     SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy RUST_LOG=error WARPINE_COUNTRY=1 WARPINE_CODEPAGE=437 WARPINE_VIO=fullscreen WARPINE_GUI_SCRIPT=s.script \
       script -qec "timeout 60 target/debug/warpine CMD.EXE" /dev/null
     magick /ABS/PATH/cmd.ppm -strip doc/screenshots/cmd.png
     ```
     Run it from the repository root. `doc/screenshots/cmd.png` is the README's hero image (outside the screenshot markers). Recapture it only when asked or when text mode changed visibly, and when you do, update that image's alt text.

   - The README's second hero image, `doc/screenshots/wps_task_bar_launchpad.webp` (animated, outside the screenshot markers), is the Workplace Shell as the session's desktop. `snap.sh` cannot take it: only the program in `C:\WARPINE\SHELL` may create the shell's pipe, so the shell runs from a scratch drive C the apps are installed on. From the repository root, after `cargo build` and `make -C apps`:
     ```bash
     W=/ABS/PATH; mkdir -m 700 $W/home; mkdir -p $W/home/warpine/drive_c/Desktop $W/f
     make -s -C apps install DRIVE_C=$W/home/warpine/drive_c
     steps='1500 move 700 420
     2000 glide 700 420 519 735 600
     2700 click 519 735
     3600 glide 519 735 138 182 600
     4300 dblclick 138 182
     5800 glide 138 182 475 735 700
     6600 click 475 735'
     t=8100; for c in H e l l "o f" r o "m W" a r p i n e '!'; do steps+=$'\n'"$t text $c"; t=$((t + 90)); done
     steps+=$'\n'"$((t + 700)) glide 475 735 52 14 900"$'\n'"$((t + 1800)) click 52 14"$'\n'"$((t + 3300)) key esc"
     { echo "$steps"; for ((f = 1500; f <= 13000; f += 40)); do printf '%d pdump %s/f/f-%06d.ppm\n' $f $W $f; done; echo '13300 quit'; } | sort -n -s -k1,1 > $W/s.script
     XDG_DATA_HOME=$W/home XDG_STATE_HOME=$W/home XDG_RUNTIME_DIR=$W/home SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy \
     RUST_LOG=error WARPINE_COUNTRY=1 WARPINE_CODEPAGE=437 WARPINE_NOTIFICATIONS=desktop WARPINE_GUI_SCRIPT=$W/s.script \
       setsid timeout 90 target/debug/warpine $W/home/warpine/drive_c/WARPINE/SHELL/WPSHELL.EXE /DESKTOP
     magick -delay 4 $W/f/f-*.ppm -loop 0 -strip -define webp:lossless=true -define webp:method=6 doc/screenshots/wps_task_bar_launchpad.webp
     ```
     It opens the Drives folder and drive C's root folder from the LaunchPad, starts the Text Editor from it and types a line, then opens the Task Bar's Warpine menu (the whole 1024 × 768 screen, untrimmed). A space in a `text` step must not lead it (the step's text is trimmed), hence `"o f"`. Recapture it when the shell's look changes, and look at its frames first.

4. **Look at every image before using it** — open each PNG with the Read tool. Reject and investigate any that is blank, shows only the desktop, is cut off, or does not show what its caption will claim (for example a menu that did not open because a click missed). A screenshot is evidence: the caption must describe what is actually visible.

5. **Update `README.md`** — maintain one section delimited by these exact marker comments, placed after the introductory paragraph and existing hero image and before "Key Features". Replace everything between the markers on each run; create the markers if they are missing; never touch the rest of the README.
   ```markdown
   <!-- screenshots:begin -->
   ## Screenshots

   ### Working today

   ![alt text](doc/screenshots/NAME.png)

   **Short title.** One or two sentences on what the picture shows.

   ![alt text](doc/screenshots/NAME.png)

   **Short title.** …

   ### Work in progress

   - **Feature** — what works so far and what is still missing.

   _Screenshots captured from commit `<short hash>` on <YYYY-MM-DD>._
   <!-- screenshots:end -->
   ```
   Rules for the content:
   - **Every screenshot captured in this run is embedded** — a new or updated image is never left out of the README. An image whose name is already in the section replaces that entry (rewrite its alt text and caption to match the new picture); a new name gets a new entry, in Working today or, if it shows a gap, Work in progress.
   - **One column:** each image on its own line with its caption in the paragraph under it, never side by side in a table (the user's choice, 2026-12-21).
   - **Short page:** the first six pictures are shown; the others go in a `<details><summary>More screenshots (N)</summary>` block after them (a blank line after the summary and before `</details>`), with N kept true. Alt texts and captions stay one short line each, and the date note one line (the user's request to keep the README short, 2026-12-21).
   - **Working today** holds only features that are visible in a screenshot captured in this run (or the kept text-mode image). Give every image descriptive alt text.
   - **Work in progress** is a short list taken from the open items in `doc/TODOs.md` that a reader would care about. Where a screenshot shows the gap (for example a control that displays text but cannot be edited yet), embed it there with a caption that says plainly what is missing. Do not present unfinished features as done, and do not list long-term roadmap items (SOM/WPS, 64-bit WE) as in progress.
   - Keep it brief: about six to eight images (choose fewer shots in step 2 rather than dropping captured ones) and at most six work-in-progress bullets.
   - Use relative paths so the images render on GitHub. Take the commit hash from `git rev-parse --short HEAD`; if the working tree has uncommitted changes, say "uncommitted changes on top of `<hash>`".

6. **Remove stale images** — delete PNGs in `doc/screenshots/` that the README no longer references, except text-mode images kept under step 3. Check with `grep -o 'doc/screenshots/[^)]*' README.md`.

7. **Report** — list the screenshots captured (each one embedded, new or replacing which entry), any shot that was skipped and why, and the work-in-progress items written. Do not commit or push; leave that to the user (`/commit-and-push`).
