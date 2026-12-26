#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Record a tech demo of Warpine from a storyboard, without a display.

    record.py STORYBOARD.toml [-o OUT.mp4] [--scene N] [--draft] [--keep]

Every scene is a scripted session on SDL's dummy driver (the script format
of src/gui/gui_script.rs) in a scratch home directory; each frame is the
composited desktop with the pointer drawn in. ffmpeg adds the cards, the
captions and the cross fades and encodes H.265 in an MP4 for YouTube:
2160 lines (whole pixels enlarged), 8-bit 4:2:0, BT.709, AAC sound.

--scene N  only scene N (from 1), no cards: to try a scene out.
--draft    not enlarged, encoded fast.
--keep     keep the work directory (frames, scripts, logs).
"""
import argparse, os, pty, re, shutil, statistics, subprocess, sys, tempfile, threading, time, tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
LINES = 2160                        # the video's height
FADE = 0.5                          # seconds two clips overlap
TYPE_MS = 55                        # a `type` step: one key every so often
CARD = 4.0                          # seconds a card is shown
FONT_DIRS = ("/usr/share/fonts/truetype/ibm-plex", "/usr/share/fonts/ibm-plex", "/usr/share/fonts/IBM_Plex_Sans")


def fail(why):
    sys.exit(f"record: {why}")


def run(cmd, **kw):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, **kw)
    if r.returncode:
        fail(f"{cmd[0]} failed:\n{r.stderr[-3000:]}")
    return r.stdout


def font(style):
    for d in FONT_DIRS:
        if (f := Path(d) / f"IBMPlexSans-{style}.ttf").exists():
            return f
    return Path(run(["fc-match", "-f", "%{file}", f"sans:style={style}"]))


def quoted(path):
    """A path as a value in an ffmpeg filter."""
    if any(c in str(path) for c in "':\\,;[]"):
        fail(f"a path ffmpeg's filters cannot take: {path}")
    return str(path)


def host_program(name):
    """A program of the repository, or one Warpine has built in (CMD.EXE)."""
    path = REPO / name
    return path if path.exists() else name


def typed(text, n):
    """The scene's steps, `T type WORDS` written out as single keys at a
    person's speed (the script's own `text` types a hundred a second)."""
    out, free = [], 0
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        at, _, rest = line.partition(" ")
        at = int(at)
        if at < free:
            fail(f"scene {n}: `{line}` starts before the typing ends, at {free}")
        if rest.startswith("type "):
            words = rest[5:]
            # A blank goes with the letters beside it: a step's text is
            # trimmed, and `key space` types no character.
            out += [f"{at + m.start() * TYPE_MS} text {m[0]}" for m in re.finditer(r"\S(?: +\S)*(?= )(?: +\S)|\S", words)]
            free = at + len(words) * TYPE_MS
        else:
            out.append(line)
    return out


def start_later(scene, env, conf, d):
    """Start the scene's further programs in its session, each at its time."""
    began = time.monotonic()
    env = {k: v for k, v in env.items() if k != "WARPINE_GUI_SCRIPT"}
    for i, s in enumerate(sorted(scene.get("start", []), key=lambda s: s["at"])):
        time.sleep(max(0, began + s["at"] - time.monotonic()))
        ours, theirs = pty.openpty()
        with open(d / f"log{i + 1}", "w") as log:
            subprocess.Popen([conf["warpine"], str(host_program(s["program"])), *s.get("args", [])], env=env,
                             stdin=theirs, stdout=theirs, stderr=log, cwd=REPO, start_new_session=True)
        os.close(theirs)            # ours stays open: the program keeps its terminal


def install_apps(drive_c):
    run(["make", "-s", "-C", REPO / "apps", "install", f"DRIVE_C={drive_c}"])


