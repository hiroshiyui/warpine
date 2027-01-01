#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tools/run_sample.sh - run a sample under Warpine and sum up its output.
#
#   tools/run_sample.sh [-t SECONDS] [-v] PROGRAM.EXE [ARGUMENT...]
#
# The program runs on SDL's dummy video driver, without the crash dialog,
# under a timeout (30 s; -t). Printed: how many ok lines it wrote, each
# line with FAIL or skip in it, its last line, and its exit code; -v
# prints its whole output first. Variables in the environment
# (WARPINE_HIGH_MEMORY=area, WARPINE_GUI_SCRIPT, ...) reach Warpine.
# A sample's notifications stay on Warpine's desktop, not the host's
# (WARPINE_NOTIFICATIONS).
#
# A session's servers (the bus, the desktop) end by themselves some
# seconds after their last client: the script waits for that, up to 20 s,
# and reports how many Warpine processes the run left (those that were
# running before it are counted apart). It stops none.
#
# Exit code: 1 when a line has FAIL in it or Warpine timed out, else 0.
# WARPINE_BIN names the binary (default: target/debug/warpine).

set -uo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=${WARPINE_BIN:-$ROOT/target/debug/warpine}
seconds=30
verbose=0
while [ $# -gt 0 ]; do
    case "$1" in
        -t) seconds=$2; shift 2 ;;
        -v) verbose=1; shift ;;
        -*) echo "run_sample.sh: unknown option $1" >&2; exit 2 ;;
        *) break ;;
    esac
done
if [ $# -eq 0 ]; then echo "usage: tools/run_sample.sh [-t SECONDS] [-v] PROGRAM.EXE [ARGUMENT...]" >&2; exit 2; fi
if [ ! -x "$BIN" ]; then echo "run_sample.sh: no $BIN (cargo build)" >&2; exit 2; fi

OUT=$(mktemp "${TMPDIR:-/tmp}/run_sample.XXXXXX.out")
# The Warpine processes there before the run are someone else's (a test
# suite, another session): only new ones are waited for and counted.
before=" $(pgrep -x warpine | tr '\n' ' ')"
SDL_VIDEODRIVER=${SDL_VIDEODRIVER:-dummy} SDL_AUDIODRIVER=${SDL_AUDIODRIVER:-dummy} \
WARPINE_NOTIFICATIONS=${WARPINE_NOTIFICATIONS:-desktop} WARPINE_CRASH_DIALOG=${WARPINE_CRASH_DIALOG:-off} RUST_LOG=${RUST_LOG:-error} \
    timeout "$seconds" "$BIN" "$@" > "$OUT" 2> "$OUT.err" < /dev/null
code=$?
[ $verbose -eq 1 ] && cat "$OUT"

# "ok" opens a check's line in most samples ("ok   what"); some end it
# (": ok").
oks=$(grep -cE '(^ok[ :]|: ok\r?$)' "$OUT" || true)
echo "ok lines: $oks"
grep -nE 'FAIL|^skip |: skip' "$OUT" | cut -c1-240
last=$(tr -d '\r' < "$OUT" | grep -v '^$' | tail -1 | cut -c1-200)
echo "last line: $last"
if [ $code -eq 124 ]; then echo "exit code: timed out after $seconds s"; else echo "exit code: $code"; fi
if grep -q 'Warpine Guest Crash Dump' "$OUT" "$OUT.err"; then
    echo "crashed: $(grep -h -m1 '^Context' "$OUT" "$OUT.err" | head -1)"
fi

left=0
others=0
for _ in $(seq 1 20); do
    left=0
    others=0
    for pid in $(pgrep -x warpine); do
        case "$before" in *" $pid "*) others=$((others + 1)) ;; *) left=$((left + 1)) ;; esac
    done
    [ "$left" -eq 0 ] && break
    sleep 1
done
echo "warpine processes left by this run: $left (others running: $others)"
echo "output: $OUT (stderr: $OUT.err)"
if [ $code -eq 124 ] || grep -q 'FAIL' "$OUT"; then exit 1; fi
exit 0
