#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_ported.sh - ported OS/2 software as regression inputs
# (ADR-0175 and its addendum of 2026-12-09):
#
#   ./vendor/setup_ported.sh     # once, from anywhere in the repository
#
# bitwiseworks' LIBCn 0.1.14 (its command-line tools, packed with
# EXEPACK:2, and LIBCN0.DLL, an LX file without an MZ stub), LIBCx 0.7.5
# (LIBCX0.DLL) and GCC 9.2.0's runtime (GCC1.DLL), from bitwiseworks'
# public repository. Their licences fit Warpine's (ADR-0175): LIBCn and
# LIBCx LGPL-2.1, GCC's runtime GPL-3.0 with the runtime exception. The
# files go to vendor/ported/bin (not committed); the integration test
# ported_libcn_tools_load runs the tools from there and skips without them.
#
# Supply chain: three fixed package versions over HTTPS only, each refused
# unless its SHA-256 matches the digest below; the archives are unpacked by
# vendor/extract_ported.py, which takes only the named programs and DLLs,
# by their base names. To move to newer packages, change a line of
# PACKAGES and its digest together.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/ported"
BASE="https://rpm.netlabs.org/release/00"

# <path under $BASE> <SHA-256>
PACKAGES=(
    "zip/libc-0_1_14-1_oc00.zip 7132d97ac76a6704067a4e397afb0e5af790f6f3b1bf92edcdbac34921dea49a"
    "zip/libcx-0_7_5-1_oc00.zip eb310ffcf72f8d24c9f2eeeb360146762909e7fa12fbca424a5a4ec443b39923"
    "i386/i686/libgcc-9.2.0-5.oc00.i686.rpm 80fa54f477a42bb7081f31229f905f984a96011a7d645454a1b0ef71acaf4e80"
)

mkdir -p "$DIR/dl" "$DIR/bin"
for entry in "${PACKAGES[@]}"; do
    read -r path sha <<<"$entry"
    file="$DIR/dl/$(basename "$path")"
    if ! echo "$sha  $file" | sha256sum -c --quiet - >/dev/null 2>&1; then
        rm -f -- "$file"
        curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$file.part" "$BASE/$path"
        if ! echo "$sha  $file.part" | sha256sum -c --quiet -; then
            rm -f -- "$file.part"
            echo "setup_ported.sh: $(basename "$path") does not match its SHA-256; refused" >&2
            exit 1
        fi
        mv -- "$file.part" "$file"
    fi
done
python3 -I "$ROOT/vendor/extract_ported.py" "$DIR/dl" "$DIR/bin"
echo "setup_ported.sh: $(ls "$DIR/bin" | wc -l) files in vendor/ported/bin"
