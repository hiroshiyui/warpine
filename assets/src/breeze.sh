#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# The icons and pointers of Warpine's assets pack from KDE's Breeze
# (ADR-0147): the SVG sources, pinned by commit and checked by SHA-256,
# are copied into assets/src/breeze/ (their preferred form, LGPL-3.0-or-later)
# and rendered with Inkscape to the 32 x 32 PNGs in assets/icons and
# assets/pointers, and to 64 x 64 ones in their folders 64 for a display
# scale (ADR-0159). A pointer's hot spot is its metadata.json's, in pels of
# the SVG canvas (svg-cursor-format.md), scaled to 32 and rounded down
# (src/gui/assets.rs's manifest lists the result). text-plain,
# document-multiple and size_all are links in the sources: their targets
# (text-x-generic, edit-copy, fleur) are fetched.
# The icon library (ADR-0164) comes last: breeze_library.py renders every
# icon of the same breeze-icons commit into assets/icons/breeze.pack.
# Run it from the repository root; it needs curl, sha256sum, python3 and
# inkscape.
set -eu

BREEZE=5948fd752e312674712b985109cd902d4752d7ee        # github.com/KDE/breeze
ICONS=af0eb77aee33c6a1b0f9ab18133e8085bc018868         # github.com/KDE/breeze-icons
CURSORS_URL="https://raw.githubusercontent.com/KDE/breeze/$BREEZE/cursors/Breeze/Breeze/cursors_scalable"
ICONS_URL="https://raw.githubusercontent.com/KDE/breeze-icons/$ICONS/icons"
SRC=assets/src/breeze
SIZE=32

mkdir -p "$SRC/icons" "$SRC/cursors" assets/icons assets/pointers/64

# fetch URL FILE SHA256: download into FILE and check it.
fetch() {
    curl -sfL "$1" -o "$2"
    echo "$3  $2" | sha256sum -c --quiet -
}

# icon NAME PATH SHA256: icons/NAME.png from breeze-icons' PATH, and
# icons/64/NAME.png, its render for a display scale (HiDPI step 5,
# ADR-0159).
icon() {
    fetch "$ICONS_URL/$2" "$SRC/icons/$1.svg" "$3"
    inkscape -w $SIZE -h $SIZE "$SRC/icons/$1.svg" -o "assets/icons/$1.png" 2>/dev/null
    mkdir -p assets/icons/64
    inkscape -w 64 -h 64 "$SRC/icons/$1.svg" -o "assets/icons/64/$1.png" 2>/dev/null
}

# pointer NAME CURSOR SVG SHA256: pointers/NAME.png from Breeze cursor
# CURSOR's SVG (its metadata.json kept beside it for the hot spot).
pointer() {
    fetch "$CURSORS_URL/$2/$3" "$SRC/cursors/$1.svg" "$4"
    curl -sfL "$CURSORS_URL/$2/metadata.json" -o "$SRC/cursors/$1.json"
    inkscape -w $SIZE -h $SIZE "$SRC/cursors/$1.svg" -o "assets/pointers/$1.png" 2>/dev/null
    inkscape -w 64 -h 64 "$SRC/cursors/$1.svg" -o "assets/pointers/64/$1.png" 2>/dev/null
}

icon error        status/64/dialog-error.svg                  "$(sed -n 's/^error  //p' assets/src/breeze.sha256)"
icon information  status/64/dialog-information.svg            "$(sed -n 's/^information  //p' assets/src/breeze.sha256)"
icon question     status/64/dialog-question.svg               "$(sed -n 's/^question  //p' assets/src/breeze.sha256)"
icon warning      status/64/dialog-warning.svg                "$(sed -n 's/^warning  //p' assets/src/breeze.sha256)"
icon file         mimetypes/32/text-x-generic.svg             "$(sed -n 's/^file  //p' assets/src/breeze.sha256)"
icon multfile     actions/22/edit-copy.svg                    "$(sed -n 's/^multfile  //p' assets/src/breeze.sha256)"
icon folder       places/32/folder.svg                        "$(sed -n 's/^folder  //p' assets/src/breeze.sha256)"
icon program      mimetypes/32/application-x-executable.svg   "$(sed -n 's/^program  //p' assets/src/breeze.sha256)"

