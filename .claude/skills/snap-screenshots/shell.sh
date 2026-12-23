#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Record the README's hero image, the Workplace Shell as the session's
# desktop, with no display: doc/screenshots/wps_task_bar_launchpad.webp.
#
#   shell.sh [out.webp]
#
# Run it from the repository root after `cargo build` and `make -C apps`.
# snap.sh cannot take this one: only the program in C:\WARPINE\SHELL may
# create the Shell's pipe, so the Shell runs from a scratch drive C the apps
# are installed on. It opens the Drives folder and drive C's root from the
# LaunchPad, starts the Text Editor and types a line, then opens the Task
# Bar's Warpine menu. The whole screen, untrimmed.
set -euo pipefail

out=${1:-doc/screenshots/wps_task_bar_launchpad.webp}
bin=${WARPINE_BIN:-target/debug/warpine}
command -v img2webp > /dev/null || { echo "shell: img2webp (package webp) not found" >&2; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/home"
mkdir -p "$work/home/warpine/drive_c/Desktop" "$work/f"
make -s -C apps install DRIVE_C="$work/home/warpine/drive_c" > /dev/null

{
    cat <<'STEPS'
1500 move 700 420
2000 glide 700 420 519 735 600
2700 click 519 735
3600 glide 519 735 138 182 600
4300 dblclick 138 182
5800 glide 138 182 475 735 700
6600 click 475 735
STEPS
    t=8100
    # A step's text is trimmed, so a space goes inside one.
    for c in H e l l "o f" r o "m W" a r p i n e '!'; do echo "$t text $c"; t=$((t + 90)); done
    echo "$((t + 700)) glide 475 735 52 14 900"
    echo "$((t + 1800)) click 52 14"
    echo "$((t + 3300)) key esc"
    for ((f = 1500; f <= 13000; f += 40)); do printf '%d pdump %s/f/f-%06d.ppm\n' "$f" "$work" "$f"; done
    echo "13300 quit"
} | sort -n -s -k1,1 > "$work/session.script"

XDG_DATA_HOME="$work/home" XDG_STATE_HOME="$work/home" XDG_RUNTIME_DIR="$work/home" \
SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy RUST_LOG=error WARPINE_COUNTRY=1 WARPINE_CODEPAGE=437 \
WARPINE_NOTIFICATIONS=desktop WARPINE_ANIMATIONS=off WARPINE_GUI_SCRIPT="$work/session.script" \
    setsid timeout 90 "$bin" "$work/home/warpine/drive_c/WARPINE/SHELL/WPSHELL.EXE" /DESKTOP > /dev/null 2> "$work/stderr.log" || true

frames=("$work"/f/f-*.ppm)
[ -s "${frames[0]}" ] || { echo "shell: no frames were written:" >&2; tail -5 "$work/stderr.log" >&2; exit 1; }
# Lossy where the wallpaper shows, lossless where that is smaller: a photo
# makes a lossless file ten times as large.
img2webp -loop 0 -mixed -q 90 -d 40 "${frames[@]}" -o "$out" > /dev/null 2>&1
echo "$out ${#frames[@]} frames"