def record(scene, n, conf, work):
    """Scene `n`'s frames as a lossless clip, and its length in seconds."""
    fps, (w, h) = conf["fps"], conf["size"]
    d = work / f"scene{n}"
    home, frames = d / "home", d / "frames"
    drive_c = home / "warpine/drive_c"
    for p in (drive_c / "Desktop", frames):
        p.mkdir(parents=True)
    home.chmod(0o700)
    for name, source in scene.get("files", {}).items():
        to = drive_c / name
        to.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(REPO / source, to)
    program = scene["program"]
    if scene.get("apps") or program == "SHELL":
        install_apps(drive_c)
    if program == "SHELL":
        argv = [drive_c / "WARPINE/SHELL/WPSHELL.EXE", "/DESKTOP"]
    else:
        argv = [host_program(program)]
    start, end = scene["record"]
    count = round((end - start) * fps)
    times = [round(start * 1000 + i * 1000 / fps) for i in range(count)]
    steps = typed(scene.get("steps", ""), n)
    steps += [f"{t} pdump {frames}/f-{i:06}.ppm" for i, t in enumerate(times)]
    steps.append(f"{round(end * 1000) + 300} quit")
    # A real mouse's rate, so that the pointer moves in every frame.
    script = d / "session.script"
    script.write_text("0 step 8\n" + "\n".join(sorted(steps, key=lambda l: int(l.split()[0]))) + "\n")
    env = dict(os.environ, XDG_DATA_HOME=str(home), XDG_STATE_HOME=str(home), XDG_RUNTIME_DIR=str(home),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", RUST_LOG="error", WARPINE_COUNTRY="1", WARPINE_LANGUAGE="en_US",
               WARPINE_CODEPAGE="437", WARPINE_NOTIFICATIONS="desktop", WARPINE_SETTINGS_FILE="/nonexistent/settings",
               WARPINE_DESKTOP_W=str(w), WARPINE_DESKTOP_H=str(h), WARPINE_GUI_SCRIPT=str(script))
    for v in ("WARPINE_PIPE_DIR", "WARPINE_SESSION", "WARPINE_DESKTOP", "WARPINE_HEADLESS"):
        env.pop(v, None)
    env.update(scene.get("env", {}))
    # A terminal for its standard output: with a pipe or a file there, a text
    # program opens no window (ADR-0221).
    ours, theirs = pty.openpty()
    with open(d / "log", "w") as log:
        p = subprocess.Popen(["timeout", str(round(end + 60)), conf["warpine"], *map(str, argv), *scene.get("args", [])],
                             env=env, stdin=theirs, stdout=theirs, stderr=log, cwd=REPO, start_new_session=True)
        os.close(theirs)
        threading.Thread(target=start_later, args=(scene, env, conf, d), daemon=True).start()
        said = b""
        while True:
            try:
                got = os.read(ours, 65536)
            except OSError:         # the last holder of the terminal ended
                break
            if not got:
                break
            said = (said + got)[-20000:]
            if p.poll() is not None:
                break
        p.wait()
        log.write(said.decode("utf-8", "replace"))
    os.close(ours)
    end_session(home)
    got = sorted(frames.glob("*.ppm"))
    if len(got) != count:
        fail(f"scene {n}: {len(got)} of {count} frames; its log:\n{(d / 'log').read_text()[-2000:]}")
    # When each frame was really taken, against when it should have been.
    late = [f.stat().st_mtime - t / 1000 for f, t in zip(got, times)]
    usual = statistics.median(late)
    off = sum(abs(l - usual) > 1 / fps for l in late)
    print(f"scene {n}: {count} frames, {off} off time by more than a frame")
    if off > count / 50:
        print(f"scene {n}: the motion will stutter: a slower fps, a release build or an idle machine", file=sys.stderr)
    clip = work / f"scene{n}.mkv"
    run(["ffmpeg", "-y", "-v", "error", "-framerate", fps, "-i", frames / "f-%06d.ppm",
         "-c:v", "ffv1", "-pix_fmt", "gbrp", clip])
    if not conf["keep"]:
        shutil.rmtree(frames)
    return clip, count / fps, captions(scene, d, conf["lines"])


