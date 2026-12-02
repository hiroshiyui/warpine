#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# The icons and pointers of Warpine's assets pack from KDE's Breeze
# (ADR-0147): the SVG sources, pinned by commit and checked by SHA-256,
# are copied into assets/src/breeze/ (their preferred form, LGPL-3.0-or-later)
# and rendered with Inkscape to the 32 x 32 PNGs in assets/icons and
# assets/pointers. A pointer's hot spot is its metadata.json's, in pels of
# the SVG canvas (svg-cursor-format.md), scaled to 32 and rounded down
# (src/gui/assets.rs's manifest lists the result). text-plain,
# document-multiple and size_all are links in the sources: their targets
# (text-x-generic, edit-copy, fleur) are fetched.
# Run it from the repository root; it needs curl, sha256sum and inkscape.
set -eu

BREEZE=5948fd752e312674712b985109cd902d4752d7ee        # github.com/KDE/breeze
ICONS=af0eb77aee33c6a1b0f9ab18133e8085bc018868         # github.com/KDE/breeze-icons
CURSORS_URL="https://raw.githubusercontent.com/KDE/breeze/$BREEZE/cursors/Breeze/Breeze/cursors_scalable"
ICONS_URL="https://raw.githubusercontent.com/KDE/breeze-icons/$ICONS/icons"
SRC=assets/src/breeze
SIZE=32

mkdir -p "$SRC/icons" "$SRC/cursors" assets/icons assets/pointers

# fetch URL FILE SHA256: download into FILE and check it.
fetch() {
    curl -sfL "$1" -o "$2"
    echo "$3  $2" | sha256sum -c --quiet -
}

# icon NAME PATH SHA256: icons/NAME.png from breeze-icons' PATH.
icon() {
    fetch "$ICONS_URL/$2" "$SRC/icons/$1.svg" "$3"
    inkscape -w $SIZE -h $SIZE "$SRC/icons/$1.svg" -o "assets/icons/$1.png" 2>/dev/null
}

# pointer NAME CURSOR SVG SHA256: pointers/NAME.png from Breeze cursor
# CURSOR's SVG (its metadata.json kept beside it for the hot spot).
pointer() {
    fetch "$CURSORS_URL/$2/$3" "$SRC/cursors/$1.svg" "$4"
    curl -sfL "$CURSORS_URL/$2/metadata.json" -o "$SRC/cursors/$1.json"
    inkscape -w $SIZE -h $SIZE "$SRC/cursors/$1.svg" -o "assets/pointers/$1.png" 2>/dev/null
}

icon error        status/64/dialog-error.svg                  "$(sed -n 's/^error  //p' assets/src/breeze.sha256)"
icon information  status/64/dialog-information.svg            "$(sed -n 's/^information  //p' assets/src/breeze.sha256)"
icon question     status/64/dialog-question.svg               "$(sed -n 's/^question  //p' assets/src/breeze.sha256)"
icon warning      status/64/dialog-warning.svg                "$(sed -n 's/^warning  //p' assets/src/breeze.sha256)"
icon file         mimetypes/32/text-x-generic.svg             "$(sed -n 's/^file  //p' assets/src/breeze.sha256)"
icon multfile     actions/22/edit-copy.svg                    "$(sed -n 's/^multfile  //p' assets/src/breeze.sha256)"
icon folder       places/32/folder.svg                        "$(sed -n 's/^folder  //p' assets/src/breeze.sha256)"
icon program      mimetypes/32/application-x-executable.svg   "$(sed -n 's/^program  //p' assets/src/breeze.sha256)"

pointer arrow     default      default.svg      "$(sed -n 's/^arrow  //p' assets/src/breeze.sha256)"
pointer text      text         text.svg         "$(sed -n 's/^text  //p' assets/src/breeze.sha256)"
pointer wait      wait         wait-01.svg      "$(sed -n 's/^wait  //p' assets/src/breeze.sha256)"
pointer move      fleur        fleur.svg        "$(sed -n 's/^move  //p' assets/src/breeze.sha256)"
pointer sizenwse  size_fdiag   size_fdiag.svg   "$(sed -n 's/^sizenwse  //p' assets/src/breeze.sha256)"
pointer sizenesw  size_bdiag   size_bdiag.svg   "$(sed -n 's/^sizenesw  //p' assets/src/breeze.sha256)"
pointer sizewe    size_hor     size_hor.svg     "$(sed -n 's/^sizewe  //p' assets/src/breeze.sha256)"
pointer sizens    size_ver     size_ver.svg     "$(sed -n 's/^sizens  //p' assets/src/breeze.sha256)"
pointer illegal   not-allowed  not-allowed.svg  "$(sed -n 's/^illegal  //p' assets/src/breeze.sha256)"

# The hot spots, scaled to the PNGs' size.
for j in "$SRC"/cursors/*.json; do
    n=$(basename "$j" .json)
    python3 -I -c "import json,re,sys,math; m=json.load(open(sys.argv[1]))[0]; w=float(re.search(r'width=\"([0-9.]+)',open(sys.argv[2]).read()).group(1)); s=$SIZE/w; print(sys.argv[3], math.floor(m['hotspot_x']*s), math.floor(m['hotspot_y']*s))" "$j" "${j%.json}.svg" "$n"
done
