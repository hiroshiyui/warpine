---
name: snap-screenshots
description: Capture fresh screenshots of Warpine running the sample OS/2 applications and embed them in README.md as a "Screenshots" section that shows what already works and what is still work in progress.
---

Capture screenshots for the README, from the repository root:

1. **Build** — `cargo build`; stop and report if it fails. A missing sample: `make -C samples/<name>` (`./vendor/setup_watcom.sh` once). One that cannot be built is skipped and reported, never replaced by an old image.

2. **Choose the shots** — what the user named comes first. Else the README's present images whose look changed, and new visible features from `CHANGELOG.md`'s `[Unreleased]`. Every captured shot is embedded, so leave one out here rather than later.

   Steps that are not obvious (others: none, or the sample's `*_STEPS` constant in `tests/integration.rs`, separated by `;`):

   | Name | Sample | Steps |
   |---|---|---|
   | `pm_controls_typing` | `pm_controls_test` | `700 click 230 300;900 text  Hello, Wörld!;1300 key home;1400 text >>;1600 click 200 470;1800 key enter;1900 text three`. The sample quits after about 3 s, before `snap.sh` captures: run the session by hand with `2500 dump`, then trim as `snap.sh` does |
   | `pm_msgbox` | `pm_msgbox_test` | `MSGBOX_TEST_STEPS` |
   | `cmd_window` | `CMD.EXE`, with `WARPINE_VIO=window` | `1500 text ver;1700 key enter;2300 text mkdir PROJECTS;2500 key enter;2900 text echo Hello from the built-in CMD.EXE > HELLO.TXT;3100 key enter;3500 text dir;3700 key enter;4300 text type HELLO.TXT;4500 key enter` |
   | `textedit` | `apps/textedit/textedit.exe` | `1500 click 611 650`, with `SNAP_DRIVE_C=<dir with UDHR.TXT> SNAP_ARGS='C:\UDHR.TXT'` |

   The script format is in `src/gui/gui_script.rs`; coordinates are desktop pixels from the top left. The default frame is 640×480 at (32, 32) with a 20-pel title bar.

3. **Capture** — independent shots in parallel:
   ```bash
   .claude/skills/snap-screenshots/snap.sh <name> <sample.exe> "<steps>"   # its head lists the environment variables
   .claude/skills/snap-screenshots/shell.sh                                # the hero image, the Shell's desktop (animated)
   ```
   Both run without a display and with a scratch drive C, never the user's, and write to `doc/screenshots/`. `shell.sh` needs `make -C apps` first; retake it when the Shell's look changes.
   - **Animated shots** (few, short, for a drag, a resize or the pointer): `SNAP_ANIMATE="START END 40"`. Use slow motion: `glide X1 Y1 X2 Y2 MS`, and `drag` / `rdrag X1 Y1 X2 Y2 MS` with a duration (a plain `drag` is over between two frames). Place the pointer before START.
   - Window effects are off in `snap.sh`'s runs, on in `shell.sh`'s.
   - Where the photo wallpaper shows, a lossless animation is about ten times as large: encode it as `shell.sh` does (`img2webp -mixed`).

4. **Look at every image** with the Read tool (an animation's frames: `magick X.webp -coalesce f.png`). Reject one that is blank, cut off or does not show what its caption will say, such as a menu a click missed.

5. **Update `README.md`** — only between `<!-- screenshots:begin -->` and `<!-- screenshots:end -->`, and the hero image above them:
   - one image a paragraph, its caption below it (**bold subject**, one sentence, the ADR where one fits), descriptive alt text, relative path, "(animated)" where it is;
   - an image already there replaces its entry; a new one goes under *Working today*, or into the `<details>` list (update its count);
   - *Work in progress*: at most six open items of `doc/TODOs.md` a reader would care about; nothing unfinished shown as done;
   - the last line: the dates captured.

6. **Remove stale images** — those in `doc/screenshots/` the README no longer names (`grep -o 'doc/screenshots/[^)]*' README.md`).

7. **Report** — the shots taken and what each replaced, those skipped and why. Do not commit or push; that is the user's (`/commit-and-push`).
