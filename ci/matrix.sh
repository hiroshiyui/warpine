#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# ci/matrix.sh - one entry of the CI matrix (ADR-0106), run in the image
# vendor/setup_ci_image.sh builds (ci/run.sh starts it there):
#
#   ci/matrix.sh watcom   # Open Watcom's samples: every unit test, the integration tests on the samples
#   ci/matrix.sh own-builds  # the integration tests that build their own programs (tests/integration/own_builds.rs)
#   ci/matrix.sh push     # what githooks/pre-push runs: the changed samples (CI_SAMPLES) from GCC and clang, then the whole suite, with the samples already built
#   ci/matrix.sh sdk-samples  # the first part of it alone (CI_SAMPLES="pm_focus_test" ci/run.sh sdk-samples)
#   ci/matrix.sh lint     # clippy, the generators, cargo deny with advisories (no KVM)
#   ci/matrix.sh fuzz-1   # a third of the fuzz targets for a minute each (fuzz-2, fuzz-3 the rest)
#   ci/matrix.sh gcc      # every C sample from the pinned GCC, the integration tests on them
#   ci/matrix.sh clang    # the same with the pinned clang
#   ci/matrix.sh fuzz     # every fuzz target for FUZZ_SECONDS (default 600), seeded from Open Watcom's and GCC's samples
#   ci/matrix.sh abuse    # every stable call wrongly, with ABUSE_SEEDS (default 10) new seeds, then a release build (ADR-0244)
#
# The entries run in parallel on GitHub (ADR-0106 addendum, 2026-12-09:
# the slowest decides how long a run takes); ci/run.sh runs them in turn.
#
# CI_JOBS (default 2) sets cargo's jobs and the test threads. Each Warpine
# a test starts runs under the tests' own timeouts; the entry fails if any
# is left when the tests end.
set -euo pipefail

MODE=${1:?usage: ci/matrix.sh watcom|own-builds|push|sdk-samples|lint|fuzz-1|fuzz-2|fuzz-3|gcc|clang|fuzz|abuse|probe}
JOBS=${CI_JOBS:-2}
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$ROOT"

[ "$MODE" = lint ] || [ -c /dev/kvm ] || { echo "ci/matrix.sh: /dev/kvm is missing; the tests would skip" >&2; exit 1; }

export CARGO_BUILD_JOBS=$JOBS CARGO_TERM_COLOR=never
export SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy
# Packages' namespaces (ADR-0169): their tests fail here rather than skip
# when the container allows no user namespaces, so CI is known to run them.
export WARPINE_REQUIRE_NAMESPACES=1
# IPv6 (ADR-0181): its tests skip without an IPv6 loopback; here they fail
# instead, so a green run shows they ran.
export WARPINE_REQUIRE_IPV6=1
# WE programs' high memory (ADR-0187, ADR-0203): its checks skip where the
# host refuses the reservation (strict overcommit); here they fail instead.
export WARPINE_REQUIRE_HIGH_MEMORY=1
# Vulkan and OpenGL (ADR-0217): the image has lavapipe and Mesa's software
# OpenGL, own-builds fetches Vulkan's headers.
# (`push` takes the working tree as it is, headers or none.)
[ "$MODE" = push ] || [ "$MODE" = sdk-samples ] || export WARPINE_REQUIRE_VULKAN=1
# Drive C and the session directories: a fresh place, never a home's.
SCRATCH=$(mktemp -d)
trap 'rm -rf -- "$SCRATCH"' EXIT
chmod 700 "$SCRATCH"
export XDG_DATA_HOME="$SCRATCH" XDG_RUNTIME_DIR="$SCRATCH"
# (A home may be the tree itself here: a unit test loads the driver.)
export MESA_SHADER_CACHE_DISABLE=true

step() { echo; echo "=== $* ==="; }

# The tests that build the programs they run: the same in every entry, so
# only own-builds runs them (ADR-0106 addendum, 2026-12-22).
OWN_BUILDS=own_builds::