def end_session(home):
    """End what the session left running: processes with its own scratch
    runtime directory in their environment."""
    mark = f"XDG_RUNTIME_DIR={home}".encode()
    for p in Path("/proc").iterdir():
        try:
            if p.name.isdigit() and mark in (p / "environ").read_bytes().split(b"\0"):
                os.kill(int(p.name), 9)
        except OSError:
            pass


def captions(scene, d, h):
    """The filters that draw the scene's captions on a video of `h` lines,
    faded in and out over a dark strip."""
    out = []
    for i, c in enumerate(scene.get("captions", [])):
        text = d / f"caption{i}.txt"
        text.write_text(c["text"])
        a, b = c["at"], c["at"] + c.get("for", 4.0)
        alpha = f"clip(min((t-{a})/0.3\\,({b}-t)/0.3)\\,0\\,1)"
        y = {"bottom": f"h-{h // 9}-th", "top": f"{h // 9}"}[c.get("place", "bottom")]
        out.append(f"drawtext=fontfile={quoted(font('Medium'))}:textfile={quoted(text)}:expansion=none:fontsize={h // 27}:fontcolor=white"
                   f":box=1:boxcolor=0x10202c@0.86:boxborderw={h // 54}:x=(w-tw)/2:y={y}:alpha={alpha}:enable=between(t\\,{a}\\,{b})")
    return out


