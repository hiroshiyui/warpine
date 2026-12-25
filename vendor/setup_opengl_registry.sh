#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_opengl_registry.sh - Khronos' OpenGL and EGL registries
# (ADR-0217):
#
#   ./vendor/setup_opengl_registry.sh     # once, from anywhere in the repository
#
# It leaves vendor/opengl/gl.xml and egl.xml (not committed), which `gen_gl`
# makes the tables of src/gpu/gl and src/gpu/gles and the SDK's headers from
# (all committed). Only who changes the generator or the calls needs it.
#
# Licence: Apache-2.0.
#
# Supply chain: files at full commit SHAs, over HTTPS only, refused unless
# their SHA-256 matches.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/opengl"

matches() { echo "$2  $1" | sha256sum -c --quiet - >/dev/null 2>&1; }

# fetch NAME SHA256 URL
fetch() {
    local to="$DIR/$1"
    matches "$to" "$2" && return
    rm -f -- "$to"
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$to.part" "$3"
    if ! matches "$to.part" "$2"; then
        echo "setup_opengl_registry.sh: $1 does not have the digest it should" >&2
        rm -f -- "$to.part"
        exit 1
    fi
    mv -- "$to.part" "$to"
}

mkdir -p "$DIR"
fetch gl.xml b9ca2cfa5c676e901c20d34af3407f1687cde0f1336a5ff7a8974d04c7494ad3 \
    https://raw.githubusercontent.com/KhronosGroup/OpenGL-Registry/6af574a14089ccfee87efe230ebcdd8742859813/xml/gl.xml
fetch egl.xml 1cd33bcfd8fdfb5352a4b8088d322bdc3d1ecbba5cdbddb2ecce82987eaad31b \
    https://raw.githubusercontent.com/KhronosGroup/EGL-Registry/aa39a34729e6d20b0b982e279c351976a5c91075/api/egl.xml
echo "OpenGL registries: vendor/opengl/gl.xml and egl.xml"
