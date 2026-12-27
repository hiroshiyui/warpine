#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tools/old_programs.sh - keep programs built with a release's own SDK, so
# that every later Warpine is tested with them (ADR-0243).
#
#   tools/old_programs.sh v0.7.0
#
# The release's tag is taken from git into a scratch folder, its lx-link and
# os2rc are built there, and with them, its headers and its C library a few of
# its samples, with GCC. The programs go to tests/old_programs/TAG, with
# SHA256SUMS; `old_programs_still_run` (tests/integration/old_programs.rs) runs
# them. They are committed and never built again: a later compiler or linker
# would no longer make an old program. So a folder that is there is refused.

set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TAG=${1:?usage: tools/old_programs.sh TAG}
OUT=$ROOT/tests/old_programs/$TAG
git -C "$ROOT" rev-parse -q --verify "refs/tags/$TAG" > /dev/null || { echo "old_programs.sh: no tag $TAG" >&2; exit 1; }
[ ! -e "$OUT" ] || { echo "old_programs.sh: $OUT is there: old programs are not built again" >&2; exit 1; }

# 32-bit programs of samples/build_sdk.sh; samples with a Makefile, and those
# with a WE goal beside the 32-bit one.
SDK_SAMPLES="kernel2_test fs_ops_test npipe_test semquery_test shmem_test xcpt_unwind_test pm_profile_test"
MADE="c_sdk_test c_pm_test c_socket_test c_locale_test cxx_test we_callin_test we_cnr_test we_dll_test we_places we_pm_controls we_pm_test we_socket_test we_struct_test we_vio_test we_xcpt_test"
MADE_WE="c_locale_test cxx_test"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/old_programs.XXXXXX")
trap 'rm -rf "${WORK:?}"' EXIT
git -C "$ROOT" archive "$TAG" | tar x -C "$WORK"
cd "$WORK"
CARGO_INCREMENTAL=0 CARGO_TARGET_DIR=$WORK/target cargo build -q --bin lx_link --bin os2rc
export LX_LINK=$WORK/target/debug/lx_link OS2RC=$WORK/target/debug/os2rc
mkdir "$WORK/made"
# shellcheck disable=SC2086  # a list of names
OUT_TAG=old samples/build_sdk.sh gcc $SDK_SAMPLES
make -s -C sdk CC=gcc all we
build() { make -s -C "samples/$1" "${@:2}" CC=gcc LX_LINK="$LX_LINK" OS2_RC="$OS2RC" BUILD="$WORK/made/$1"; }
for s in $MADE; do mkdir "$WORK/made/$s"; build "$s"; done
for s in $MADE_WE; do build "$s" we; done
# Together in the scratch folder first: a run that fails leaves nothing.
mkdir "$WORK/kept"
for s in $SDK_SAMPLES; do cp "samples/build/old/$s/$s.exe" "$WORK/kept/"; done
find "$WORK/made" '(' -name '*.exe' -o -name '*.dll' ')' -exec cp -t "$WORK/kept" {} +
for s in $SDK_SAMPLES $MADE; do
    [ -s "$WORK/kept/$s.exe" ] || { echo "old_programs.sh: $s was not built" >&2; exit 1; }
done
for s in $MADE_WE; do
    [ -s "$WORK/kept/${s}_we.exe" ] || { echo "old_programs.sh: ${s}_we was not built" >&2; exit 1; }
done
cd "$WORK/kept"
sha256sum -- *.exe *.dll > SHA256SUMS
mkdir -p "$(dirname "$OUT")"
mv -- "$WORK/kept" "$OUT"
echo "$OUT: $(find "$OUT" -type f | wc -l) files, $(du -sh . | cut -f1), built with $(gcc --version | head -1). Now add the release to tests/integration/old_programs.rs."
