---
name: record-tech-demo-video
description: Record a tech demo video of Warpine from a storyboard, with title cards, captions and cross fades, encoded in H.265 in an .MP4 ready for YouTube (2160p). Use when the user wants a demo, promo or feature video of Warpine. Records and encodes locally; never uploads or publishes.
---

Record a **tech demo video** of Warpine and save it as an H.265 `.mp4` good enough for YouTube. The argument says what to show ("the Workplace Shell", "WE programs", "a 30-second teaser") or names a storyboard; without one, record the default storyboard, `warpine-tech-demo.toml` beside this file, brought up to date first.

It is recorded without a display: every scene is a scripted session on SDL's dummy driver in a scratch home folder, so the user's drive C, desktop, file names and notifications are never in it. Never record the user's real screen instead.

## 1. Prepare

- `cargo build --release --bins`, then `make -C apps` and `make -C apps we`. Always a release build of the current tree: a debug build stutters.
- `ffmpeg` with `libx265`, and ImageMagick. IBM Plex for the cards is found when installed (`fonts-ibm-plex`), else the system's sans.
- Nothing heavy may run meanwhile (a build, the test suite, a push whose hook tests): frames come late and the motion stutters.
- Room for the frames in `target/`: about 2.7 GB for a 30-second scene at 1280 × 720, given back after each scene (`RECORD_TMP` names another folder).

## 2. The storyboard

Decide what the video proves, in one sentence, then the scenes: 4 to 7, 8 to 16 seconds each, 60 to 120 seconds in all, the most striking first. Read `[Unreleased]` in `CHANGELOG.md` and the README for what is new. A storyboard for one video goes into the scratchpad; change the default one only when the user wants that.

```toml
title = "Warpine"                    # the first card, and the file's title
subtitle = "…"
end_title = "…"                      # the last card
end = ["github.com/hiroshiyui/warpine"]
# size = [1280, 720]  fps = 30       # the defaults; 1920x1080 for much on screen at once
# music = "path/to/track.flac"       # only one the user gives or whose licence allows it; none: silence

[[scene]]
chapter = "The command line"         # a YouTube chapter
program = "SHELL"                    # the Workplace Shell's desktop with the apps, or a path in the repository, or CMD.EXE
record = [4.5, 18.5]                 # seconds of the session that are kept
start = [{ at = 3.0, program = "CMD.EXE", args = [] }]   # more programs in the same session
files = { "README.TXT" = "README.md" }                   # onto drive C, from the repository
steps = """
4600 glide 900 500 400 43 600
7000 type ver
7400 key enter
"""
captions = [{ at = 0.7, for = 4.0, text = "…", place = "bottom" }]   # seconds of the scene; or "top"
```

- **Steps** are `src/gui/gui_script.rs`'s, in milliseconds of the session, plus `type WORDS`: typed at a person's speed, 55 ms a key. The next step must come after the typing ends (the recorder says when it does not).
- **Move like a person:** `glide` before every click, 500 to 1000 ms; `drag X1 Y1 X2 Y2 MS` over a second or so; half a second of rest before a click and a second or two after something appears.
- Start `record` once the windows are up, so no scene begins on an empty desktop or a program starting.
- **Captions:** one idea each, at most about 60 characters, 4 to 5 seconds, not over what they speak of. Say only what the picture shows and the code does. WE is never "64-bit OS/2"; Warpine is not affiliated with IBM, so no IBM logo and no "official".
- **Test samples** make poor scenes where their windows list `ok` lines. Prefer the Shell, the apps and the samples that look like programs. No `FAIL` line, no crash, no private path in the picture.

## 3. Try each scene

```bash
R=.claude/skills/record-tech-demo-video/record.py
python3 $R STORYBOARD.toml --scene 2 --draft -o SCRATCHPAD/s2.mp4
ffmpeg -y -v error -i SCRATCHPAD/s2.mp4 -vf "select='not(mod(n\,30))',scale=640:-1,tile=4x5" -frames:v 1 SCRATCHPAD/s2.png
```

Open the sheet with the Read tool: did every click land, is the text whole, is a caption cut off or over something? Coordinates are desktop pels from the top left; correct them from a frame. The recorder reports frames taken off time: up to about 2 % passes; if a scene keeps stuttering on an idle machine, look for what stalls the desktop, as that is a bug worth reporting.

## 4. Record it whole

- A draft of the whole first (`--draft`), looked at the same way. Then the real one:

  ```bash
  python3 $R STORYBOARD.toml            # ~/Videos/STORYBOARD.mp4; -o names another file
  ```

  Run it in the background: x265's `slow` preset at 2160 lines takes minutes. Do not write over a video that is there already without asking.
- Check the result: `ffprobe` shows `hevc` (tag `hvc1`), `yuv420p`, `bt709`, 3840 × 2160, 30 fps and an AAC track; its length is the scenes' sum. Look at full-size frames of a card, a caption and a cross fade (`ffmpeg -ss T -i … -frames:v 1`).

## 5. Report

Give the file's path, size and length; the title, a short description and the chapter list the recorder printed, to paste into YouTube (chapters need three or more, 10 seconds or longer each, the first at 0:00); and what was left out or could not be shown. Say that the video is silent when no music was given. **Do not upload it**: publishing is the user's own step. Do not commit videos to the repository.
