#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tools/old_data.sh - keep what a release left on a user's disk, so that every
# later Warpine is tested with it (ADR-0252).
#
#   tools/old_data.sh v0.7.0
#
# The release's tag is taken from git into a scratch folder and built there
# with GCC and the guest's Rust. Its own Warpine then runs, as a user would
# run it: samples/kept_data_test (today's, built with the release's SDK),
# a signed package the user trusts and allowed its dangerous grant, the
# input methods that learn, `warpine --settings`, and the Workplace Shell as
# the desktop. What lies in the data, state and configuration folders
# afterwards, but for the installed programs, goes to
# tests/old_data/TAG.tar.gz with its extended attributes;
# `what_an_old_release_left_still_opens` (tests/integration/old_data.rs)
# reads it. It is committed and never made again: a later build would no
# longer make old data. So a file that is there is refused.
#
# The vendored inputs are this tree's (vendor/); gpg, tar and the guest
# crates' nightly Rust are needed.

set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TAG=${1:?usage: tools/old_data.sh TAG}
OUT=$ROOT/tests/old_data/$TAG.tar.gz
die() { echo "old_data.sh: $*" >&2; exit 1; }
git -C "$ROOT" rev-parse -q --verify "refs/tags/$TAG" > /dev/null || die "no tag $TAG"
[ ! -e "$OUT" ] || die "$OUT is there: old data is not made again"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/od.XXXXXX")
# The session's servers may outlive the last program: this build's are ended.
ended() { for p in $(pgrep -x warpine || true); do case $(readlink "/proc/$p/exe" || true) in "$WORK"/*) kill "$p" 2> /dev/null || true ;; esac; done; }
trap 'ended; gpgconf --homedir "$WORK/gpg" --kill all 2> /dev/null || true; rm -rf "${WORK:?}"' EXIT
mkdir "$WORK/tree" "$WORK/made" "$WORK/pkg" "$WORK/keep" "$WORK/log"
mkdir -m 700 "$WORK/gpg" "$WORK/run"
git -C "$ROOT" archive "$TAG" | tar x -C "$WORK/tree"
cd "$WORK/tree"
for v in "$ROOT"/vendor/*; do [ -e "vendor/$(basename "$v")" ] || ln -s "$v" vendor/; done
CARGO_INCREMENTAL=0 CARGO_TARGET_DIR=$WORK/target cargo build -q --bins
BIN=$WORK/target/debug
export LX_LINK=$BIN/lx_link OS2RC=$BIN/os2rc
SET="CC=gcc LX_LINK=$LX_LINK OS2_RC=$OS2RC OS2_MSG=$BIN/os2msg OS2_WAP=$BIN/wap SOMIDL=$BIN/somidl"

# Today's: a release since 0.9.0 has one of its own.
mkdir -p samples/kept_data_test
cp "$ROOT/samples/kept_data_test/kept_data_test.c" samples/kept_data_test/
OUT_TAG=old samples/build_sdk.sh gcc kept_data_test > "$WORK/log/sample"
TEST=$WORK/tree/samples/build/old/kept_data_test/kept_data_test.exe
# The package's variables are lists of words.
# shellcheck disable=SC2086
make -s -C sdk CC=gcc SOMIDL="$BIN/somidl" all > "$WORK/log/sdk"

KEEP=$WORK/keep
DRIVE_C=$KEEP/data/warpine/drive_c
mkdir -p "$DRIVE_C/DATA" "$KEEP/state" "$KEEP/config"
# What was said is in the log; a step that fails ends the script.
warpine() {
    XDG_DATA_HOME=$KEEP/data XDG_STATE_HOME=$KEEP/state XDG_CONFIG_HOME=$KEEP/config XDG_RUNTIME_DIR=$WORK/run GNUPGHOME=$WORK/gpg \
    SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy RUST_LOG=error WARPINE_NOTIFICATIONS=desktop WARPINE_COUNTRY=1 WARPINE_CODEPAGE=437 \
        timeout 120 "$BIN/warpine" "$@" 2>&1 | tee -a "$WORK/log/warpine"
}
passes() { warpine "$@" > "$WORK/log/last" || true; grep -q 'kept_data_test: done' "$WORK/log/last" && ! grep -q FAIL "$WORK/log/last" || { cat "$WORK/log/last" >&2; die "$* did not pass"; }; }

echo "== a program's data"
"$BIN/os2msg" --codepage 437 "$ROOT/samples/kept_data_test/kept.txt" -o "$DRIVE_C/DATA/KEPT.MSG"
passes "$TEST" make
passes "$TEST" check

echo "== a package the user trusts"
cp "$TEST" "$WORK/pkg/KEPT.EXE"
cp "$ROOT/samples/kept_data_test/WAP.TOML" "$WORK/pkg/"
"$BIN/wap" build "$WORK/pkg" -o "$DRIVE_C/DATA/KEPT.WAP" > /dev/null
gpg --homedir "$WORK/gpg" --batch -q --passphrase '' --quick-gen-key 'A Publisher <publisher@example.org>' ed25519 cert,sign 20y
GNUPGHOME=$WORK/gpg "$BIN/wap" sign "$DRIVE_C/DATA/KEPT.WAP" > /dev/null
FINGERPRINT=$(gpg --homedir "$WORK/gpg" --batch --with-colons --list-keys | awk -F: '$1 == "fpr" { print $10; exit }')
warpine --trust-package "$DRIVE_C/DATA/KEPT.WAP" "$FINGERPRINT" > /dev/null
warpine --allow-grants "$DRIVE_C/DATA/KEPT.WAP" > /dev/null
passes "$DRIVE_C/DATA/KEPT.WAP" make package

echo "== the settings"
warpine --settings set desktop.scale 1 > /dev/null
warpine --settings deny-grant org.warpine.tests.kept 'D:\SECRET' > /dev/null

echo "== the input methods' learned words"
# The Japanese engine is one from v0.8.0 on.
engines="pinyin bopomofo"
[ ! -d apps/japanese ] || engines+=" japanese"
for engine in $engines; do
    mkdir "$WORK/made/$engine"
    # shellcheck disable=SC2086
    make -s -C "apps/$engine" $SET BUILD="$WORK/made/$engine" DRIVE_C="$WORK/made/$engine" package > "$WORK/log/$engine"
done
printf 'engine\nfocus text\ntext zhangtaiji\nkey 3\nkey 1\n' | warpine --try-engine "$WORK/made/pinyin/pinyin.wap" > /dev/null
printf 'engine\nfocus text\ntext hk4g4\nkey down\nkey 1\nkey enter\n' | warpine --try-engine "$WORK/made/bopomofo/bopomofo.wap" > /dev/null
[ ! -d apps/japanese ] || printf 'engine\nfocus text\ntext kaki\nkey space\nkey space\nkey enter\n' | warpine --try-engine "$WORK/made/japanese/japanese.wap" > /dev/null

echo "== the desktop"
for app in wpshell textedit config; do
    # shellcheck disable=SC2086
    make -s -C "apps/$app" $SET DRIVE_C="$DRIVE_C" install > "$WORK/log/$app"
done
# The desktop comes up, which writes its objects' records, and is ended.
printf '8000 quit\n' > "$WORK/shell.script"
WARPINE_GUI_SCRIPT=$WORK/shell.script warpine "$DRIVE_C/WARPINE/SHELL/WPSHELL.EXE" /DESKTOP > /dev/null || true
passes "$TEST" check

# The programs and pictures are the release's, not the user's.
rm -rf "$DRIVE_C"/WARPINE/{SHELL,APPS,SERVICES,BIN,WALLPAPERS} "$KEEP/state/warpine/services.log"
for file in $(for e in $engines; do echo "state/warpine-engine-data/org.warpine.$e/LEARNED.DAT"; done) state/warpine-package-grants/org.warpine.tests.kept \
            state/warpine-package-keys/org.warpine.tests.kept config/warpine/settings.toml data/warpine/drive_c/OS2/OS2.INI; do
    [ -s "$KEEP/$file" ] || { find "$KEEP" -type f >&2; die "$file is not there"; }
done
mkdir -p "$(dirname "$OUT")"
tar -C "$KEEP" --xattrs --xattrs-include='user.*' --sort=name --owner=0 --group=0 --numeric-owner -czf "$OUT" .
echo "$OUT: $(stat -c %s "$OUT") bytes. Now add the release to tests/integration/old_data.rs."