# changed_samples: the samples a push changes (CI_SAMPLES="NAME NAME"),
# built with GCC and clang and tested, before the long suite, which has Open Watcom's builds
# only: what fails there would show on CI (ADR-0106 addendum, 2026-12-30).
# CI_SDK_CHANGED=1: every sample is built, as the SDK is part of each.
changed_samples() {
    local names cc
    read -ra names <<< "${CI_SAMPLES:-}"
    set -- "${names[@]}"
    [ $# -gt 0 ] || [ "${CI_SDK_CHANGED:-}" = 1 ] || return 0
    # (Not from a process substitution: its failure would go unseen.)
    local tests
    tests=$(ci/sample_tests.sh "$@")
    names=()
    [ -z "$tests" ] || mapfile -t names <<< "$tests"
    [ "${CI_SDK_CHANGED:-}" != 1 ] || set --
    for cc in gcc clang; do
        step "$cc: ${*:-every sample, as the SDK changed}"
        OUT_TAG="ci-$cc" samples/build_sdk.sh "$cc" "$@"
        [ ${#names[@]} -gt 0 ] || continue
        step "$cc: the ${#names[@]} tests of the samples changed"
        WARPINE_SAMPLES="ci-$cc" cargo test --test integration -- --test-threads="$JOBS" --exact "${names[@]}"
    done
}

# The fuzz targets CI runs, in the three shares fuzz-1, fuzz-2 and fuzz-3
# (every third one, from the first, second or third): every target of
# fuzz/, so a new one is never left out (code review 2026-12-09: a list
# here had left out 13, lx_fixup among them).
mapfile -t FUZZ_TARGETS < <(ls fuzz/fuzz_targets | sed -n 's/\.rs$//p' | sort)

# fuzz_all SECONDS TARGET...: each target for SECONDS, seeded from the
# samples built (fuzz/). A crash prints its input to rerun.
fuzz_all() {
    local seconds=$1
    shift
    step "fuzzing, $seconds s per target: $*"
    fuzz/seed.sh
    for target in "$@"; do
        if ! FUZZ_TARGET_DIR="$CARGO_TARGET_DIR/fuzz" fuzz/run.sh "$target" "$seconds" >"$CARGO_TARGET_DIR/fuzz-$target.log" 2>&1; then
            tail -40 "$CARGO_TARGET_DIR/fuzz-$target.log"
            for crash in fuzz/artifacts/"$target"/*; do
                [ -f "$crash" ] && { echo "input $crash (base64):"; base64 -w 76 "$crash"; }
            done
            echo "ci/matrix.sh: fuzz target $target failed" >&2
            exit 1
        fi
        grep -h "^Done" "$CARGO_TARGET_DIR/fuzz-$target.log" || true
    done
}

# The host's processor and KVM settings, for runners that cannot run PAE
# guests (ADR-0131 addendum): is nested paging (npt / ept) on?
step "host"
grep -m1 "model name" /proc/cpuinfo || true
uname -r
for p in /sys/module/kvm_amd/parameters/npt /sys/module/kvm_amd/parameters/nested \
         /sys/module/kvm_intel/parameters/ept /sys/module/kvm_intel/parameters/nested; do
    [ -r "$p" ] && echo "$p: $(cat "$p")"
done
true

if [ "$MODE" != lint ]; then
    step "build"
    cargo build --bins
fi

case "$MODE" in
    watcom)
        step "Open Watcom (pinned snapshot) and its samples"
        ./vendor/setup_watcom.sh
        make -C samples
        # bitwiseworks' LIBCn, LIBCx and GCC runtime as regression inputs
        # (ADR-0175 addendum), so that ported_libcn_tools_load does not skip.
        step "ported software (pinned packages)"
        ./vendor/setup_ported.sh
        # Mozc's dictionary (pinned commit), so that the test of the Japanese
        # engine's conversion does not skip.
        step "Mozc's dictionary (pinned commit)"
        ./vendor/setup_mozc.sh
        step "unit and integration tests"
        cargo test -- --test-threads="$JOBS" --skip "$OWN_BUILDS"
        ;;
    own-builds)
        # Some of them run Open Watcom's samples beside their own programs
        # or compare with its compiler.
        step "Open Watcom (pinned snapshot) and its samples"
        ./vendor/setup_watcom.sh
        make -C samples
        # LLVM's libc++ (pinned release), so libcxx_from_clang does not skip.
        step "libc++ (pinned release)"
        ./vendor/setup_libcxx.sh
        # libchewing and its dictionary (pinned commits), so the tests of the
        # Bopomofo engine do not skip.
        step "libchewing (pinned commits)"
        ./vendor/setup_chewing.sh
        step "Mozc's dictionary (pinned commit)"
        ./vendor/setup_mozc.sh
        # Khronos' Vulkan headers (pinned commit), so that Vulkan's tests do
        # not skip.
        step "Vulkan headers (pinned commit)"
        ./vendor/setup_vulkan_headers.sh
        step "integration tests that build their own programs"
        cargo test --test integration -- --test-threads="$JOBS" "$OWN_BUILDS"
        ;;
    sdk-samples)
        changed_samples
        ;;
    push)
        # The whole suite on the working tree, before a push: CI's
        # compilers, so that what a newer host compiler lets pass fails
        # here and not on CI. Open Watcom's samples are the working tree's.
        changed_samples
        step "unit and integration tests"
        cargo test -- --test-threads="$JOBS"
        ;;
    lint)
        step "clippy"
        cargo clippy --all-targets -- -D warnings
        step "generators"
        cargo run -q --bin gen_api -- check
        cargo run -q --bin gen_api -- validate-doc
        cargo run -q --bin gen_api -- check-headers
        cargo run -q --bin gen_api -- check-record
        cargo run -q --bin gen_arch -- check
        # Khronos' registry (pinned commit), which the Vulkan tables follow.
        ./vendor/setup_vulkan_headers.sh
        cargo run -q --bin gen_vulkan -- check
        ./vendor/setup_opengl_registry.sh
        cargo run -q --bin gen_gl -- check
        ./vendor/setup_cldr.sh
        cargo run -q --bin gen_locales -- check
        # The whole dependency policy of deny.toml, advisories included
        # (the pre-commit hook checks only what needs no network).
        step "dependency policy (cargo deny, with advisories)"
        cargo deny --log-level error check
        (cd fuzz && cargo deny --log-level error check)
        ;;
    fuzz-1|fuzz-2|fuzz-3)
        # The parsers that read untrusted input, for 40 s each: this
        # entry's third of them, seeded from Open Watcom's samples.
        step "Open Watcom (pinned snapshot) and its samples, for the seeds"
        ./vendor/setup_watcom.sh
        make -C samples
        share=${MODE#fuzz-}
        mine=()
        for i in "${!FUZZ_TARGETS[@]}"; do
            [ $((i % 3 + 1)) = "$share" ] && mine+=("${FUZZ_TARGETS[$i]}")
        done
        # 40 s each keeps an entry as long as the minute each did with
        # fewer targets.
        fuzz_all "${FUZZ_SECONDS:-40}" "${mine[@]}"
        ;;
    fuzz)
        # The weekly long runs (.github/workflows/fuzz.yml): seeds from
        # Open Watcom's and GCC's samples, then every target for
        # FUZZ_SECONDS (default ten minutes). FUZZ_SHARD=K/N runs the K-th
        # of N shares only, as each of the workflow's jobs does: 40 targets
        # of ten minutes outgrew one job's three hours (the 2026-12-14 run
        # was cancelled at its timeout).
        seconds=${FUZZ_SECONDS:-600}
        shard=${FUZZ_SHARD:-1/1}
        k=${shard%/*} n=${shard#*/}
        case "$k$n" in ''|*[!0-9]*) echo "ci/matrix.sh: FUZZ_SHARD must be K/N, not $shard" >&2; exit 2 ;; esac
        mine=()
        for i in "${!FUZZ_TARGETS[@]}"; do
            [ $((i % n + 1)) = "$k" ] && mine+=("${FUZZ_TARGETS[$i]}")
        done
        # FUZZ_BUDGET_MINUTES (the workflow sets it below its timeout): fail
        # at once, naming the fix, when this share's fuzzing alone would not
        # fit, rather than being cancelled hours later.
        if [ -n "${FUZZ_BUDGET_MINUTES:-}" ] \
            && [ $(( ${#mine[@]} * seconds )) -gt $(( FUZZ_BUDGET_MINUTES * 60 )) ]; then
            echo "ci/matrix.sh: shard $shard has ${#mine[@]} targets of $seconds s, past its budget of $FUZZ_BUDGET_MINUTES minutes; add a shard to .github/workflows/fuzz.yml" >&2
            exit 1
        fi
        step "seeds: Open Watcom's and GCC's samples"
        ./vendor/setup_watcom.sh
        make -C samples
        OUT_TAG=ci-gcc samples/build_sdk.sh gcc
        fuzz_all "$seconds" "${mine[@]}"
        ;;
    abuse)
        # The weekly long run of the calls under abuse (ADR-0244,
        # .github/workflows/fuzz.yml): new seeds and minutes of random
        # calls, then as users have Warpine, without the debug builds'
        # checks. A failure names its seed.
        export ABUSE_SEEDS=${ABUSE_SEEDS:-10}
        step "the calls under abuse, $ABUSE_SEEDS new seeds of each kind"
        cargo test --test integration -- --test-threads="$JOBS" "${OWN_BUILDS}abuse::"
        step "the same with a release build"
        ABUSE_SEEDS=1 cargo test --release --test integration -- --test-threads="$JOBS" "${OWN_BUILDS}abuse::"
        ;;
    probe)
        # A quick check of PAE guests on this runner (ADR-0131 addendum,
        # .github/workflows/pae-probe.yml): one and several threads, and
        # no warning in place of a failure.
        step "Open Watcom and the probe's samples"
        ./vendor/setup_watcom.sh
        for s in hello nx_test tlm_test ring_test mem_protect_test stack_grow_test; do make -C "samples/$s"; done
        step "PAE probe: hello alone, with Warpine's messages and crash dumps"
        timeout 60 cargo run --quiet -- samples/hello/hello.exe || echo "hello: exit status $?"
        for dump in "${XDG_STATE_HOME:-$HOME/.local/state}"/warpine/*; do
            if [ -f "$dump" ]; then echo "== $dump"; cat "$dump"; fi
        done
        step "PAE probe"
        cargo test --test integration -- --test-threads="$JOBS" test_hello_world test_no_execute_memory \
            test_thread_local_memory every_thread_has_a_tss_and_the_flat_segments \
            page_states_of_allocated_memory_hold thread_stacks_grow_and_run_out
        ;;
    gcc|clang)
        step "every C sample from $MODE ($("$MODE" --version | head -1))"
        # Under their own tag, apart from a workstation's own builds.
        OUT_TAG="ci-$MODE" samples/build_sdk.sh "$MODE"
        step "integration tests on the $MODE builds"
        WARPINE_SAMPLES="ci-$MODE" cargo test --test integration -- --test-threads="$JOBS" --skip "$OWN_BUILDS"
        ;;
    *)
        echo "ci/matrix.sh: unknown entry $MODE (watcom, own-builds, push, sdk-samples, lint, fuzz-1, fuzz-2, fuzz-3, gcc, clang, fuzz, abuse or probe)" >&2
        exit 2
        ;;
esac

# A desktop server stays DESKTOP_LINGER (2 s) after its last client left,
# and waits FIRST_CLIENT_TIMEOUT (10 s) for a first client that may never
# come, so a GUI test that ends just before this check can leave one for a
# while: give processes up to 20 s to end before counting them as left
# behind, and name those that stay.
for _ in $(seq 1 40); do
    LEFT=$(pgrep -c -x warpine || true)
    [ "$LEFT" = "0" ] && break
    sleep 0.5
done
if [ "$LEFT" != "0" ]; then
    echo "ci/matrix.sh: $LEFT Warpine processes are left after the tests:" >&2
    pgrep -a -x warpine >&2 || true
    exit 1
fi
echo "ci/matrix.sh $MODE: passed"
