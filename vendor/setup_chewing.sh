#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_chewing.sh - libchewing and its dictionary, for the Bopomofo
# input method engine (apps/bopomofo, ADR-0229):
#
#   ./vendor/setup_chewing.sh     # once, from anywhere in the repository
#
# It leaves in vendor/chewing (not committed):
#   libchewing/, scoped-error/   the sources with Warpine's patches
#                                (vendor/chewing-port), for the guest build
#   data/                        words.bin, dict.bin, lm.bin and symbols.dat,
#                                built by libchewing's own tool on this host,
#                                and the licences
#
# Licences: libchewing LGPL-2.1-or-later (one file GPL-3.0-or-later), its word
# list LGPL-2.1, its language model CC BY 4.0, scoped-error Apache-2.0 WITH
# LLVM-exception. The word list of Taiwan's Ministry of Education in the same
# repository (CC BY-ND) is not used.
#
# Supply chain: two repositories at full commit SHAs, over HTTPS only, which
# git checks what it fetched against (symbols.dat is one of theirs); the
# language model (git LFS), the crate and the three files built are refused
# unless their SHA-256 match. The tool's
# crates come by libchewing's own Cargo.lock. What is there already (CI keeps
# git's objects and the two downloads between runs, ADR-0106) is checked
# again as if it had just come: every object against its name. To move to a newer libchewing,
# change the commits, then the digests the script names, and the patches.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/chewing"
PORT="$ROOT/vendor/chewing-port"
SITE="https://codeberg.org/chewing"
CODE_COMMIT=8534735b14a858ff467ff86c2070b045da540bdf
DATA_COMMIT=8875689e4d78387aad6def4d124b65282993eb95
MODEL=dict/chewing_v4/static_lm.arpa
MODEL_SHA256=0106d9585ca57268c16f4aa8491251f0e5a45bf140ccade08573d80a20bda4a4
SCOPED=scoped-error-0.1.5
SCOPED_SHA256=47c92e5e30389ba745a4f472dfffe4825408e97290fdf72f1788b96c2c6c5629
WORDS_SHA256=bd42402d41f8b283ae941dc7c38edee2203a56f7482b24b77d543656e50a45fc
DICT_SHA256=b536bbb968ab957f92f60e75d30da4d6a80b1f342cd620f269403abe75aef4aa
LM_SHA256=d7ecb81581b385d3cd9bb936a4abbd918e8597cb0ea3eb73c522d57014719f77
# What nothing in libchewing needs without files.
REMOVED="src/path.rs src/user/migrate.rs src/dictionary/trie.rs"

say() { echo "setup_chewing.sh: $*"; }
matches() { echo "$2  $1" | sha256sum -c --quiet - >/dev/null 2>&1; }