# The 16 x 16 icons (icons/16/), for small views (mini icons): Breeze's own
# 16-pel dialog icons (links in the sources to data-*), and the file,
# several files, folder and program icons from their 32-pel SVGs (Breeze's
# 16-pel ones are monochrome outlines).
icon16() {
    fetch "$ICONS_URL/$2" "$SRC/icons/16-$1.svg" "$3"
    mkdir -p assets/icons/16
    inkscape -w 16 -h 16 "$SRC/icons/16-$1.svg" -o "assets/icons/16/$1.png" 2>/dev/null
}
icon16 error        status/16/data-error.svg                  "$(sed -n 's/^mini-error  //p' assets/src/breeze.sha256)"
icon16 information  status/16/data-information.svg            "$(sed -n 's/^mini-information  //p' assets/src/breeze.sha256)"
icon16 question     status/16/data-question.svg               "$(sed -n 's/^mini-question  //p' assets/src/breeze.sha256)"
icon16 warning      status/16/data-warning.svg                "$(sed -n 's/^mini-warning  //p' assets/src/breeze.sha256)"
for n in file multfile folder program; do
    inkscape -w 16 -h 16 "$SRC/icons/$n.svg" -o "assets/icons/16/$n.png" 2>/dev/null
done

pointer arrow     default      default.svg      "$(sed -n 's/^arrow  //p' assets/src/breeze.sha256)"
pointer text      text         text.svg         "$(sed -n 's/^text  //p' assets/src/breeze.sha256)"
pointer wait      wait         wait-01.svg      "$(sed -n 's/^wait  //p' assets/src/breeze.sha256)"
pointer move      fleur        fleur.svg        "$(sed -n 's/^move  //p' assets/src/breeze.sha256)"
pointer sizenwse  size_fdiag   size_fdiag.svg   "$(sed -n 's/^sizenwse  //p' assets/src/breeze.sha256)"
pointer sizenesw  size_bdiag   size_bdiag.svg   "$(sed -n 's/^sizenesw  //p' assets/src/breeze.sha256)"
pointer sizewe    size_hor     size_hor.svg     "$(sed -n 's/^sizewe  //p' assets/src/breeze.sha256)"
pointer sizens    size_ver     size_ver.svg     "$(sed -n 's/^sizens  //p' assets/src/breeze.sha256)"
pointer illegal   not-allowed  not-allowed.svg  "$(sed -n 's/^illegal  //p' assets/src/breeze.sha256)"

# The wait pointer's other frames (the first is pointers/wait.png), drawn
# in turn every 30 ms as wait/metadata.json says.
for i in 02 03 04 05 06 07 08 09 10 11 12 13 14 15 16 17 18 19 20 21 22 23; do
    fetch "$CURSORS_URL/wait/wait-$i.svg" "$SRC/cursors/wait-$i.svg" "$(sed -n "s/^wait-$i  //p" assets/src/breeze.sha256)"
    inkscape -w $SIZE -h $SIZE "$SRC/cursors/wait-$i.svg" -o "assets/pointers/wait-$i.png" 2>/dev/null
    inkscape -w 64 -h 64 "$SRC/cursors/wait-$i.svg" -o "assets/pointers/64/wait-$i.png" 2>/dev/null
done

# The hot spots, scaled to the PNGs' size.
for j in "$SRC"/cursors/[a-z]*[a-z].json; do
    n=$(basename "$j" .json)
    python3 -I -c "import json,re,sys,math; m=json.load(open(sys.argv[1]))[0]; w=float(re.search(r'width=\"([0-9.]+)',open(sys.argv[2]).read()).group(1)); s=$SIZE/w; print(sys.argv[3], math.floor(m['hotspot_x']*s), math.floor(m['hotspot_y']*s))" "$j" "${j%.json}.svg" "$n"
done

# The icon library (ADR-0164): every icon of breeze-icons at the pinned
# commit, at 16 and 32 pels, in assets/icons/breeze.pack, and their sources
# in assets/icons/breeze-svg.pack. The archive is
# kept in assets/src as the icons' preferred form (LGPL-3.0-or-later).
LIBRARY=assets/src/breeze-icons.tar.gz
[ -f "$LIBRARY" ] || curl -sfL "https://github.com/KDE/breeze-icons/archive/$ICONS.tar.gz" -o "$LIBRARY"
echo "$(sed -n 's/^library-tarball  //p' assets/src/breeze.sha256)  $LIBRARY" | sha256sum -c --quiet -
python3 -I assets/src/breeze_library.py "$LIBRARY" assets/icons/breeze.pack
# Their SVG sources, rendered on demand at a display scale (ADR-0177).
python3 -I assets/src/breeze_library.py "$LIBRARY" assets/icons/breeze-svg.pack --svg
