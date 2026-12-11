#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_libcxx.sh - LLVM's libc++, the SDK's C++ standard library to
# be (ADR-0103 addendum 2026-12-11, Proposed):
#
#   ./vendor/setup_libcxx.sh     # once, from anywhere in the repository
#
# libc++ 19.1.7's sources (llvmorg-19.1.7, released 2025-01-14), the
# release of the pinned compilers' clang (vendor/setup_compilers.sh), so its
# headers build with both of them. Apache-2.0 WITH LLVM-exception, which
# fits Warpine's GPL-3.0-or-later. They go to vendor/libcxx (not
# committed); nothing builds them yet.
#
# Supply chain: one fixed release archive over HTTPS only, refused unless
# its SHA-256 matches the digest below (taken from the download of
# 2026-12-11, whose size matched GitHub's record, 4718816 bytes; LLVM also
# signs it, the .sig beside it). To move to a newer release, change VERSION
# and SHA256 together.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/libcxx"
VERSION=19.1.7
SHA256=b736109650ffc750dbdc506483347b3713ded9d0300f48432b820ad66b6a9052
NAME="libcxx-$VERSION.src.tar.xz"
URL="https://github.com/llvm/llvm-project/releases/download/llvmorg-$VERSION/$NAME"

mkdir -p "$DIR/dl"
file="$DIR/dl/$NAME"
if ! echo "$SHA256  $file" | sha256sum -c --quiet - >/dev/null 2>&1; then
    rm -f -- "$file"
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$file.part" "$URL"
    if ! echo "$SHA256  $file.part" | sha256sum -c --quiet -; then
        rm -f -- "$file.part"
        echo "setup_libcxx.sh: $NAME does not match its SHA-256; refused" >&2
        exit 1
    fi
    mv -- "$file.part" "$file"
fi
src="$DIR/libcxx-$VERSION.src"
if [ ! -f "$src/include/__config" ]; then
    rm -rf -- "${src:?}"
    # Only regular files and directories, beneath the directory.
    tar -xJf "$file" -C "$DIR" --no-same-owner --no-same-permissions "libcxx-$VERSION.src"
fi
echo "setup_libcxx.sh: libc++ $VERSION in vendor/libcxx/libcxx-$VERSION.src"