# This script and the patches made what is there: nothing to do.
state=$(cat "$ROOT/vendor/setup_chewing.sh" "$PORT"/* | sha256sum | cut -d' ' -f1)
if [ "$(cat "$DIR/state" 2>/dev/null)" = "$state" ]; then
    say "vendor/chewing is up to date"
    exit 0
fi
mkdir -p "$DIR/dl"
rm -f -- "$DIR/state"

# <file> <url> <SHA-256>
download() {
    matches "$1" "$3" && return 0
    rm -f -- "$1"
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$1.part" "$2"
    if ! matches "$1.part" "$3"; then
        rm -f -- "$1.part"
        say "$(basename "$1") does not match its SHA-256; refused" >&2
        exit 1
    fi
    mv -- "$1.part" "$1"
}

# <directory> <commit>: the commit is there whole, and every object is what
# its name says. git itself does not look at that when it checks out.
sound() {
    git -C "$1" cat-file -e "$2^{commit}" 2>/dev/null || return 1
    echo "$2" > "$1/.git/shallow"
    git -C "$1" fsck --full --no-dangling "$2" >/dev/null 2>&1
}

# <directory> <repository> <commit>: that commit alone, no hooks, no LFS.
checkout() {
    local git=(git -C "$1" -c protocol.allow=never -c protocol.https.allow=always -c core.hooksPath=/dev/null) i
    export GIT_LFS_SKIP_SMUDGE=1 GIT_TERMINAL_PROMPT=0
    mkdir -p "$1"
    # Of a kept one only the objects are there.
    git -C "$1" init -q
    # One that was interrupted leaves its locks, and nobody else works here.
    rm -f -- "$1/.git/index.lock" "$1/.git/shallow.lock"
    if ! sound "$1" "$3"; then
        rm -rf -- "$1/.git"
        git -C "$1" init -q
        for i in 1 2 3 4 5; do
            "${git[@]}" fetch -q --depth 1 "$SITE/$2" "$3" && break
            [ "$i" = 5 ] && { say "cannot fetch $2 at $3" >&2; exit 1; }
            sleep $((i * 10))
        done
        sound "$1" "$3" || { say "$2 at $3 is damaged" >&2; exit 1; }
    fi
    "${git[@]}" checkout -q --force "$3"
}

checkout "$DIR/dl/code" libchewing "$CODE_COMMIT"
checkout "$DIR/dl/data" libchewing-data "$DATA_COMMIT"
download "$DIR/dl/static_lm.arpa" "$SITE/libchewing-data/media/commit/$DATA_COMMIT/$MODEL" "$MODEL_SHA256"
download "$DIR/dl/$SCOPED.crate" "https://static.crates.io/crates/scoped-error/$SCOPED.crate" "$SCOPED_SHA256"

# <directory>: Warpine's patch of that name. By git, as CI's image has no
# patch(1), and as outside a repository, so that the paths are its own.
apply() {
    (cd "$DIR/$1" && GIT_CEILING_DIRECTORIES="$DIR" git apply --whitespace=nowarn "$PORT/$1.patch")
}

# The sources for the guest build.
rm -rf -- "$DIR/libchewing" "$DIR/scoped-error"
mkdir -p "$DIR/libchewing"
cp -r "$DIR/dl/code/src" "$DIR/dl/code/COPYING" "$DIR/dl/code/AUTHORS" "$DIR/libchewing/"
for f in $REMOVED; do rm -- "$DIR/libchewing/$f"; done
cp "$PORT/Cargo.toml" "$DIR/libchewing/"
apply libchewing
tar -xzf "$DIR/dl/$SCOPED.crate" -C "$DIR" --no-same-owner --no-same-permissions
mv -- "$DIR/$SCOPED" "$DIR/scoped-error"
rm -f -- "$DIR/scoped-error/Cargo.lock"
apply scoped-error

# The data, by libchewing's tool from its unchanged sources, built with
# Warpine's own toolchain, which rustup takes by the folder.
cd "$ROOT"
say "building the dictionary"
env -u CARGO_TARGET_DIR -u RUSTFLAGS -u CARGO_BUILD_TARGET \
    CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_DEBUG=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
    cargo build -q --release --locked -p chewing-cli --manifest-path "$DIR/dl/code/Cargo.toml" --target-dir "$DIR/dl/target"
tool="$DIR/dl/target/release/chewing-cli"
rm -rf -- "$DIR/data"
mkdir -p "$DIR/data"
# In one order whatever the host's language.
export LC_ALL=C
records=("$DIR/dl/data/dict/chewing_v4/dictionary"/*.rec)
"$tool" dict create-string-table -o "$DIR/data/words.bin" "${records[@]}" > /dev/null
"$tool" dict create-static-dict -o "$DIR/data/dict.bin" "${records[@]}" > /dev/null
"$tool" lm compile "$DIR/dl/static_lm.arpa" "$DIR/data/words.bin" "$DIR/data/lm.bin" > /dev/null
for f in "words.bin $WORDS_SHA256" "dict.bin $DICT_SHA256" "lm.bin $LM_SHA256"; do
    read -r name sha <<<"$f"
    if ! matches "$DIR/data/$name" "$sha"; then
        say "$name is $(sha256sum "$DIR/data/$name" | cut -d' ' -f1), not what it should be; refused" >&2
        exit 1
    fi
done
cp "$DIR/dl/data/misc/symbols.dat" "$DIR/data/"
cp "$DIR/dl/code/COPYING" "$DIR/data/LGPL-2.1.txt"
cp "$DIR/dl/data/LICENSES/CC-BY-4.0.txt" "$DIR/data/"
echo "$state" > "$DIR/state"
say "libchewing ${CODE_COMMIT:0:8} and its dictionary in vendor/chewing"
