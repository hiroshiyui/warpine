#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_mozc.sh - the dictionary of Mozc, for the Japanese input
# method engine (apps/japanese, ADR-0241):
#
#   ./vendor/setup_mozc.sh     # once, from anywhere in the repository
#
# It leaves in vendor/mozc (not committed):
#   LICENSE, src/data/...   the files of Mozc's it takes, as they are
#   dict.dat                what apps/japanese/dictionary/pack.rs makes of them
#
# Licences: Mozc's BSD-3-Clause; the words are largely IPAdic's (NAIST's
# licence, with ICOT's terms), those of the Okinawa dictionary in the public
# domain. All go into the package (apps/japanese/LICENCES.md).
#
# Supply chain: single files of one commit, over HTTPS only, each refused
# unless its SHA-256 matches, and so is what is made of them. To move to a
# newer Mozc, change the commit and the digests.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/mozc"
PACK="$ROOT/apps/japanese"
COMMIT=83e3c2bc7dd937cdfaeefc12dffce68a1e4a58bb
DICT_SHA256=bcc6488bc9f6f35503c73d9347fd6a8e400048ba9d1fe36c1b6f34700940ab94
FILES="\
44cdd923b91ea9199293abecc2762c70c87dbf1e581c027a94c416368d1a648c  LICENSE
07a05a268c3783b7e02b36e4aa591555a2dd19a1f3c93891576740761c154f2d  src/data/dictionary_oss/id.def
5b81c3daccdb4cd61606d61f136ed1f553df64ffde3f3ebcb586e389fb298f83  src/data/dictionary_oss/dictionary00.txt
1cc98c17fb138adacfa380074519923b3509fa6b153eb2bb71ca0889e090c80a  src/data/dictionary_oss/dictionary01.txt
5541d559213a80dfd63c81b1e6976f20d5321342103cdb1e3b8aeb727fb4f99f  src/data/dictionary_oss/dictionary02.txt
2f40116c3fc09edea0989f2856f556a34d25f1cc239b56e7243e175c30290a8f  src/data/dictionary_oss/dictionary03.txt
1b08889c527afc3dad403f89452d1fc60187fed8131eb1101ffadb0ecb82bc9a  src/data/dictionary_oss/dictionary04.txt
614b4b8246173e68d80bfaae897dfb4990eac3ee9c8bb2eedc3c1f2a3d681d00  src/data/dictionary_oss/dictionary05.txt
f22dd6184e46e49ec302b42746626af3d4e0ecd269b3b96316e57343af777c34  src/data/dictionary_oss/dictionary06.txt
d05ecfb3d4e4ae721637dba56ff63057255ebb8e350b0e2996796df9323a5755  src/data/dictionary_oss/dictionary07.txt
b5446c22b68efed2f8b070abd8b127d352a74c21398e59ab40dbf5b4f8ae8906  src/data/dictionary_oss/dictionary08.txt
1258bf824c44186917a6501884f336b7c04aad1983e7d7e60573800ef39aa886  src/data/dictionary_oss/dictionary09.txt
802f2c76516bf1bbb30cd501cc343abf59aa179d3f98917297d961fb9921a2fb  src/data/dictionary_oss/dictionary_filter.tsv
8103d07c4eb18892282983299cbb20284a0f74bc596dda63831787b69aa7ce6c  src/data/dictionary_oss/aux_dictionary.tsv
07aa59453223ecbff74739b5219da7bfdc6a3691a6f8a13a56fc2d4d509432c5  src/data/dictionary_oss/connection_single_column.txt
45fe60749f79e44bd7255b771522e963fd9d2a54005e4b2cf19d5e8204253812  src/data/dictionary_oss/collocation.txt
ab21f0ca69269669457dbf3b859dc18fa112307883f1bfa6f398eff4c9087418  src/data/dictionary_oss/evaluation.tsv
6b1de66bc6fa30e0b45dc45b8c8f6c57bd78aff923c261a3efffac8eb86f7bac  src/data/dictionary_oss/README.txt
faf14ec987a12e36c796b35b4f84e210c6a780f5ae52bddc7f80accc58861b21  src/data/rules/segmenter.def
756608fa8359c9a8c0af5661522412db860939f32833a4cb75ff63219d8dbd14  src/data/rules/boundary.def
e6097a6ead67c4d92ec03c2a16b787d352f60a4980cd2b5be60ce52de8adb815  src/data/rules/pos_matcher_rule.def
fcb900e311d32ced05499c86e236d1084fb0c0937398deb6311fc6c7287a7821  src/data/preedit/romanji-hiragana.tsv
bfa6a4be1319a144f770ba281dfc04091a05320e334357f949b293dc5f9c3d0c  src/data/single_kanji/single_kanji.tsv
bc68b032a195f203dccba6f95667424199ba9b185fee2be64eeaa959253c097a  src/data/symbol/symbol.tsv"

say() { echo "setup_mozc.sh: $*"; }
matches() { echo "$2  $1" | sha256sum -c --quiet - >/dev/null 2>&1; }

# This script and the packer made what is there: nothing to do.
state=$(cat "$ROOT/vendor/setup_mozc.sh" "$PACK/dictionary/pack.rs" "$PACK/src/dictionary.rs" | sha256sum | cut -d' ' -f1)
if [ "$(cat "$DIR/state" 2>/dev/null)" = "$state" ]; then
    say "vendor/mozc is up to date"
    exit 0
fi
mkdir -p "$DIR"
rm -f -- "$DIR/state" "$DIR/dict.dat"

while read -r sha file; do
    matches "$DIR/$file" "$sha" && continue
    mkdir -p "$(dirname "$DIR/$file")"
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 --compressed -fsSL -o "$DIR/$file.part" \
         "https://raw.githubusercontent.com/google/mozc/$COMMIT/$file"
    if ! matches "$DIR/$file.part" "$sha"; then
        rm -f -- "$DIR/$file.part"
        say "$file does not match its SHA-256; refused" >&2
        exit 1
    fi
    mv -- "$DIR/$file.part" "$DIR/$file"
done <<<"$FILES"

# With Warpine's own toolchain, which rustup takes by the folder.
cd "$ROOT"
say "packing the dictionary"
rustc --edition 2024 -O -o "$DIR/pack" "$PACK/dictionary/pack.rs"
"$DIR/pack" "$DIR/src/data" "$DIR/dict.dat.part"
if ! matches "$DIR/dict.dat.part" "$DICT_SHA256"; then
    say "dict.dat is $(sha256sum "$DIR/dict.dat.part" | cut -d' ' -f1), not what it should be; refused" >&2
    rm -f -- "$DIR/dict.dat.part"
    exit 1
fi
mv -- "$DIR/dict.dat.part" "$DIR/dict.dat"
echo "$state" > "$DIR/state"
say "Mozc's dictionary at ${COMMIT:0:8} in vendor/mozc"