def card(name, conf, work, title, lines):
    """A still card with the logo, a title and lines under it."""
    h = conf["lines"]
    w = conf["size"][0] * h // conf["size"][1]
    png = work / f"{name}.png"
    small = [("-font", font("Regular"), "-pointsize", h // 30, "-fill", "#b8c8d4", "-annotate", f"+0+{h * 66 // 100 + i * h // 19}", l)
             for i, l in enumerate(lines)]
    run(["magick", "-size", f"{w}x{h}", "radial-gradient:#24465c-#10202c",
         "(", REPO / "doc/warpine_logo_960.png", "-resize", f"x{h // 3}", ")", "-gravity", "north", "-geometry", f"+0+{h // 8}", "-composite",
         "-font", font("SemiBold"), "-pointsize", h // 14, "-fill", "white", "-annotate", f"+0+{h * 53 // 100}", title,
         *[a for s in small for a in s], png])
    return png, CARD, []


def encode(clips, conf, out):
    """The clips cross-faded into one H.265 MP4; each one's start."""
    draft, fps, lines = conf["draft"], conf["fps"], conf["lines"]
    width = conf["size"][0] * lines // conf["size"][1]
    args, chain, starts, at, last = [], [], [], 0.0, None
    for i, (clip, length, texts) in enumerate(clips):
        if clip.suffix == ".png":
            args += ["-loop", "1", "-framerate", fps, "-t", length]
        args += ["-i", clip]
        # Whole pixels enlarged, so that the desktop stays sharp; the cards
        # and captions are drawn at the video's own size. YouTube gives 2160
        # lines a better bitrate than 1080.
        chain.append(f"[{i}:v]" + ",".join([f"scale={width}:{lines}:flags=neighbor", "setsar=1", f"fps={fps}", f"settb=1/{fps}", "format=gbrp", *texts]) + f"[c{i}]")
        if last is None:
            starts, at, last = [0.0], length, "c0"
            continue
        starts.append(at - FADE)
        chain.append(f"[{last}][c{i}]xfade=transition=fade:duration={FADE}:offset={at - FADE:.4f}[x{i}]")
        last, at = f"x{i}", at + length - FADE
    chain.append(f"[{last}]fade=in:st=0:d=0.5,fade=out:st={at - 0.7:.3f}:d=0.7,"
                 "scale=out_color_matrix=bt709:out_range=tv:flags=lanczos+accurate_rnd+full_chroma_int,format=yuv420p[v]")
    n = len(clips)
    if conf.get("music"):
        args += ["-stream_loop", "-1", "-i", REPO / conf["music"]]
        chain.append(f"[{n}:a]atrim=0:{at:.3f},loudnorm=I=-16:TP=-1.5,aresample=48000,afade=in:d=1,afade=out:st={at - 2:.3f}:d=2[a]")
    else:
        args += ["-f", "lavfi", "-t", f"{at:.3f}", "-i", "anullsrc=r=48000:cl=stereo"]
        chain.append(f"[{n}:a]anull[a]")
    run(["ffmpeg", "-y", "-v", "error", *args, "-filter_complex", ";".join(chain), "-map", "[v]", "-map", "[a]", "-t", f"{at:.3f}", "-r", fps,
         "-c:v", "libx265", "-preset", "veryfast" if draft else "slow", "-crf", "24" if draft else "16", "-tag:v", "hvc1",
         "-x265-params", f"log-level=error:keyint={fps * 2}:colorprim=bt709:transfer=bt709:colormatrix=bt709:range=limited",
         "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv",
         "-c:a", "aac", "-b:a", "384k", "-movflags", "+faststart", "-metadata", f"title={conf['title']}", out])
    return starts, at


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("storyboard", type=Path)
    ap.add_argument("-o", "--output", type=Path)
    ap.add_argument("--scene", type=int)
    ap.add_argument("--draft", action="store_true")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    for tool in ("ffmpeg", "ffprobe", "magick"):
        if not shutil.which(tool):
            fail(f"{tool} is not installed")
    if "libx265" not in run(["ffmpeg", "-hide_banner", "-encoders"]):
        fail("this ffmpeg has no libx265")
    conf = tomllib.loads(a.storyboard.read_text())
    conf = {"fps": 30, "size": [1280, 720], "subtitle": "", "end": [], **conf, "draft": a.draft, "keep": a.keep}
    height = conf["size"][1]
    if LINES % height:
        fail(f"{LINES} lines are no whole multiple of the desktop's {height}: 720 or 1080")
    conf["lines"] = height if a.draft else LINES
    conf["warpine"] = os.environ.get("WARPINE_BIN", str(REPO / "target/release/warpine"))
    if not os.access(conf["warpine"], os.X_OK):
        fail(f"{conf['warpine']} is not there: cargo build --release")
    out = (a.output or Path.home() / "Videos" / f"{a.storyboard.stem}.mp4").resolve()
    if out.suffix.lower() != ".mp4":
        fail("the output is an .mp4 file")
    out.parent.mkdir(parents=True, exist_ok=True)
    scenes = list(enumerate(conf["scene"], 1))
    if a.scene:
        scenes = [s for s in scenes if s[0] == a.scene] or fail(f"no scene {a.scene}")
    # On disk: a minute of frames is some 11 GB before it is encoded.
    work = Path(tempfile.mkdtemp(prefix="warpine-demo-", dir=os.environ.get("RECORD_TMP", REPO / "target")))
    try:
        clips = [(record(s, n, conf, work), s["chapter"]) for n, s in scenes]
        if not a.scene:
            clips.insert(0, (card("title", conf, work, conf["title"], [conf["subtitle"]]), None))
            clips.append((card("end", conf, work, conf.get("end_title", "Warpine"), conf["end"]), None))
        starts, length = encode([c for c, _ in clips], conf, out)
        print(f"{out}: {length:.1f} s, {out.stat().st_size / 1e6:.1f} MB")
        print("chapters:")
        # The cards belong to the scenes beside them: YouTube takes chapters
        # of 10 s and more, the first at 0:00.
        first = True
        for s, (_, name) in zip(starts, clips):
            if name:
                s, first = (0 if first else int(s)), False
                print(f"  {s // 60}:{s % 60:02} {name}")
    finally:
        if a.keep:
            print(f"kept: {work}")
        else:
            shutil.rmtree(work)


main()
