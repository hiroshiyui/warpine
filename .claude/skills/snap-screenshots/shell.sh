#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Record the README's hero image, the Workplace Shell as the session's
# desktop, with no display: doc/screenshots/wps_task_bar_launchpad.webp.
#
#   shell.sh [out.webp]
#
# Run it from the repository root after `cargo build`, `make -C apps` and
# `./vendor/setup_chewing.sh`.
# snap.sh cannot take this one: only the program in C:\WARPINE\SHELL may
# create the Shell's pipe, so the Shell runs from a scratch drive C the apps
# are installed on. It opens the Drives folder and drive C's root from the
# LaunchPad, starts the Text Editor and types an English sentence and one in
# Chinese with the Bopomofo engine, two characters of it chosen from the
# list, then opens the Task Bar's Warpine menu. The whole screen, untrimmed.
set -euo pipefail

out=${1:-doc/screenshots/wps_task_bar_launchpad.webp}
bin=${WARPINE_BIN:-target/debug/warpine}
command -v img2webp > /dev/null || { echo "shell: img2webp (package webp) not found" >&2; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/home"
mkdir -p "$work/home/warpine/drive_c/Desktop" "$work/f"
make -s -C apps install DRIVE_C="$work/home/warpine/drive_c" > /dev/null
make -s -C apps/bopomofo install-package DRIVE_C="$work/home/warpine/drive_c" > /dev/null 2>&1
[ -s "$work/home/warpine/drive_c/WARPINE/APPS/BOPOMOFO.WAP" ] || { echo "shell: no Bopomofo package (./vendor/setup_chewing.sh)" >&2; exit 2; }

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
    t=8300
    step() { echo "$t $1"; t=$((t + $2)); }
    # Bopomofo by its keys, `_` the space of the first tone.
    keys() { local k; for k in "$@"; do if [ "$k" = _ ]; then step "key space" 110; else step "text $k" 110; fi; done; }
    # The list opened, and its entry $1 taken.
    choose() { t=$((t + 300)); step "key down" 900; step "text $1" 300; step "key end" 250; }
    step "key ctrl+space" 700   # the engine off
    line='When the going gets tough, the tough get going.'
    # A step's text is trimmed, so a space goes inside one.
    for ((i = 0; i < ${#line}; i++)); do
        if [ "${line:i+1:1}" = ' ' ]; then step "text ${line:i:3}" 85; i=$((i + 2)); else step "text ${line:i:1}" 85; fi
    done
    t=$((t + 300)); step "key enter" 500; step "key ctrl+space" 700
    # 歲寒，然後知松柏之後凋也。
    keys n j o 4 c 0 6 '<' b 0 6 c . 4 5 _; choose 1
    keys n j / _ 1 i 6 5 _ c . 4 2 u l _; choose 2
    keys u , 3 '>'
    t=$((t + 900)); step "key enter" 0
    echo "$((t + 700)) glide 475 735 52 14 900"
    echo "$((t + 1800)) click 52 14"
    echo "$((t + 3300)) key esc"
    for ((f = 1500; f <= t + 4400; f += 40)); do printf '%d pdump %s/f/f-%06d.ppm\n' "$f" "$work" "$f"; done
    echo "$((t + 4700)) quit"
} | sort -n -s -k1,1 > "$work/session.script"

XDG_DATA_HOME="$work/home" XDG_STATE_HOME="$work/home" XDG_RUNTIME_DIR="$work/home" \
SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy RUST_LOG=error WARPINE_COUNTRY=1 WARPINE_LANGUAGE=en_US WARPINE_CODEPAGE=1208 WARPINE_INPUT_ENGINE=org.warpine.bopomofo \
WARPINE_NOTIFICATIONS=desktop WARPINE_ANIMATIONS=on WARPINE_GUI_SCRIPT="$work/session.script" \
    setsid timeout 90 "$bin" "$work/home/warpine/drive_c/WARPINE/SHELL/WPSHELL.EXE" /DESKTOP > /dev/null 2> "$work/stderr.log" || true

frames=("$work"/f/f-*.ppm)
[ -s "${frames[0]}" ] || { echo "shell: no frames were written:" >&2; tail -5 "$work/stderr.log" >&2; exit 1; }
# Lossy where the wallpaper shows, lossless where that is smaller: a photo
# makes a lossless file ten times as large.
# Equal frames become one. One where more turns white than a text cursor,
# to be in the next as it was, caught a control erased and not yet drawn
# (doc/TODOs.md): left out.
python3 -I - "$work/args" "$out" "${frames[@]}" <<'PY'
import sys
args, out, files = sys.argv[1], sys.argv[2], sys.argv[3:]
def flashed(before, now, after):
    row = 3 * 1024
    return sum(n == 255 and b != 255 and b == a
               for at in range(0, len(now), row) if before[at:at + row] != now[at:at + row]
               for b, n, a in zip(before[at:at + row], now[at:at + row], after[at:at + row])) > 300
shots = []
for f in files:
    data = open(f, 'rb').read()
    if shots and shots[-1][2] == data: shots[-1][1] += 40
    else: shots.append([f, 40, data])
kept = shots[:1]
for now, after in zip(shots[1:], shots[2:] + [None]):
    if after and now[1] == 40 and flashed(kept[-1][2], now[2], after[2]): kept[-1][1] += 40
    else: kept.append(now)
with open(args, 'w') as f:
    f.write('-loop 0 -mixed ' + ' '.join(f'-d {ms} -lossy -q 85 -m 4 {name}' for name, ms, _ in kept) + f' -o {out}\n')
print(f'{out}: {len(kept)} frames of {len(files)}, {len(shots) - len(kept)} half painted, {sum(k[1] for k in kept) / 1000} s')
PY
img2webp "$work/args" > /dev/null 2>&1
