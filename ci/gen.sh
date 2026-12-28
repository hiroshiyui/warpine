#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# ci/gen.sh - Warpine's generators and their checks in one go, one line
# for each.
#
#   ci/gen.sh            # the checks: nothing is written
#   ci/gen.sh write      # regenerate what follows the headers, then check
#   ci/gen.sh render     # also render the architecture diagram (gen_arch
#                        # needs Graphviz)
#
# write runs gen_api's gen-we-calls (src/loader/we_calls.rs) and
# gen-rust-sys (the Rust crate's bindings, with clang): run it after a
# header of sdk/include changes; and gen-marks (the manual's list of what
# is stable, ADR-0243), and gen-record, which adds what is new to
# targets/api_record.txt and refuses when a stable thing changed; and
# gen-abuse (the calls samples/api_abuse misuses, ADR-0244); and
# gen_compat's render (the compatibility chart, and the manual's list of
# what becomes of the missing calls, ADR-0245). The checks are gen_api's check,
# validate-doc, check-headers, check-marks, check-record, check-abuse, check-we-calls and
# check-rust-sys, and
# gen_arch's, gen_compat's, gen_vulkan's, gen_gl's and gen_locales' checks (the last three
# need vendor/setup_vulkan_headers.sh, vendor/setup_opengl_registry.sh and
# vendor/setup_cldr.sh once, else they skip). A failing step prints its output; the exit code is
# the number of failed steps.

set -uo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT" || exit 2
mode=${1:-check}
case "$mode" in check|write|render) ;; *) echo "usage: ci/gen.sh [check|write|render]" >&2; exit 2 ;; esac

cargo build -q --bin gen_api --bin gen_arch --bin gen_compat --bin gen_vulkan --bin gen_gl --bin gen_locales || { echo "FAILED: building the generators"; exit 1; }
failed=0
# step BINARY SUBCOMMAND: run it, print its summary line (its last line
# that says something), or all of its output when it fails.
step() {
    local out
    if out=$(cargo run -q --bin "$1" -- "$2" 2>&1); then
        # Its line with the check mark, else its last line.
        printf 'ok      %-9s %-15s %s\n' "$1" "$2" "$( { printf '%s\n' "$out" | grep -m1 '✓' || printf '%s\n' "$out" | grep -v '^ *$' | tail -1; } | cut -c1-150)"
    else
        printf 'FAILED  %-9s %-15s\n' "$1" "$2"
        printf '%s\n' "$out" | sed 's/^/    /' | head -40
        failed=$((failed + 1))
    fi
}

if [ "$mode" != check ]; then
    step gen_api gen-we-calls
    step gen_api gen-rust-sys
    step gen_api gen-marks
    step gen_api gen-record
    step gen_api gen-abuse
    step gen_compat render
    [ -e vendor/vulkan/vk.xml ] && step gen_vulkan write
    [ -e vendor/opengl/gl.xml ] && step gen_gl write
    [ -e vendor/cldr/VERSION ] && step gen_locales write
fi
if [ "$mode" = render ]; then
    step gen_arch render
fi
step gen_api check
step gen_api validate-doc
step gen_api check-headers
step gen_api check-marks
step gen_api check-record
step gen_api check-abuse
step gen_api check-we-calls
step gen_api check-rust-sys
step gen_arch check
step gen_compat check
step gen_vulkan check
step gen_gl check
step gen_locales check
[ $failed -eq 0 ] && echo "gen.sh: all steps ok" || echo "gen.sh: $failed step(s) failed"
exit $failed
