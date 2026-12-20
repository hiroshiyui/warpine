#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# samples/build_we.sh - build every sample that has a WE (64-bit) build,
# and Warpine's own applications as WE programs, in one go.
#
#   samples/build_we.sh [-B] [--apps] [sample...]
#
# A sample has a WE build when its Makefile uses the SDK's OS2_WE_
# variables (its `we` target where it has one, else its default target)
# or when it has a we.mk. With no sample named, all of them are built and
# the applications too (`make -C apps we`); --apps builds the applications
# beside the samples named. -B rebuilds everything (make -B), which shows
# what a changed header breaks.
#
# Only failures are printed: the sample's name and its compiler's error
# lines. Variables in the environment (CC, LX_LINK, OS2_BUILD, ...) reach
# make as usual. Needs: cargo build --bin lx_link --bin os2rc --bin somidl
# --bin os2msg, and make -C sdk we.

set -uo pipefail
shopt -s nullglob
ROOT=$(cd "$(dirname "$0")/.." && pwd)
LOG=${WE_BUILD_LOG:-$(mktemp "${TMPDIR:-/tmp}/build_we.XXXXXX.log")}
: > "$LOG"

rebuild=()
apps=0
names=()
for a in "$@"; do
    case "$a" in
        -B) rebuild=(-B) ;;
        --apps) apps=1 ;;
        -*) echo "build_we.sh: unknown option $a" >&2; exit 2 ;;
        *) names+=("$a") ;;
    esac
done
if [ ${#names[@]} -eq 0 ]; then
    apps=1
    for mk in "$ROOT"/samples/*/Makefile; do
        grep -q 'OS2_WE_' "$mk" && names+=("$(basename "$(dirname "$mk")")")
    done
    for mk in "$ROOT"/samples/*/we.mk; do names+=("$(basename "$(dirname "$mk")")"); done
fi

built=0
failed=()
# run NAME make-arguments...: one build, its output in the log under NAME.
run() {
    local name=$1 from
    shift
    echo "== $name" >> "$LOG"
    from=$(wc -l < "$LOG")
    if make "${rebuild[@]}" "$@" >> "$LOG" 2>&1; then
        built=$((built + 1))
    else
        failed+=("$name")
        echo "FAILED $name"
        tail -n +"$((from + 1))" "$LOG" | grep -E '(error|warning):|\*\*\* ' | cut -c1-300 | head -12 | sed 's/^/    /'
    fi
}

for name in "${names[@]}"; do
    dir=$ROOT/samples/$name
    if [ ! -d "$dir" ]; then echo "build_we.sh: no sample $name" >&2; failed+=("$name"); continue; fi
    did=0
    if [ -f "$dir/Makefile" ] && grep -q 'OS2_WE_' "$dir/Makefile"; then
        if grep -q '^we:' "$dir/Makefile"; then run "$name" -C "$dir" we; else run "$name" -C "$dir"; fi
        did=1
    fi
    if [ -f "$dir/we.mk" ]; then run "$name (we.mk)" -C "$dir" -f we.mk; did=1; fi
    if [ $did -eq 0 ]; then echo "build_we.sh: $name has no WE build" >&2; failed+=("$name"); fi
done
if [ $apps -eq 1 ]; then run "apps" -C "$ROOT/apps" we; fi

echo "build_we.sh: $built built, ${#failed[@]} failed (log: $LOG)"
[ ${#failed[@]} -eq 0 ]
