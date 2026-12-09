#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Warpine's icon library (ADR-0164): every icon of KDE's Breeze Icons,
rendered at 16 and 32 pels into one indexed pack that Warpine embeds.

    breeze_library.py TARBALL OUT.pack [SIZE]

With SIZE (64 for HiDPI, ADR-0164 addendum), every name has one image at
that size, which both of its entry's image numbers name; the format is the
same, so the same reader opens it.

TARBALL is breeze-icons' archive at the pinned commit (assets/src/breeze.sh
fetches and checks it). For each icon name and each size the source drawn
nearest to it is chosen: the smallest of Breeze's size directories at or
above the size, else the largest below it. Breeze's alias links are
followed, so every name it has is found. Each source is rendered once per
size by Inkscape (its shell mode, one process). Needs inkscape.

The pack, little-endian:
    b"WRPICON1", u32 names, u32 images
    names  x (u32 name offset, u32 name length, u32 16-pel image, u32 32-pel image), sorted by name
    images x (u32 PNG offset, u32 PNG length)
    the names' bytes, then the PNGs; offsets from the start of the pack.
"""
import os
import posixpath
import struct
import subprocess
import sys
import tarfile
import tempfile

SIZES = (16, 32)
# When two categories hold the same name, the earlier one wins.
CATEGORIES = ("places", "mimetypes", "devices", "apps", "status", "actions", "categories",
              "preferences", "applets", "emblems", "emotes", "animations")
MAX_LINKS = 16
# Categories whose 16-pel Breeze forms are monochrome outlines while their
# larger forms are in colour: their 16-pel images are drawn from a source of
# at least COLOUR_SOURCE pels, as ADR-0147 does for the system's mini icons.
COLOUR_CATEGORIES = ("places", "devices", "mimetypes", "apps")
COLOUR_SOURCE = 32


def members(tar):
    """icons/<category>/<size>/<name>.svg entries: path -> member."""
    out = {}
    for m in tar.getmembers():
        parts = m.name.split("/", 1)
        if len(parts) == 2 and parts[1].startswith("icons/") and parts[1].endswith(".svg"):
            out[parts[1]] = m
    return out


def resolve(path, entries):
    """The regular file a path names, following links inside icons/."""
    for _ in range(MAX_LINKS):
        m = entries.get(path)
        if m is None:
            return None
        if m.isfile():
            return path
        if not m.issym():
            return None
        path = posixpath.normpath(posixpath.join(posixpath.dirname(path), m.linkname))
    return None


def sources(entries):
    """name -> {size: file} for every icon name."""
    found = {}
    for path in entries:
        parts = path.split("/")
        if len(parts) != 4 or parts[1] not in CATEGORIES or not parts[2].isdigit():
            continue
        category, size, name = parts[1], int(parts[2]), parts[3][:-4]
        real = resolve(path, entries)
        if real is None:
            continue
        rank = CATEGORIES.index(category)
        slot = found.setdefault(name, {})
        if size not in slot or rank < slot[size][0]:
            slot[size] = (rank, real)
    return found


def choose(by_size, target):
    """The source for `target` pels: the smallest size at or above it (at
    least COLOUR_SOURCE for a 16-pel image of a colour category), else the
    largest."""
    best = min(rank for rank, _ in by_size.values())
    floor = target
    if target < COLOUR_SOURCE and CATEGORIES[best] in COLOUR_CATEGORIES \
            and any(s >= COLOUR_SOURCE for s in by_size):
        floor = COLOUR_SOURCE
    above = sorted(s for s in by_size if s >= floor)
    return by_size[above[0] if above else max(by_size)][1]


def main():
    tarball, out = sys.argv[1], sys.argv[2]
    sizes = (int(sys.argv[3]),) if len(sys.argv) > 3 else SIZES
    with tarfile.open(tarball) as tar, tempfile.TemporaryDirectory() as tmp:
        entries = members(tar)
        names = sources(entries)
        jobs = {}                        # (file, size) -> image index
        table = []
        for name in sorted(names, key=lambda n: n.encode()):
            ids = []
            for size in sizes:
                key = (choose(names[name], size), size)
                ids.append(jobs.setdefault(key, len(jobs)))
            table.append((name, ids))
        prefix = tar.getnames()[0].split("/", 1)[0]
        needed = {f for f, _ in jobs}
        tar.extractall(tmp, members=[m for p, m in entries.items() if p in needed], filter="data")
        commands = []
        for (f, size), i in jobs.items():
            src = os.path.join(tmp, prefix, f)
            dst = os.path.join(tmp, f"{i}.png")
            commands.append(f"file-open:{src}; export-filename:{dst}; export-width:{size}; "
                            f"export-height:{size}; export-do; file-close\n")
        subprocess.run(["inkscape", "--shell"], input="".join(commands).encode(),
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        pngs = []
        for i in range(len(jobs)):
            with open(os.path.join(tmp, f"{i}.png"), "rb") as fh:
                pngs.append(fh.read())
    header = 16 + 16 * len(table) + 8 * len(pngs)
    strings = b"".join(n.encode() for n, _ in table)
    blob = bytearray(b"WRPICON1" + struct.pack("<II", len(table), len(pngs)))
    at = header
    for name, ids in table:
        blob += struct.pack("<IIII", at, len(name.encode()), ids[0], ids[-1])
        at += len(name.encode())
    at = header + len(strings)
    for p in pngs:
        blob += struct.pack("<II", at, len(p))
        at += len(p)
    blob += strings + b"".join(pngs)
    with open(out, "wb") as fh:
        fh.write(blob)
    print(f"{out}: {len(table)} names, {len(pngs)} images, {len(blob)} bytes")


if __name__ == "__main__":
    main()
