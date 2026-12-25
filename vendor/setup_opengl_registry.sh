#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_opengl_registry.sh - Khronos' OpenGL registry (ADR-0217):
#
#   ./vendor/setup_opengl_registry.sh     # once, from anywhere in the repository
#
# It leaves vendor/opengl/gl.xml (not committed), which `gen_gl` makes
# src/gpu/gl/tables.rs and src/gpu/gl/dispatch.rs from (both committed).
# Only who changes the generator or OPENGL's calls needs it.
#
# Licence: Apache-2.0.
#
# Supply chain: a file at a full commit SHA, over HTTPS only, refused unless
# its SHA-256 matches.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
TO="$ROOT/vendor/opengl/gl.xml"
COMMIT=6af574a14089ccfee87efe230ebcdd8742859813
SHA=b9ca2cfa5c676e901c20d34af3407f1687cde0f1336a5ff7a8974d04c7494ad3

matches() { echo "$SHA  $1" | sha256sum -c --quiet - >/dev/null 2>&1; }

mkdir -p "$(dirname "$TO")"
if ! matches "$TO"; then
    rm -f -- "$TO"
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$TO.part" \
        "https://raw.githubusercontent.com/KhronosGroup/OpenGL-Registry/$COMMIT/xml/gl.xml"
    if ! matches "$TO.part"; then
        echo "setup_opengl_registry.sh: gl.xml does not have the digest it should" >&2
        rm -f -- "$TO.part"
        exit 1
    fi
    mv -- "$TO.part" "$TO"
fi
echo "OpenGL registry: vendor/opengl/gl.xml"
