#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# ci/measure_smoothness.sh - measure how smooth Warpine is on a real desktop.
#
#   ci/measure_smoothness.sh [scenario...]    # from the repository, in a desktop session
#
# Runs scripted scenarios on the session's real display (Wayland or X11)
# and prints the desktop server's frame statistics for each:
# - frame intervals while the screen changes (p50 / p95 / p99 / max);
# - the refreshes they missed (an interval over 1.5 display frames);
# - input-to-present latency.
# Scenarios: drag (a window dragged by its title bar), resize (a corner
# dragged back and forth), scroll (the mouse wheel over a long MLE, down and
# up by turns), type
# (letters typed into a dialog's entry field: a key that changes nothing
# on screen, such as a space at a field's end, would wait for the next
# key's present and count as latency). Each lasts about 7 s so one 5-s report
# falls inside it; a GUI script drives it, so the host's own mouse and
# keyboard are ignored meanwhile.
#
# Windows open on the desktop for a few seconds each. Drive C and the
# session directories are scratch ones in target/smoothness, never the
# user's. Needs KVM, a desktop session and the Open Watcom samples.
set -uo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$ROOT"
OUT="$ROOT/target/smoothness"
mkdir -p "$OUT"
BIN=${WARPINE_BIN:-target/debug/warpine}

if [ "${SDL_VIDEODRIVER:-}" = dummy ]; then
    echo "measure_smoothness.sh: SDL_VIDEODRIVER is dummy: this measures no real display" >&2
    exit 2
fi
[ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] || { echo "measure_smoothness.sh: no desktop session" >&2; exit 2; }
[ -e /dev/kvm ] || { echo "measure_smoothness.sh: /dev/kvm is missing" >&2; exit 2; }
[ -x "$BIN" ] || { echo "measure_smoothness.sh: $BIN missing; run cargo build" >&2; exit 2; }

# name | sample | script steps (';' between), times in ms
scenario() {
    case "$1" in
        # Moves every 4 ms (`step`), as often as a real mouse reports.
        drag)   echo "samples/pm_shapes_test/pm_shapes_test.exe|0 step 4;1000 move 300 42;1200 drag 300 42 600 300 2500;3900 drag 600 300 300 42 2500" ;;
        resize) echo "samples/pm_shapes_test/pm_shapes_test.exe|0 step 4;1000 move 669 509;1200 drag 669 509 450 350 2500;3900 drag 450 350 669 509 2500" ;;
        # Down and up by turns every 1.4 s, so the text never runs out.
        scroll) local s="" t
                for t in $(seq 1200 16 7000); do
                    if [ $(( (t - 1200) / 1400 % 2 )) -eq 0 ]; then s="$s;$t wheel 280 440 -1"; else s="$s;$t wheel 280 440 1"; fi
                done
                echo "samples/pm_mle_scroll_test/pm_mle_scroll_test.exe|1000 move 280 440$s" ;;
        type)   local s="" t c i=0 text="thequickbrownfoxjumpsoverthelazydog"
                for t in $(seq 1200 80 7000); do
                    c=${text:$((i % ${#text})):1}
                    s="$s;$t text $c"
                    i=$((i + 1))
                done
                echo "samples/pm_dialog_test/pm_dialog_test.exe|1000 key ctrl+d$s" ;;
        *) return 1 ;;
    esac
}

SCENARIOS=("$@")
[ ${#SCENARIOS[@]} -gt 0 ] || SCENARIOS=(drag resize scroll type)
SUMMARY="$OUT/summary.txt"
: > "$SUMMARY"
for name in "${SCENARIOS[@]}"; do
    spec=$(scenario "$name") || { echo "unknown scenario: $name" >&2; continue; }
    sample=${spec%%|*}
    steps=${spec#*|}
    [ -f "$sample" ] || { echo "$name: $sample missing (make -C $(dirname "$sample"))" | tee -a "$SUMMARY"; continue; }
    home="$OUT/$name.home"
    rm -rf "$home"; mkdir -m 700 "$home"
    rm -f "$OUT/$name.server.log"
    printf '%s\n' "$steps" | tr ';' '\n' | sed '/^$/d' > "$OUT/$name.script"
    echo "7600 quit" >> "$OUT/$name.script"
    XDG_DATA_HOME="$home" XDG_RUNTIME_DIR="$home" XDG_STATE_HOME="$home" \
    RUST_LOG="warpine::gui=debug,info" WARPINE_COUNTRY=1 WARPINE_LANGUAGE=en_US WARPINE_CODEPAGE=437 WARPINE_ANIMATIONS=off \
    WARPINE_GUI_SCRIPT="$OUT/$name.script" WARPINE_DESKTOP_LOG="$OUT/$name.server.log" \
        timeout 60 "$BIN" "$sample" > "$OUT/$name.out" 2> "$OUT/$name.log"
    # The desktop server is its own process; its log is a file of its own.
    sleep 1
    refresh=$(grep -ao 'display refresh [^ ]* Hz' "$OUT/$name.server.log" 2>/dev/null | head -1)
    report=$(grep -a 'desktop server: [0-9.]* s:' "$OUT/$name.server.log" 2>/dev/null | sed 's/.*desktop server: //' | head -1)
    {
        echo "== $name ($refresh)"
        echo "${report:-no report (see $OUT/$name.server.log)}" | tr ';' '\n' | sed 's/^ */  /'
    } | tee -a "$SUMMARY"
done
echo "summary: $SUMMARY"
