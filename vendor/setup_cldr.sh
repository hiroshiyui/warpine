#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_cldr.sh - Unicode's locale data, CLDR as JSON (ADR-0234):
#
#   ./vendor/setup_cldr.sh     # once, from anywhere in the repository
#
# It leaves the files `gen_locales` makes src/uls/texts.rs from in
# vendor/cldr (not committed; the table is). Only who changes the generator
# or adds a language or a territory needs it.
#
# Licence: Unicode-3.0, whose notice the table carries.
#
# Supply chain: packages of one version, over HTTPS only, refused unless
# their SHA-256 matches; only the files needed are unpacked.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/cldr"
VERSION=49.1.0
STAMP="$DIR/VERSION"

# What is needed changes with this script, too.
WANTED="$VERSION $(sha256sum < "$0" | cut -d' ' -f1)"
if [ -e "$STAMP" ] && [ "$(cat "$STAMP")" = "$WANTED" ]; then
    echo "CLDR $VERSION: vendor/cldr"
    exit 0
fi

WORK=$(mktemp -d)
trap 'rm -rf -- "$WORK"' EXIT
mkdir -p "$WORK/cldr"

# fetch PACKAGE SHA256 FILE...: those files of package/ (a pattern may name several)
fetch() {
    local package=$1 digest=$2
    shift 2
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$WORK/$package.tgz" \
        "https://registry.npmjs.org/$package/-/$package-$VERSION.tgz"
    if ! echo "$digest  $WORK/$package.tgz" | sha256sum -c --quiet - >/dev/null 2>&1; then
        echo "setup_cldr.sh: $package does not have the digest it should" >&2
        exit 1
    fi
    tar -xzf "$WORK/$package.tgz" -C "$WORK/cldr" --strip-components=1 --no-same-owner --wildcards "${@/#/package/}"
}

fetch cldr-core d8448a6546c57fc542cd46e67fc29c4b6cd6864395d58b4b353d9f72f22415bc \
    LICENSE 'supplemental/weekData.json' 'supplemental/measurementData.json' 'supplemental/codeMappings.json' 'supplemental/currencyData.json'
fetch cldr-dates-full 932dede2fac716d900a5fb9ac3ebb281b6b778e43243f84ddf54b04312e6f632 'main/*/ca-gregorian.json'
fetch cldr-localenames-full a85e5b37181880b8e980dcc8544d6279fb3b80eac36d49ae37e5fd310e80e63d 'main/*/languages.json' 'main/*/territories.json'
fetch cldr-misc-full 222b4d525fa19578ba2af17f4a86e653134b5d66865640c32e49ffa0588dac45 'main/*/posix.json'
fetch cldr-numbers-full c2452ab706e6d0c6dca024732d94fbf66ac04d2109e8c2aa0baf1bc1eab5c3ae 'main/*/numbers.json'

echo "$WANTED" > "$WORK/cldr/VERSION"
rm -rf -- "$ROOT/vendor/cldr"
mv -- "$WORK/cldr" "$ROOT/vendor/cldr"
echo "CLDR $VERSION: vendor/cldr"
