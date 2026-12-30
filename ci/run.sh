#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# ci/run.sh - run CI matrix entries in the pinned image (ADR-0106), on a
# workstation as on the CI runner:
#
#   ci/run.sh watcom gcc clang    # (default: every entry of ci.yml, in turn)
#   FUZZ_SECONDS=600 ci/run.sh fuzz   # the weekly long fuzz runs (FUZZ_SHARD=K/N: a share)
#   ABUSE_SEEDS=10 ci/run.sh abuse    # the weekly long run of the calls under abuse (ADR-0244)
#
# Builds the image if needed (vendor/setup_ci_image.sh; with
# CI_IMAGE_PULL=1 pulls the published one first), then runs
# ci/matrix.sh in it with /dev/kvm, the repository mounted at its own
# path and the caller's user id. Cargo builds into target/ci, and the C
# samples go to samples/build/ci-<cc>, apart from a workstation's own
# builds. The network is on: cargo fetches the crates Cargo.lock pins, and
# setup_watcom.sh the pinned snapshot. CI_CARGO_HOME (GitHub's CI) puts
# cargo's own directory, where those crates are kept, in the repository,
# so that the workflow can keep it between runs. CI_MEMORY_MAX and
# CI_TASKS_MAX cap the container's memory (no swap) and tasks. CI_SAMPLES
# ("NAME NAME") and CI_SDK_CHANGED=1 are what `push` tries with GCC and clang.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$ROOT"
# CI_IMAGE_PULL=1 (GitHub's CI): the published image by its pinned digest,
# built here only when there is none (ADR-0106 addendum).
if [ "${CI_IMAGE_PULL:-}" = 1 ]; then
    "$ROOT/vendor/setup_ci_image.sh" --pull
else
    "$ROOT/vendor/setup_ci_image.sh"
fi
IMAGE=$("$ROOT/vendor/setup_ci_image.sh" --print-image)
[ $# -gt 0 ] || set -- watcom own-builds lint fuzz-1 fuzz-2 fuzz-3 gcc clang
for mode in "$@"; do
    echo "##### $mode #####"
    podman run --rm --device /dev/kvm --userns=keep-id --security-opt label=disable \
        -e CI_JOBS="${CI_JOBS:-2}" -e CARGO_TARGET_DIR="$ROOT/target/ci" \
        ${GITHUB_ACTIONS:+-e GITHUB_ACTIONS="$GITHUB_ACTIONS"} \
        ${CI_CARGO_HOME:+-e CARGO_HOME="$CI_CARGO_HOME"} \
        ${CI_MEMORY_MAX:+--memory="$CI_MEMORY_MAX" --memory-swap="$CI_MEMORY_MAX"} \
        ${CI_TASKS_MAX:+--pids-limit="$CI_TASKS_MAX"} \
        ${FUZZ_SECONDS:+-e FUZZ_SECONDS="$FUZZ_SECONDS"} \
        ${FUZZ_SHARD:+-e FUZZ_SHARD="$FUZZ_SHARD"} \
        ${FUZZ_BUDGET_MINUTES:+-e FUZZ_BUDGET_MINUTES="$FUZZ_BUDGET_MINUTES"} \
        ${ABUSE_SEEDS:+-e ABUSE_SEEDS="$ABUSE_SEEDS"} \
        ${CI_SAMPLES:+-e CI_SAMPLES="$CI_SAMPLES"} \
        ${CI_SDK_CHANGED:+-e CI_SDK_CHANGED="$CI_SDK_CHANGED"} \
        -v "$ROOT:$ROOT" -w "$ROOT" "$IMAGE" ci/matrix.sh "$mode"
done
