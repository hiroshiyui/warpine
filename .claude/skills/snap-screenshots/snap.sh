#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Capture one screenshot of a PM sample running under Warpine, with no display.
#
#   snap.sh <name> <sample.exe> [script-steps] [out-dir]
#
#   name          output file stem; writes <out-dir>/<name>.png
#   sample.exe    OS/2 PM binary, path relative to the repository root
#   script-steps  GUI script lines separated by ';' that run BEFORE the capture,
#                 e.g. "1500 click 52 62;2500 click 62 80". Times are
#                 milliseconds since start. Default: none.
#   out-dir       default: doc/screenshots
#
# The capture is taken 1.5 s after the last step (2.5 s after start when there
# are no steps), then the session quits. The desktop background is trimmed
# away so the image shows the application's windows with a small margin.
#
# Environment: WARPINE_BIN overrides the binary (default target/debug/warpine).
#   WARPINE_VIO=window  for a text-mode program, such as the built-in CMD.EXE.
#   SNAP_ARGS     arguments for the program (e.g. "dragview").
#   SNAP_DRIVE_C  a host folder whose files are copied onto drive C first
#                 (e.g. a text file the program opens as C:\\UDHR.TXT).
#   SNAP_ANIMATE  "START END EVERY" (milliseconds): an animated image instead
#                 of a still one — a frame every EVERY ms from START to END,
#                 each with the pointer drawn in (the script's `pdump`), all
#                 cropped to the union of their trimmed boxes, written as
#                 <out-dir>/<name>.webp (lossless, looping) or, with
#                 SNAP_FORMAT=gif, <name>.gif. The steps should reach past
#                 START so something moves.
set -euo pipefail

name=${1:?usage: snap.sh <name> <sample.exe> [script-steps] [out-dir]}
sample=${2:?sample path missing}
steps=${3:-}
out_dir=${4:-doc/screenshots}
bin=${WARPINE_BIN:-target/debug/warpine}

[ -x "$bin" ]    || { echo "snap: $bin not found; run cargo build first" >&2; exit 2; }
[ -f "$sample" ] || [ "$sample" = CMD.EXE ] || { echo "snap: $sample not found; build the sample first (make -C $(dirname "$sample"))" >&2; exit 2; }
[ -e /dev/kvm ]  || { echo "snap: /dev/kvm not available" >&2; exit 2; }
command -v magick >/dev/null || command -v convert >/dev/null \
                 || { echo "snap: ImageMagick (magick/convert) not found" >&2; exit 2; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Build the session script: the caller's steps, then dump and quit.
last_ms=1000
: > "$work/session.script"
if [ -n "$steps" ]; then
    while IFS= read -r line; do
        line=$(echo "$line" | sed 's/^ *//; s/ *$//')
        [ -z "$line" ] && continue
        echo "$line" >> "$work/session.script"
        ms=${line%% *}
        [ "$ms" -gt "$last_ms" ] 2>/dev/null && last_ms=$ms
    done < <(echo "$steps" | tr ';' '\n')
fi
anim=${SNAP_ANIMATE:-}
if [ -n "$anim" ]; then
    read -r a_start a_end a_every <<< "$anim"
    [ "${a_every:-0}" -gt 0 ] && [ "$a_end" -gt "$a_start" ] \
        || { echo "snap: SNAP_ANIMATE wants \"START END EVERY\" in ms" >&2; exit 2; }
    for ((t = a_start; t <= a_end; t += a_every)); do
        printf '%d pdump %s/f-%06d.ppm\n' "$t" "$work" "$t" >> "$work/session.script"
    done
    echo "$((a_end + 300)) quit" >> "$work/session.script"
else
    echo "$((last_ms + 1500)) dump $work/desktop.ppm" >> "$work/session.script"
    echo "$((last_ms + 1600)) quit"                   >> "$work/session.script"
fi

# Pin the US country and codepage: Warpine follows the host locale otherwise.
# Drive C ($XDG_DATA_HOME/warpine/drive_c) and the session directories
# ($XDG_RUNTIME_DIR) live in the work directory, never the user's own: some
# samples create files on drive C.
mkdir -m 700 "$work/home"
if [ -n "${SNAP_DRIVE_C:-}" ]; then
    mkdir -p "$work/home/warpine/drive_c"
    cp -r "$SNAP_DRIVE_C"/. "$work/home/warpine/drive_c/"
fi
XDG_DATA_HOME="$work/home" XDG_RUNTIME_DIR="$work/home" \
SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy RUST_LOG=error WARPINE_COUNTRY=1 WARPINE_LANGUAGE=en_US WARPINE_CODEPAGE=437 WARPINE_ANIMATIONS=off \
WARPINE_GUI_SCRIPT="$work/session.script" \
    timeout 90 "$bin" "$sample" ${SNAP_ARGS:-} >/dev/null 2>"$work/stderr.log" || status=$?
im=$(command -v magick || command -v convert)
mkdir -p "$out_dir"
if [ -n "$anim" ]; then
    frames=("$work"/f-*.ppm)
    [ -s "${frames[0]}" ] || { echo "snap: no frames were written for $sample:" >&2; tail -5 "$work/stderr.log" >&2; exit 1; }
    bg=$("$im" "${frames[0]}" -format '%[pixel:p{0,0}]' info:)
    # One crop for every frame: the union of their trimmed boxes.
    box=$(for f in "${frames[@]}"; do "$im" "$f" -format '%@\n' info:; done | awk -F'[x+]' '
        { x1 = $3; y1 = $4; x2 = $3 + $1; y2 = $4 + $2
          if (NR == 1 || x1 < X1) X1 = x1; if (NR == 1 || y1 < Y1) Y1 = y1
          if (NR == 1 || x2 > X2) X2 = x2; if (NR == 1 || y2 > Y2) Y2 = y2 }
        END { printf "%dx%d+%d+%d", X2 - X1, Y2 - Y1, X1, Y1 }')
    ext=${SNAP_FORMAT:-webp}
    out="$out_dir/$name.$ext"
    opts=(); [ "$ext" = webp ] && opts=(-define webp:lossless=true -define webp:method=6)
    [ "$ext" = gif ] && opts=(+dither -layers Optimize)
    "$im" -delay $((a_every / 10)) "${frames[@]}" -crop "$box" +repage -bordercolor "$bg" -border 12 \
          -loop 0 -strip "${opts[@]}" "$out"
    echo "$out $("$im" "${frames[0]}" -crop "$box" +repage -format '%wx%h' info:) ${#frames[@]} frames"
    exit 0
fi

# A session ended by the script's `quit` may exit non-zero; only a missing
# dump is a failure.
[ -s "$work/desktop.ppm" ] || {
    echo "snap: no desktop dump was written for $sample (exit status ${status:-0}):" >&2
    tail -5 "$work/stderr.log" >&2
    exit 1
}

# Trim the uniform desktop background, then put back a 12-px margin of it.
bg=$("$im" "$work/desktop.ppm" -format '%[pixel:p{0,0}]' info:)
"$im" "$work/desktop.ppm" -trim +repage -bordercolor "$bg" -border 12 \
      -strip "$out_dir/$name.png"
command -v optipng >/dev/null && optipng -quiet "$out_dir/$name.png" || true

echo "$out_dir/$name.png $("$im" "$out_dir/$name.png" -format '%wx%h' info:)"
