#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""make_tables.py - the tables of apps/tableinput, made from OpenVanilla's.

    python3 -I make_tables.py OPENVANILLA OUT

OPENVANILLA is a clone of SOURCE at COMMIT (another commit is refused); OUT
gets one .cin file for each input method. No other source is used (ADR-0228).
The files are committed, so this runs only when the source moves on. Under
which licence each is: README.md beside this file."""
import pathlib
import subprocess
import sys

SOURCE = "https://github.com/openvanilla/openvanilla"
COMMIT = "4a5ccb74df46db6872353456acd6dae8de73651b"
GPL = "GNU General Public License, as its author states (README.md)"
ARRAY = "Array Input Method Public License, by its inventor, Liao Ming-Te (README.md)"


def cin(path):
    """The keys and the codes of a .cin file, each pair once."""
    parts, now = {}, None
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        words = line.split()
        if len(words) == 2 and words[0].startswith("%") and words[1] in ("begin", "end"):
            now = words[0] if words[1] == "begin" else None
        elif now and len(words) == 2:
            parts.setdefault(now, {})[tuple(words)] = None
    return parts


def section(name, entries):
    return ["%%%s begin" % name, *("%s\t%s" % e for e in entries), "%%%s end" % name]


def shown(entries):
    """Without the ideographs beyond the basic plane (planes 2 and 3), which few
    fonts have and which would triple Array's table."""
    return [(k, c) for k, c in entries if all(ord(x) < 0x20000 for x in c)]


def notice(path):
    """The remarks at a file's head, as its author wrote them."""
    lines = path.read_text(encoding="utf-8-sig").splitlines()
    lines = lines[lines[0] == "%gen_inp":]
    return [line.rstrip() for line in lines[:next(i for i, line in enumerate(lines) if not line.startswith("#"))]]


def write(out, name, what, source, licence, directives, table, original, quick=()):
    codes = shown(table["%chardef"])
    text = ["%gen_inp", "# " + what, "# Made by make_tables.py from DataTables/%s of" % source, "# %s at commit" % SOURCE, "# " + COMMIT,
            "# Licence: " + licence, "# The head of %s:" % original.name, *notice(original), *("%" + d for d in directives), *section("keyname", table["%keyname"])]
    if quick:
        text += section("quickkey", quick)
    text += section("chardef", codes)
    (out / name).write_text("\n".join(text) + "\n", encoding="utf-8")
    print(name, len(codes), "codes")


def quick_pairs(path):
    """The short codes as they stand: a place of a page may be empty more than once."""
    text = path.read_text(encoding="utf-8-sig").split("%chardef begin")[1].split("%chardef end")[0]
    return [tuple(line.split()) for line in text.splitlines() if len(line.split()) == 2]


def main(clone, out):
    head = subprocess.run(["git", "-C", clone, "rev-parse", "HEAD"], capture_output=True, text=True, check=True).stdout.strip()
    if head != COMMIT:
        sys.exit("%s is at %s, not at %s" % (clone, head, COMMIT))
    tables = clone / "DataTables"
    write(out, "cangjie3.cin", "Cangjie, third generation, by Chao Wei-Lun (趙惟倫), 1999: Big-5's characters", "tcj.cin", GPL,
          ["ename Cangjie 3", "cname 倉頡三代", "prompt 倉3", "selkey 123456789"], cin(tables / "tcj.cin"), tables / "tcj.cin")
    write(out, "array30.cin", "Array with 30 keys, v2026-1.11, by gontera", "array30.cin and array-shortcode.cin", ARRAY,
          ["ename Array 30", "cname 行列30", "prompt 行30", "selkey 1234567890"], cin(tables / "array30.cin"), tables / "array30.cin", quick_pairs(tables / "array-shortcode.cin"))
    # The signs behind its forty keys end a code and choose, as in its file.
    write(out, "array40.cin", "Array with 40 keys, 0.15, by Yeh Kuang-Che (葉光哲): Big-5's characters", "array40.cin", ARRAY,
          ["ename Array 40", "cname 行列40", "prompt 行40", "selkey '[]-=\"{}_", "endkey '[]-=\"{}_"], cin(tables / "array40.cin"), tables / "array40.cin")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]))
